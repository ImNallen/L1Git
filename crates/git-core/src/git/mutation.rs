use super::{CapturedPipe, NoHooks, POLL, base, process::Group, text, without_prompts};
use crate::{BranchRef, ErrorKind, Oid, RepositoryError};
use std::{
    io,
    path::Path,
    process::Stdio,
    sync::atomic::{AtomicBool, Ordering},
    thread,
    time::{Duration, Instant},
};

pub(crate) enum Mutation<'a> {
    UpdateTracking {
        reference: &'a str,
        source: &'a Oid,
        expected: Option<&'a Oid>,
    },
    Push {
        remote: &'a str,
        source: &'a Oid,
        destination: &'a BranchRef,
        /// The remote tip a rewritten branch replaces. Git refuses the push
        /// unless the remote branch is still there.
        lease: Option<&'a Oid>,
    },
    /// Every branch of `remote` with pruning, or only `branch`, the full name of
    /// one branch there. Git then moves that branch's remote-tracking ref as the
    /// remote's fetch refspecs map it.
    Fetch {
        remote: &'a str,
        branch: Option<&'a str>,
    },
    /// Only the objects behind `oids`. Git moves no ref.
    FetchCommits {
        remote: &'a str,
        oids: &'a [Oid],
    },
    ProbeFastForward {
        branch: &'a BranchRef,
        to: &'a Oid,
    },
    MoveRef {
        branch: &'a BranchRef,
        from: &'a Oid,
        to: &'a Oid,
    },
    MergeFastForward {
        to: &'a Oid,
    },
    Init {
        target: &'a str,
    },
    Clone {
        url: &'a str,
        target: &'a str,
    },
}

impl Mutation<'_> {
    fn args(&self) -> Vec<String> {
        let owned = |args: &[&str]| args.iter().map(|arg| (*arg).to_owned()).collect();
        match self {
            Self::Push {
                remote,
                source,
                destination,
                lease,
            } => {
                let mut args: Vec<String> = owned(&[
                    &format!("--config-env=remote.{remote}.mirror=L1GIT_PUSH_MIRROR"),
                    // Git reverses positive mappings when matching negative refspecs.
                    // The identity mapping makes this exclusion work with wildcard mappings.
                    "-c",
                    &format!("remote.{remote}.fetch={0}:{0}", destination.as_str()),
                    "-c",
                    &format!("remote.{remote}.fetch=^{}", destination.as_str()),
                    "-c",
                    "push.pushOption=",
                    "push",
                    "--porcelain",
                    "--no-force",
                ]);
                // An explicit expected value, so Git never falls back to the
                // remote-tracking ref, which a background fetch may have moved.
                args.extend(lease.map(|expected| {
                    format!(
                        "--force-with-lease={}:{}",
                        destination.as_str(),
                        expected.as_str()
                    )
                }));
                args.extend(owned(&[
                    "--no-follow-tags",
                    "--recurse-submodules=no",
                    "--",
                    remote,
                    &format!("{}:{}", source.as_str(), destination.as_str()),
                ]));
                args
            }
            Self::UpdateTracking {
                reference,
                source,
                expected,
            } => owned(&[
                "update-ref",
                "--no-deref",
                "-m",
                "l1git: push",
                reference,
                source.as_str(),
                &expected.map_or_else(
                    || "0".repeat(source.as_str().len()),
                    |oid| oid.as_str().to_owned(),
                ),
            ]),
            Self::Fetch { remote, branch } => {
                let mut args = vec!["fetch"];
                if branch.is_none() {
                    args.push("--prune");
                }
                args.extend([
                    "--no-prune-tags",
                    "--no-write-fetch-head",
                    "--no-auto-maintenance",
                    "--recurse-submodules=no",
                    "--",
                    remote,
                ]);
                args.extend(branch);
                owned(&args)
            }
            Self::FetchCommits { remote, oids } => {
                let mut args = owned(&[
                    // Git 2.48 and 2.49 update the remote HEAD on any fetch.
                    "-c",
                    &format!("remote.{remote}.followRemoteHEAD=never"),
                    // A bundle's branches would become refs.
                    "-c",
                    "fetch.bundleURI=",
                    "fetch",
                    "--no-tags",
                    "--no-prune",
                    "--no-prune-tags",
                    // Without it a configured refspec such as `+*:refs/x/*`
                    // gives each commit a ref.
                    "--refmap=",
                    "--no-write-fetch-head",
                    "--no-auto-maintenance",
                    "--recurse-submodules=no",
                    "--end-of-options",
                    remote,
                ]);
                args.extend(oids.iter().map(|oid| oid.as_str().to_owned()));
                args
            }
            // The probe reads only this repository, so a ban on the file
            // transport does not apply to it.
            Self::ProbeFastForward { branch, to } => owned(&[
                "-c",
                "protocol.file.allow=always",
                "fetch",
                "--dry-run",
                "--no-write-fetch-head",
                "--no-auto-maintenance",
                "--recurse-submodules=no",
                ".",
                &format!("{}:{}", to.as_str(), branch.as_str()),
            ]),
            Self::MoveRef { branch, from, to } => owned(&[
                "update-ref",
                "-m",
                "l1git: fast-forward",
                branch.as_str(),
                to.as_str(),
                from.as_str(),
            ]),
            Self::MergeFastForward { to } => owned(&["merge", "--ff-only", to.as_str()]),
            Self::Init { target } => owned(&["init", "--quiet", "--", target]),
            Self::Clone { url, target } => owned(&["clone", "--quiet", "--", url, target]),
        }
    }
}

