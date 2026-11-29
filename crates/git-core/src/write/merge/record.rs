use super::{
    MergeContext, MergeOutcome, MergePlan, MergeReview, MergeSession, MergeSource, MergeTracking,
};
use crate::{
    ErrorKind, Oid, RepositoryError,
    git::WriteDeadline,
    write::{
        BranchTip, EntryId, MergeTxn, Repo,
        store::{EntryObjects, Identity, Objects},
    },
};
use serde::{Deserialize, Serialize};
use std::{
    fs,
    io::{self, Write as _},
    path::{Path, PathBuf},
};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub(super) enum SessionPhase {
    Starting,
    FastForwarding,
    Active,
    Finishing { tree: Oid },
    Aborting,
    Closed { outcome: MergeOutcome },
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct Record {
    pub(super) version: u32,
    pub(super) identity: Identity,
    pub(super) session: MergeSession,
    pub(super) phase: SessionPhase,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct V1Review {
    root: String,
    destination: BranchTip,
    source: MergeSource,
    tracking: MergeTracking,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct V1Session {
    id: EntryId,
    review: V1Review,
    footprint: Vec<String>,
    suggested_message: String,
}

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase", deny_unknown_fields)]
enum V1Outcome {
    Started {
        problem: Option<String>,
    },
    Finished {
        commit: Oid,
        problem: Option<String>,
    },
    Aborted,
    NotStarted {
        problem: String,
    },
}

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase", deny_unknown_fields)]
enum V1Phase {
    Starting,
    Active,
    Finishing { tree: Oid },
    Aborting,
    Closed { outcome: V1Outcome },
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct V1Record {
    version: u32,
    identity: Identity,
    session: V1Session,
    phase: V1Phase,
}

#[derive(Deserialize)]
#[serde(untagged)]
enum StoredRecord {
    Current(Record),
    Legacy(V1Record),
}

fn decode_record(value: StoredRecord) -> Result<Record, RepositoryError> {
    match value {
        StoredRecord::Current(record) if record.version == 2 => Ok(record),
        StoredRecord::Legacy(old) if old.version == 1 => {
            let phase = match old.phase {
                V1Phase::Starting => SessionPhase::Starting,
                V1Phase::Active => SessionPhase::Active,
                V1Phase::Finishing { tree } => SessionPhase::Finishing { tree },
                V1Phase::Aborting => SessionPhase::Aborting,
                V1Phase::Closed { outcome } => SessionPhase::Closed {
                    outcome: match outcome {
                        V1Outcome::Started { problem } => MergeOutcome::Started { problem },
                        V1Outcome::Finished { commit, problem } => {
                            MergeOutcome::Finished { commit, problem }
                        }
                        V1Outcome::Aborted => MergeOutcome::Aborted,
                        V1Outcome::NotStarted { problem } => MergeOutcome::NotStarted { problem },
                    },
                },
            };
            Ok(Record {
                version: 2,
                identity: old.identity,
                phase,
                session: MergeSession {
                    id: old.session.id,
                    footprint: old.session.footprint,
                    conflicted: None,
                    suggested_message: old.session.suggested_message,
                    review: MergeReview {
                        root: old.session.review.root,
                        destination: old.session.review.destination,
                        source: old.session.review.source,
                        context: MergeContext::Upstream {
                            tracking: old.session.review.tracking,
                        },
                        plan: MergePlan::MergeCommit,
                        prediction: None,
                    },
                },
            })
        }
        StoredRecord::Current(_) | StoredRecord::Legacy(_) => Err(storage(
            "Unsupported merge session version. Preserve the session files and use a compatible L1 Git version.",
        )),
    }
}

pub(super) fn storage(error: impl std::fmt::Display) -> RepositoryError {
    RepositoryError::new(
        ErrorKind::UnreadablePath,
        format!(
            "L1 Git cannot read or persist the merge session. Preserve its files and resolve this before changing the repository. {error}"
        ),
    )
}

pub(super) fn base(repo: &Repo) -> PathBuf {
    repo.git_dir.join("l1git").join("merge")
}
pub(super) fn directory(repo: &Repo, id: EntryId) -> PathBuf {
    base(repo).join(id.to_string())
}

pub(crate) fn checked_dir(path: &Path) -> Result<(), RepositoryError> {
    match fs::symlink_metadata(path) {
        Ok(meta) if meta.is_dir() && !meta.file_type().is_symlink() => Ok(()),
        Ok(_) => Err(storage(format!(
            "{} is not an ordinary directory.",
            path.display()
        ))),
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            super::store::private_folder()
                .create(path)
                .map_err(storage)?;
            sync_dir(
                path.parent()
                    .ok_or_else(|| storage("Missing session parent."))?,
            )
        }
        Err(error) => Err(storage(error)),
    }
}

fn sync_dir(path: &Path) -> Result<(), RepositoryError> {
    #[cfg(unix)]
    fs::File::open(path)
        .and_then(|file| file.sync_all())
        .map_err(storage)?;
    #[cfg(not(unix))]
    let _ = path;
    Ok(())
}

pub(crate) fn persist<T: Serialize>(path: &Path, value: &T) -> Result<(), RepositoryError> {
    let temporary = path.with_extension(format!("{}.tmp", EntryId::after(None)));
    let mut options = fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut file = options.open(&temporary).map_err(storage)?;
    file.write_all(&serde_json::to_vec(value).map_err(storage)?)
        .map_err(storage)?;
    file.sync_all().map_err(storage)?;
    fs::rename(&temporary, path).map_err(storage)?;
    sync_dir(
        path.parent()
            .ok_or_else(|| storage("Missing session parent."))?,
    )
}

pub(crate) fn read<T: serde::de::DeserializeOwned>(
    path: &Path,
) -> Result<Option<T>, RepositoryError> {
    match fs::symlink_metadata(path) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Ok(meta) if meta.is_file() && !meta.file_type().is_symlink() => {}
        Ok(_) => return Err(storage("The session record is not an ordinary file.")),
        Err(error) => return Err(storage(error)),
    }
    serde_json::from_slice(&fs::read(path).map_err(storage)?)
        .map(Some)
        .map_err(storage)
}

impl Record {
    pub(super) fn save(&self, repo: &Repo) -> Result<(), RepositoryError> {
        persist(&directory(repo, self.session.id).join("state.json"), self)
    }

    pub(super) fn close(
        &mut self,
        repo: &Repo,
        outcome: MergeOutcome,
    ) -> Result<(), RepositoryError> {
        self.phase = SessionPhase::Closed { outcome };
        self.save(repo)
    }

    pub(super) fn objects(&self, repo: &Repo) -> EntryObjects {
        EntryObjects::for_merge(&directory(repo, self.session.id), self.session.id)
    }

    pub(super) fn keep(
        &self,
        repo: &Repo,
        deadline: WriteDeadline,
        tips: Vec<Oid>,
    ) -> Result<(), RepositoryError> {
        let txn = MergeTxn::begin(repo, deadline)?;
        self.objects(repo)
            .keep(txn.runner(), &Objects::exact(tips))?;
        fn sync_files(path: &Path) -> Result<(), RepositoryError> {
            for entry in fs::read_dir(path).map_err(storage)? {
                let path = entry.map_err(storage)?.path();
                if path.is_dir() {
                    sync_files(&path)?;
                } else {
                    #[cfg(windows)]
                    let permissions = fs::metadata(&path).map_err(storage)?.permissions();
                    #[cfg(windows)]
                    if permissions.readonly() {
                        let mut writable = permissions.clone();
                        #[expect(
                            clippy::permissions_set_readonly_false,
                            reason = "Windows readonly is a file attribute; original permissions are restored below"
                        )]
                        writable.set_readonly(false);
                        fs::set_permissions(&path, writable).map_err(storage)?;
                    }
                    let synced = fs::OpenOptions::new()
                        .read(true)
                        .write(cfg!(windows))
                        .open(&path)
                        .and_then(|file| file.sync_all());
                    #[cfg(windows)]
                    let restored = fs::set_permissions(&path, permissions);
                    synced.map_err(storage)?;
                    #[cfg(windows)]
                    restored.map_err(storage)?;
                }
            }
            sync_dir(path)
        }
        sync_files(&directory(repo, self.session.id))
    }
}

