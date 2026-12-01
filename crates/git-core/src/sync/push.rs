use super::{Coordinator, read};
use crate::{
    BranchRef, FetchFailure, Head, Oid, RepositoryError, RepositoryOverview,
    git::{self, Captured, Deadline, LocalRead, Mutation},
    remotes, repository, stderr,
};
use serde::{Deserialize, Serialize};
use std::path::Path;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum PushPurpose {
    Upstream,
    Publish,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PublishChoice {
    pub remote: String,
    pub destination: BranchRef,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PublishRemote {
    pub name: String,
    pub availability: PublishRemoteAvailability,
}

#[derive(Debug, Serialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum PublishRemoteAvailability {
    Eligible { endpoint: String },
    Unavailable { reason: PushUnavailable },
}

#[derive(Debug, Serialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum PublishOptions {
    Available {
        branch: BranchRef,
        source: Oid,
        remotes: Vec<PublishRemote>,
    },
    Unavailable {
        reason: PushUnavailable,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum TrackingOutcome {
    Set,
    Failed { message: String },
    SkippedChanged { message: String },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PushIntent {
    pub purpose: PushPurpose,
    pub branch: BranchRef,
    pub source: Oid,
    pub remote: String,
    pub destination: BranchRef,
    pub endpoint: String,
    pub tracks_endpoint: bool,
    pub mode: PushMode,
    pub fingerprint: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub enum PushMode {
    /// Plain push. The remote must fast-forward.
    FastForward,
    /// `--force-with-lease=<destination>:<expected>`, where `expected` is the
    /// remote-tracking tip the user saw. Git refuses if the remote moved.
    /// `replaced` counts the remote commits whose patch the branch carries, and
    /// `dropped` lists the ones it does not, newest first.
    Lease {
        expected: Oid,
        replaced: u32,
        dropped: Vec<CommitSummary>,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct CommitSummary {
    pub oid: Oid,
    pub subject: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum PushAvailability {
    Ready { intent: Box<PushIntent> },
    Unavailable { reason: PushUnavailable },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum PushUnavailable {
    Detached,
    Unborn,
    NoUpstream,
    LocalUpstream,
    UnsupportedConfiguration,
    Mirror,
    MultipleEndpoints,
    UnusableFetchMapping,
    /// The branch follows a pull request's `refs/pull/<number>/head`, which
    /// takes no push.
    PullRequestHead,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum PushOutcome {
    Published { tracking: TrackingOutcome },
    Pushed,
    UpToDate,
    Stale,
    Rejected { message: String },
    Failed { message: String },
    Uncertain { message: String },
}

#[derive(Debug, Serialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum PushRefresh {
    Refreshed {
        overview: RepositoryOverview,
        availability: Box<PushAvailability>,
    },
    Failed {
        message: String,
    },
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PushReport {
    pub outcome: PushOutcome,
    pub refresh: PushRefresh,
}

impl Coordinator {
    pub fn prepare_push(&self, path: &str) -> Result<PushAvailability, RepositoryError> {
        let reads = self.deadline(LocalRead::BranchStatus);
        let repository = read::open(path, reads)?;
        prepare(&repository, reads)
    }

    pub fn publish_options(&self, path: &str) -> Result<PublishOptions, RepositoryError> {
        let reads = self.deadline(LocalRead::BranchStatus);
        let repository = read::open(path, reads)?;
        let (branch, source) = match publish_source(&repository, reads)? {
            Ok(source) => source,
            Err(reason) => return Ok(PublishOptions::Unavailable { reason }),
        };
        let mut remotes = Vec::new();
        for name in remotes::names(&repository.root, reads)? {
            let availability = match remote_endpoint(&repository.root, &name, reads)? {
                Ok(endpoint) => PublishRemoteAvailability::Eligible {
                    endpoint: display_endpoint(PushPurpose::Publish, &endpoint),
                },
                Err(reason) => PublishRemoteAvailability::Unavailable { reason },
            };
            remotes.push(PublishRemote { name, availability });
        }
        Ok(PublishOptions::Available {
            branch,
            source,
            remotes,
        })
    }

    pub fn prepare_publish(
        &self,
        path: &str,
        choice: &PublishChoice,
    ) -> Result<PushAvailability, RepositoryError> {
        let reads = self.deadline(LocalRead::BranchStatus);
        let repository = read::open(path, reads)?;
        prepare_publication(&repository, choice, reads)
    }

    pub fn push(&self, path: &str, intent: &PushIntent) -> Result<PushReport, RepositoryError> {
        let reads = self.deadline(LocalRead::BranchStatus);
        let repository = read::open(path, reads)?;
        let locks = self.locks(&repository.common_dir);
        let _gate = locks.gate();
        let _slot = self.slots.acquire();
        let (current, updates) = {
            let _write = locks.write_lock();
            let current = prepare_intent(&repository, intent, reads.renewed())?;
            let updates = if current.ready_for(intent) {
                tracking_updates(&repository.root, intent, reads.renewed())?
            } else {
                Vec::new()
            };
            (current, updates)
        };
        let mut outcome = if !current.ready_for(intent) {
            PushOutcome::Stale
        } else {
            match git::capture_mutation(
                &repository.root,
                Mutation::Push {
                    remote: &intent.remote,
                    source: &intent.source,
                    destination: &intent.destination,
                    lease: match &intent.mode {
                        PushMode::FastForward => None,
                        PushMode::Lease { expected, .. } => Some(expected),
                    },
                },
                self.limits.push_deadline,
            ) {
                Ok(captured) => publication(captured, intent),
                Err(_) => PushOutcome::Uncertain {
                    message: "Git could not confirm publication. Check the remote before retrying."
                        .into(),
                },
            }
        };
        let mut tracking_refresh_failed = false;
        if matches!(outcome, PushOutcome::Pushed | PushOutcome::UpToDate) {
            let _write = locks.write_lock();
            for update in updates {
                if !matches!(
                    git::mutate(
                        &repository.root,
                        Mutation::UpdateTracking {
                            reference: &update.reference,
                            source: &intent.source,
                            expected: update.expected.as_ref(),
                        },
                        self.limits.local_deadline
                    ),
                    Ok(git::Finished::Succeeded)
                ) {
                    tracking_refresh_failed = true;
                }
            }
            if intent.purpose == PushPurpose::Publish {
                let tracking = establish_tracking(&repository, intent, reads.renewed())
                    .unwrap_or_else(|_| TrackingOutcome::Failed {
                        message: "Upstream setup failed. Check branch settings in Git.".into(),
                    });
                outcome = PushOutcome::Published { tracking };
            }
        }
        let refresh = (|| {
            let overview = read::read(
                &repository,
                None,
                self.limits.local_deadline,
                reads.renewed(),
            )?;
            let availability = prepare(&repository, reads.renewed())?;
            Ok::<_, RepositoryError>(PushRefresh::Refreshed {
                overview,
                availability: Box::new(availability),
            })
        })()
        .unwrap_or_else(|_| PushRefresh::Failed {
            message:
                "Could not refresh local branch status. Refresh the repository to check its counts."
                    .into(),
        });
        let refresh = if tracking_refresh_failed {
            PushRefresh::Failed {
            message: "The remote confirmed publication, but local tracking refs changed or could not be updated. Fetch to refresh branch counts.".into(),
        }
        } else {
            refresh
        };
        Ok(PushReport { outcome, refresh })
    }
}

fn unavailable(reason: PushUnavailable) -> PushAvailability {
    PushAvailability::Unavailable { reason }
}

impl PushAvailability {
    fn ready_for(&self, intent: &PushIntent) -> bool {
        matches!(self, Self::Ready { intent: ready } if **ready == *intent)
    }
}

fn attached_head(
    root: &Path,
    reads: Deadline,
) -> Result<Result<(BranchRef, Oid), PushUnavailable>, RepositoryError> {
    Ok(match repository::head(root, reads)? {
        Head::Detached { .. } => Err(PushUnavailable::Detached),
        Head::Unborn { .. } => Err(PushUnavailable::Unborn),
        Head::Attached { reference, oid } => {
            Ok((BranchRef::try_from(reference)?, Oid::try_from(oid)?))
        }
    })
}

fn values(root: &Path, key: &str, reads: Deadline) -> Result<Vec<String>, RepositoryError> {
    let output = git::run(root, &["config", "--null", "--get-all", key], reads)?;
    match output.status.code() {
        Some(0) => output
            .stdout
            .strip_suffix(&[0])
            .ok_or_else(git::malformed)?
            .split(|byte| *byte == 0)
            .map(|value| String::from_utf8(value.to_vec()).map_err(|_| git::malformed()))
            .collect(),
        Some(1) => Ok(Vec::new()),
        _ => Err(git::read_failed()),
    }
}

fn prepare(
    repository: &read::Repository,
    reads: Deadline,
) -> Result<PushAvailability, RepositoryError> {
    let root = &repository.root;
    let (branch, source) = match attached_head(root, reads)? {
        Ok(head) => head,
        Err(reason) => return Ok(unavailable(reason)),
    };
    let remotes = values(root, &format!("branch.{}.remote", branch.name()), reads)?;
    let merges = values(root, &format!("branch.{}.merge", branch.name()), reads)?;
    if remotes.is_empty() && merges.is_empty() {
        return Ok(unavailable(PushUnavailable::NoUpstream));
    }
    let ([remote], [merge]) = (remotes.as_slice(), merges.as_slice()) else {
        return Ok(unavailable(PushUnavailable::UnsupportedConfiguration));
    };
    if remote == "." {
        return Ok(unavailable(PushUnavailable::LocalUpstream));
    }
    if merge.starts_with("refs/pull/") {
        return Ok(unavailable(PushUnavailable::PullRequestHead));
    }
    let Ok(destination) = BranchRef::try_from(merge.clone()) else {
        return Ok(unavailable(PushUnavailable::UnsupportedConfiguration));
    };
    prepare_target(
        repository,
        reads,
        PushPurpose::Upstream,
        branch,
        source,
        remote,
        destination,
    )
}

fn remote_endpoint(
    root: &Path,
    remote: &str,
    reads: Deadline,
) -> Result<Result<String, PushUnavailable>, RepositoryError> {
    if !remotes::names(root, reads)?
        .iter()
        .any(|name| name == remote)
        || remote.starts_with('-')
    {
        return Ok(Err(PushUnavailable::UnsupportedConfiguration));
    }
    let mirror_key = format!("remote.{remote}.mirror");
    match git::config_flag(root, &mirror_key, false, reads) {
        Ok(true) => return Ok(Err(PushUnavailable::Mirror)),
        Err(_) => return Ok(Err(PushUnavailable::UnsupportedConfiguration)),
        Ok(false) => {}
    }
    let urls = git::run(
        root,
        &["remote", "get-url", "--push", "--all", remote],
        reads,
    )?;
    if !urls.status.success() {
        return Ok(Err(PushUnavailable::UnsupportedConfiguration));
    }
    let urls = git::text(&urls.stdout);
    let endpoints: Vec<_> = urls.lines().collect();
    let [endpoint] = endpoints.as_slice() else {
        return Ok(Err(PushUnavailable::MultipleEndpoints));
    };
    if endpoint.is_empty() {
        return Ok(Err(PushUnavailable::UnsupportedConfiguration));
    }
    Ok(Ok((*endpoint).to_owned()))
}

fn display_endpoint(purpose: PushPurpose, endpoint: &str) -> String {
    if purpose == PushPurpose::Publish
        && (Path::new(endpoint).is_absolute() || !endpoint.contains(':'))
    {
        endpoint.into()
    } else {
        remotes::display_url(endpoint).0
    }
}

fn tracking_targets(
    root: &Path,
    remote: &str,
    destination: &BranchRef,
    reads: Deadline,
) -> Result<Result<Vec<String>, PushUnavailable>, RepositoryError> {
    let specs = values(root, &format!("remote.{remote}.fetch"), reads)?;
    let matches_source = |pattern: &str| {
        refspec_match(pattern, destination.as_str())
            .or_else(|| refspec_match(pattern, destination.name()))
            .or_else(|| refspec_match(pattern, destination.as_str().trim_start_matches("refs/")))
    };
    if specs
        .iter()
        .filter_map(|spec| spec.strip_prefix('^'))
        .any(|pattern| matches_source(pattern).is_some())
    {
        return Ok(Ok(Vec::new()));
    }
    let mut targets = Vec::new();
    for spec in specs {
        let Some((from, to)) = spec.strip_prefix('+').unwrap_or(&spec).split_once(':') else {
            continue;
        };
        let capture = matches_source(from);
        if let Some(capture) = capture {
            let target = to.replace('*', capture);
            if !target.starts_with("refs/")
                || target.starts_with("refs/heads/")
                || target.starts_with("refs/tags/")
                || [
                    "refs/stash",
                    "refs/replace/",
                    "refs/notes/",
                    "refs/bisect/",
                    "refs/rewritten/",
                    "refs/worktree/",
                ]
                .iter()
                .any(|prefix| target.starts_with(prefix))
                || !git::run(root, &["check-ref-format", &target], reads)?
                    .status
                    .success()
                || git::run(
                    root,
                    &["symbolic-ref", "--quiet", "--no-recurse", &target],
                    reads,
                )?
                .status
                .code()
                    != Some(1)
            {
                return Ok(Err(PushUnavailable::UnusableFetchMapping));
            }
            targets.push(target);
        }
    }
    targets.sort();
    targets.dedup();
    Ok(Ok(targets))
}

struct TrackingUpdate {
    reference: String,
    expected: Option<Oid>,
}

fn tracking_updates(
    root: &Path,
    intent: &PushIntent,
    reads: Deadline,
) -> Result<Vec<TrackingUpdate>, RepositoryError> {
    let targets = tracking_targets(root, &intent.remote, &intent.destination, reads)?
        .map_err(|_| git::read_failed())?;
    targets
        .into_iter()
        .map(|reference| {
            Ok(TrackingUpdate {
                expected: tip(root, &reference, reads)?,
                reference,
            })
        })
        .collect()
}

fn tip(root: &Path, reference: &str, reads: Deadline) -> Result<Option<Oid>, RepositoryError> {
    let output = git::run(
        root,
        &["rev-parse", "--verify", "--quiet", reference],
        reads,
    )?;
    match output.status.code() {
        Some(0) => Ok(Some(Oid::try_from(
            git::text(&output.stdout).trim().to_owned(),
        )?)),
        Some(1) => Ok(None),
        _ => Err(git::read_failed()),
    }
}

fn ancestor(root: &Path, of: &Oid, tip: &Oid, reads: Deadline) -> Result<bool, RepositoryError> {
    let ran = git::run(
        root,
        &["merge-base", "--is-ancestor", of.as_str(), tip.as_str()],
        reads,
    )?;
    match ran.status.code() {
        Some(0) => Ok(true),
        Some(1) => Ok(false),
        _ => Err(git::read_failed()),
    }
}

/// Whether `tip` is in the history of some entry of the branch's reflog. A
/// branch without a reflog held nothing.
fn held(
    root: &Path,
    branch: &BranchRef,
    tip: &Oid,
    reads: Deadline,
) -> Result<bool, RepositoryError> {
    let entries = git::read(
        root,
        &["rev-list", "--walk-reflogs", branch.as_str(), "--"],
        reads,
    )?;
    let mut input = format!("{}\n", tip.as_str());
    for entry in git::text(&entries).lines() {
        input.push('^');
        input.push_str(entry);
        input.push('\n');
    }
    // Lists `tip` unless an entry reaches it.
    let unreached = git::read_with_input(
        root,
        &["rev-list", "--ignore-missing", "--max-count=1", "--stdin"],
        input.into_bytes(),
        reads,
    )?;
    Ok(unreached.is_empty())
}

/// A lease when the branch was rewritten after the remote-tracking tip it
/// follows: that tip is not in the branch, the branch is not merely behind it,
/// and the branch once held it, as Git's `--force-if-includes` decides. A
/// branch that diverged because someone else pushed never held that tip. With
/// no tracking tip, or tracking refs that disagree, the remote decides as
/// before.
fn mode(
    root: &Path,
    branch: &BranchRef,
    source: &Oid,
    targets: &[String],
    reads: Deadline,
) -> Result<PushMode, RepositoryError> {
    let mut tips = Vec::new();
    for target in targets {
        if let Some(oid) = tip(root, target, reads)? {
            tips.push(oid);
        }
    }
    let Some(expected) = tips.first() else {
        return Ok(PushMode::FastForward);
    };
    if tips.iter().any(|oid| oid != expected)
        || ancestor(root, expected, source, reads)?
        || ancestor(root, source, expected, reads)?
        // A reflog L1 Git cannot read offers no lease, and the remote decides.
        || !held(root, branch, expected, reads).unwrap_or(false)
    {
        return Ok(PushMode::FastForward);
    }
    let listed = git::read(
        root,
        &[
            "log",
            "--cherry-mark",
            "--right-only",
            "--no-decorate",
            "--format=%m%x00%H%x00%s",
            "-z",
            &format!("{}...{}", source.as_str(), expected.as_str()),
            "--",
        ],
        reads,
    )?;
    let mut replaced = 0;
    let mut dropped = Vec::new();
    let text = git::text(&listed);
    // Each record ends in NUL, and right of `source...expected` is never empty
    // because `expected` is not in `source`.
    let fields: Vec<_> = text
        .strip_suffix('\0')
        .unwrap_or(&text)
        .split('\0')
        .collect();
    for record in fields.chunks(3) {
        let [mark, oid, subject] = record else {
            return Err(git::malformed());
        };
        match *mark {
            "=" => replaced += 1,
            ">" => dropped.push(CommitSummary {
                oid: Oid::try_from((*oid).to_owned())?,
                subject: (*subject).to_owned(),
            }),
            _ => return Err(git::malformed()),
        }
    }
    Ok(PushMode::Lease {
        expected: expected.clone(),
        replaced,
        dropped,
    })
}

fn prepare_target(
    repository: &read::Repository,
    reads: Deadline,
    purpose: PushPurpose,
    branch: BranchRef,
    source: Oid,
    remote: &str,
    destination: BranchRef,
) -> Result<PushAvailability, RepositoryError> {
    let root = &repository.root;
    let endpoint = match remote_endpoint(root, remote, reads)? {
        Ok(endpoint) => endpoint,
        Err(reason) => return Ok(unavailable(reason)),
    };
    let targets = match tracking_targets(root, remote, &destination, reads)? {
        Ok(targets) => targets,
        Err(reason) => return Ok(unavailable(reason)),
    };
    // Publishing never replaces a branch someone else made.
    let mode = match purpose {
        PushPurpose::Upstream => mode(root, &branch, &source, &targets, reads)?,
        PushPurpose::Publish => PushMode::FastForward,
    };
    let mirror_key = format!("remote.{remote}.mirror");
    let identity = vec![
        repository.root.to_string_lossy().into_owned(),
        repository.common_dir.to_string_lossy().into_owned(),
        branch.as_str().into(),
        source.as_str().into(),
        remote.into(),
        destination.as_str().into(),
        format!("{purpose:?}"),
        endpoint.clone(),
        serde_json::to_string(&mode).map_err(|_| git::malformed())?,
    ];
    let mut policy = Vec::new();
    for key in [
        format!("remote.{remote}.url"),
        format!("remote.{remote}.pushurl"),
        format!("remote.{remote}.fetch"),
        mirror_key,
        format!("remote.{remote}.receivepack"),
        format!("remote.{remote}.vcs"),
        "core.hooksPath".into(),
        "core.sshCommand".into(),
        "push.gpgSign".into(),
        format!("branch.{}.remote", branch.name()),
        format!("branch.{}.merge", branch.name()),
        "extensions.worktreeConfig".into(),
    ] {
        let configured = git::run(
            root,
            &["config", "--null", "--show-origin", "--get-all", &key],
            reads,
        )?
        .stdout;
        policy.push((key, configured));
    }
    if purpose == PushPurpose::Publish && !usable_mapping(root, remote, &destination, reads)? {
        return Ok(unavailable(PushUnavailable::UnusableFetchMapping));
    }
    let fingerprint = sha1_smol::Sha1::from(
        serde_json::to_vec(&(identity, policy)).map_err(|_| git::malformed())?,
    )
    .digest()
    .to_string();
    let fetched = git::run(root, &["remote", "get-url", remote], reads)?;
    let tracks_endpoint =
        fetched.status.success() && git::text(&fetched.stdout).trim_end() == endpoint;
    Ok(PushAvailability::Ready {
        intent: Box::new(PushIntent {
            purpose,
            branch,
            source,
            remote: remote.into(),
            destination,
            endpoint: display_endpoint(purpose, &endpoint),
            tracks_endpoint,
            mode,
            fingerprint,
        }),
    })
}

fn publish_source(
    repository: &read::Repository,
    reads: Deadline,
) -> Result<Result<(BranchRef, Oid), PushUnavailable>, RepositoryError> {
    let (branch, source) = match attached_head(&repository.root, reads)? {
        Ok(head) => head,
        Err(reason) => return Ok(Err(reason)),
    };
    if !std::fs::symlink_metadata(repository.common_dir.join("config"))
        .is_ok_and(|metadata| metadata.is_file())
    {
        return Ok(Err(PushUnavailable::UnsupportedConfiguration));
    }
    for suffix in ["remote", "merge"] {
        if !values(
            &repository.root,
            &format!("branch.{}.{suffix}", branch.name()),
            reads,
        )?
        .is_empty()
        {
            return Ok(Err(PushUnavailable::UnsupportedConfiguration));
        }
    }
    Ok(Ok((branch, source)))
}

fn prepare_publication(
    repository: &read::Repository,
    choice: &PublishChoice,
    reads: Deadline,
) -> Result<PushAvailability, RepositoryError> {
    let (branch, source) = match publish_source(repository, reads)? {
        Ok(source) => source,
        Err(reason) => return Ok(unavailable(reason)),
    };
    prepare_target(
        repository,
        reads,
        PushPurpose::Publish,
        branch,
        source,
        &choice.remote,
        choice.destination.clone(),
    )
}

fn prepare_intent(
    repository: &read::Repository,
    intent: &PushIntent,
    reads: Deadline,
) -> Result<PushAvailability, RepositoryError> {
    match intent.purpose {
        PushPurpose::Upstream => prepare(repository, reads),
        PushPurpose::Publish => prepare_publication(
            repository,
            &PublishChoice {
                remote: intent.remote.clone(),
                destination: intent.destination.clone(),
            },
            reads,
        ),
    }
}

fn refspec_match<'a>(pattern: &str, reference: &'a str) -> Option<&'a str> {
    if let Some((prefix, suffix)) = pattern.split_once('*') {
        if suffix.contains('*') {
            return None;
        }
        reference.strip_prefix(prefix)?.strip_suffix(suffix)
    } else {
        (pattern == reference).then_some("")
    }
}

fn usable_mapping(
    root: &Path,
    remote: &str,
    destination: &BranchRef,
    reads: Deadline,
) -> Result<bool, RepositoryError> {
    let specs = values(root, &format!("remote.{remote}.fetch"), reads)?;
    let mut targets = Vec::new();
    for spec in &specs {
        if let Some(excluded) = spec.strip_prefix('^') {
            if refspec_match(excluded, destination.as_str()).is_some() {
                return Ok(false);
            }
            continue;
        }
        let spec = spec.strip_prefix('+').unwrap_or(spec);
        let Some((from, to)) = spec.split_once(':') else {
            if refspec_match(spec, destination.as_str()).is_some() {
                return Ok(false);
            }
            continue;
        };
        if let Some(capture) = refspec_match(from, destination.as_str()) {
            if from.matches('*').count() != to.matches('*').count() || to.matches('*').count() > 1 {
                return Ok(false);
            }
            let target = to.replace('*', capture);
            targets.push(target);
        }
    }
    let [target] = targets.as_slice() else {
        return Ok(false);
    };
    for spec in &specs {
        let Some((from, to)) = spec.strip_prefix('+').unwrap_or(spec).split_once(':') else {
            continue;
        };
        if let Some(capture) = refspec_match(to, target) {
            let source = from.replace('*', capture);
            let excluded = specs
                .iter()
                .filter_map(|spec| spec.strip_prefix('^'))
                .any(|pattern| refspec_match(pattern, &source).is_some());
            if source != destination.as_str() && !excluded {
                return Ok(false);
            }
        }
    }
    Ok(true)
}

fn establish_tracking(
    repository: &read::Repository,
    intent: &PushIntent,
    reads: Deadline,
) -> Result<TrackingOutcome, RepositoryError> {
    let unchanged = || Ok(prepare_intent(repository, intent, reads.renewed())?.ready_for(intent));
    if !unchanged()? {
        return Ok(TrackingOutcome::SkippedChanged {
            message: "The branch or configuration changed. Upstream was not set.".into(),
        });
    }
    git::install_tracking(
        &repository.root,
        &repository.git_config,
        &intent.branch,
        &intent.remote,
        &intent.destination,
        reads,
        unchanged,
    )?;
    let remotes = values(
        &repository.root,
        &format!("branch.{}.remote", intent.branch.name()),
        reads.renewed(),
    )?;
    let merges = values(
        &repository.root,
        &format!("branch.{}.merge", intent.branch.name()),
        reads.renewed(),
    )?;
    if remotes == [intent.remote.clone()] && merges == [intent.destination.as_str()] {
        Ok(TrackingOutcome::Set)
    } else {
        Ok(TrackingOutcome::Failed {
            message: "Effective upstream settings changed. Check branch settings in Git.".into(),
        })
    }
}

fn publication(captured: Captured, intent: &PushIntent) -> PushOutcome {
    let (source, destination) = (&intent.source, &intent.destination);
    let lease = matches!(intent.mode, PushMode::Lease { .. });
    let Captured::Completed {
        success,
        stdout,
        stderr,
    } = captured
    else {
        return PushOutcome::Uncertain {
            message: concat!(
                "Push timed out. The remote may have accepted the commit. ",
                "Check the remote before retrying."
            )
            .into(),
        };
    };
    let uncertain = || PushOutcome::Uncertain {
        message: concat!(
            "Git did not confirm publication. The remote may have accepted the commit. ",
            "Check the remote before retrying."
        )
        .into(),
    };
    let Ok(stdout) = String::from_utf8(stdout) else {
        return uncertain();
    };
    // Unclassified transport errors can follow remote acceptance.
    if stdout.is_empty() && !success && stderr::classify(&stderr) == FetchFailure::Auth {
        return PushOutcome::Failed {
            message: "Authentication failed. Check your Git credentials and remote access.".into(),
        };
    }
    let lines: Vec<_> = stdout.lines().collect();
    let [prefix @ .., header, record, "Done"] = lines.as_slice() else {
        return uncertain();
    };
    if stdout.starts_with('…')
        || prefix
            .iter()
            .any(|line| matches!(line.as_bytes(), [_, b'\t', ..]))
        || !header.starts_with("To ")
        || !stdout.ends_with('\n')
    {
        return uncertain();
    }
    let fields: Vec<_> = record.split('\t').collect();
    let [flag, refs, summary] = fields.as_slice() else {
        return uncertain();
    };
    if refs.split_once(':') != Some((source.as_str(), destination.as_str())) {
        return uncertain();
    }
    match (*flag, success) {
        (" " | "*", true) => PushOutcome::Pushed,
        ("+", true) if lease => PushOutcome::Pushed,
        ("=", true) => PushOutcome::UpToDate,
        ("!", false) if lease && *summary == "[rejected] (stale info)" => PushOutcome::Rejected {
            message: concat!(
                "The remote branch moved since you last fetched, so nothing changed. ",
                "Fetch, review, and push again."
            )
            .into(),
        },
        ("!", false)
            if summary.starts_with("[rejected]") || summary.starts_with("[remote rejected]") =>
        {
            PushOutcome::Rejected {
                message: concat!(
                    "The remote rejected this push. ",
                    "Check for newer remote commits or remote hook requirements."
                )
                .into(),
            }
        }
        _ => uncertain(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn intent(mode: PushMode) -> PushIntent {
        PushIntent {
            purpose: PushPurpose::Upstream,
            branch: BranchRef::try_from("refs/heads/main".to_owned()).unwrap(),
            source: Oid::try_from("a".repeat(40)).unwrap(),
            remote: "origin".into(),
            destination: BranchRef::try_from("refs/heads/main".to_owned()).unwrap(),
            endpoint: "local".into(),
            tracks_endpoint: true,
            mode,
            fingerprint: "f".repeat(40),
        }
    }

    fn lease() -> PushMode {
        PushMode::Lease {
            expected: Oid::try_from("b".repeat(40)).unwrap(),
            replaced: 1,
            dropped: Vec::new(),
        }
    }

    fn completed(success: bool, stdout: &str) -> Captured {
        Captured::Completed {
            success,
            stdout: stdout
                .replace("a:", &format!("{}:", "a".repeat(40)))
                .into_bytes(),
            stderr: String::new(),
        }
    }

    #[test]
    fn incomplete_capture_cannot_claim_an_authentication_refusal() {
        let outcome = publication(
            Captured::Completed {
                success: false,
                stdout: "…".as_bytes().to_vec(),
                stderr: "Permission denied (publickey).".into(),
            },
            &intent(PushMode::FastForward),
        );
        assert!(matches!(outcome, PushOutcome::Uncertain { .. }));
    }

    #[test]
    fn a_forced_update_counts_as_pushed_only_under_a_lease() {
        let forced = "To local\n+\ta:refs/heads/main\tbbb...aaa (forced update)\nDone\n";
        assert!(matches!(
            publication(completed(true, forced), &intent(PushMode::FastForward)),
            PushOutcome::Uncertain { .. }
        ));
        assert_eq!(
            publication(completed(true, forced), &intent(lease())),
            PushOutcome::Pushed
        );
        let stale = "To local\n!\ta:refs/heads/main\t[rejected] (stale info)\nDone\n";
        let PushOutcome::Rejected { message } =
            publication(completed(false, stale), &intent(lease()))
        else {
            panic!("expected a rejection");
        };
        assert!(message.starts_with("The remote branch moved"), "{message}");
    }

    #[test]
    fn incomplete_or_inconsistent_porcelain_never_claims_no_publication() {
        for output in [
            "",
            "Done\n",
            "…\n=\ta:refs/heads/main\t[up to date]\nDone\n",
            " \ta:refs/heads/main\tx\n",
            " \ta:refs/heads/other\tx\nDone\n",
            " \ta:refs/heads/main\tx\n \tb:refs/heads/other\tx\nDone\n",
            "To local\n!\ta:refs/heads/main\t[rejected] reason\nWrong\n",
            "…hook output\nTo local\n \ta:refs/heads/main\tupdated\nDone\n",
            "To other\n \ta:refs/heads/other\tupdated\nDone\nTo local\n \ta:refs/heads/main\tupdated\nDone\n",
            "hook output\nTo local\n \ta:refs/heads/main\tupdated\nDone",
        ] {
            assert!(
                matches!(
                    publication(completed(true, output), &intent(PushMode::FastForward)),
                    PushOutcome::Uncertain { .. }
                ),
                "{output}"
            );
        }
    }
}