pub(crate) enum Finished {
    Succeeded,
    Failed { stderr: String },
    TimedOut,
}

pub(crate) fn mutate(
    path: &Path,
    mutation: Mutation<'_>,
    deadline: Duration,
) -> Result<Finished, RepositoryError> {
    mutate_with(path, mutation, deadline, None)
}

pub(crate) fn mutate_with(
    path: &Path,
    mutation: Mutation<'_>,
    deadline: Duration,
    hooks: Option<&NoHooks>,
) -> Result<Finished, RepositoryError> {
    let never = AtomicBool::new(false);
    let captured = match capture(path, mutation, deadline, &never, hooks)? {
        Stoppable::Ran(captured) => captured,
        Stoppable::Stopped => Captured::TimedOut,
    };
    Ok(match captured {
        Captured::Completed { success: true, .. } => Finished::Succeeded,
        Captured::Completed { stderr, .. } => Finished::Failed { stderr },
        Captured::TimedOut => Finished::TimedOut,
    })
}

pub(crate) enum Captured {
    Completed {
        success: bool,
        stdout: Vec<u8>,
        stderr: String,
    },
    TimedOut,
}

pub(crate) enum Stoppable {
    Ran(Captured),
    Stopped,
}

pub(crate) fn capture_mutation(
    path: &Path,
    mutation: Mutation<'_>,
    deadline: Duration,
) -> Result<Captured, RepositoryError> {
    let never = AtomicBool::new(false);
    Ok(match capture_until(path, mutation, deadline, &never)? {
        Stoppable::Ran(captured) => captured,
        Stoppable::Stopped => Captured::TimedOut,
    })
}

/// Stops Git and every process it started once `stop` turns true.
pub(crate) fn capture_until(
    path: &Path,
    mutation: Mutation<'_>,
    deadline: Duration,
    stop: &AtomicBool,
) -> Result<Stoppable, RepositoryError> {
    capture(path, mutation, deadline, stop, None)
}

fn capture(
    path: &Path,
    mutation: Mutation<'_>,
    deadline: Duration,
    stop: &AtomicBool,
    hooks: Option<&NoHooks>,
) -> Result<Stoppable, RepositoryError> {
    let merge = matches!(mutation, Mutation::MergeFastForward { .. });
    let push = matches!(mutation, Mutation::Push { .. });
    let mut command = base(path, merge);
    if let Some(hooks) = hooks {
        hooks.apply(&mut command);
    }
    if merge {
        command.env("GIT_REFLOG_ACTION", "l1git fast-forward");
    }
    if push {
        command
            .env("L1GIT_PUSH_MIRROR", "false")
            .env("GIT_ASKPASS", "/usr/bin/false");
    }
    without_prompts(&mut command)
        .args(mutation.args())
        .stdin(Stdio::null())
        .stdout(if push { Stdio::piped() } else { Stdio::null() })
        .stderr(Stdio::piped());
    let started = Instant::now();
    let mut child = Group::spawn(command)?;
    let stderr = CapturedPipe::drain(child.child.stderr.take());
    let stdout = CapturedPipe::drain(child.child.stdout.take());
    let failed = |error: io::Error| {
        RepositoryError::new(ErrorKind::GitFailed, format!("Could not run Git: {error}"))
    };
    loop {
        let exited = match child.exited() {
            Ok(exited) => exited,
            Err(error) => {
                child.stop();
                return Err(failed(error));
            }
        };
        if exited {
            let status = child.wait().map_err(failed)?;
            let stderr = stderr.after_exit();
            return Ok(Stoppable::Ran(Captured::Completed {
                success: status.success(),
                stdout: stdout.after_exit(),
                stderr: text(&stderr),
            }));
        }
        if stop.load(Ordering::SeqCst) {
            child.stop();
            return Ok(Stoppable::Stopped);
        }
        if started.elapsed() >= deadline {
            child.stop();
            return Ok(Stoppable::Ran(Captured::TimedOut));
        }
        thread::sleep(POLL);
    }
}