pub(super) fn load(repo: &Repo) -> Result<Option<Record>, RepositoryError> {
    for path in [repo.git_dir.join("l1git"), base(repo)] {
        match fs::symlink_metadata(&path) {
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
            Ok(meta) if meta.is_dir() && !meta.file_type().is_symlink() => {}
            Ok(_) => return Err(storage("The merge directory is not an ordinary directory.")),
            Err(error) => return Err(storage(error)),
        }
    }
    let Some(id) = read::<EntryId>(&base(repo).join("current.json"))? else {
        return Ok(None);
    };
    load_id(repo, id).map(Some)
}

pub(super) fn load_id(repo: &Repo, id: EntryId) -> Result<Record, RepositoryError> {
    let dir = directory(repo, id);
    let meta = fs::symlink_metadata(&dir).map_err(storage)?;
    if !meta.is_dir() || meta.file_type().is_symlink() {
        return Err(storage("Invalid session directory."));
    }
    let record = decode_record(
        read(&dir.join("state.json"))?.ok_or_else(|| storage("Missing session record."))?,
    )?;
    let phase_matches_plan = match record.phase {
        SessionPhase::FastForwarding => record.session.review.plan == MergePlan::FastForward,
        SessionPhase::Starting
        | SessionPhase::Active
        | SessionPhase::Finishing { .. }
        | SessionPhase::Aborting => record.session.review.plan == MergePlan::MergeCommit,
        SessionPhase::Closed { .. } => true,
    };
    if !phase_matches_plan
        || record.identity != Identity::of(&repo.git_dir)?
        || record.session.id != id
        || record.session.review.root != repo.root()
    {
        return Err(storage(
            "The session belongs to a different worktree or format.",
        ));
    }
    Ok(record)
}
