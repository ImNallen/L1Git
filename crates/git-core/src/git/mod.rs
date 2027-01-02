mod config_file;
mod hooks;
mod merge_tree;
mod mutation;
mod process;
#[cfg(windows)]
mod windows;
mod write;

pub(crate) use config_file::{install_config_values, install_tracking};
pub(crate) use hooks::{HOOK_OFF, NoHooks, defined as defined_hooks};
pub(crate) use merge_tree::{Merging, listed_paths, merge_tree};
pub(crate) use mutation::{
    Captured, Finished, Mutation, Stoppable, capture_mutation, capture_until, mutate, mutate_with,
};
use process::Group;
pub(crate) use process::HeldIndexLock;
pub use process::stop_all_git;
pub(crate) use write::{LocalWrite, Write, WriteDeadline, Wrote};

use crate::{ErrorKind, RepositoryError};
use std::{
    io::{self, Read, Write as _},
    path::Path,
    process::{ChildStdout, Command, ExitStatus, Stdio},
    sync::mpsc,
    thread,
    time::{Duration, Instant},
};

/// The Git that `git` on `PATH` names. On macOS `/usr/bin/git` is an xcrun
/// shim that adds milliseconds to every spawn, so this skips to the Git it runs.
fn program() -> &'static Path {
    #[cfg(target_os = "macos")]
    {
        static DEVELOPER: std::sync::OnceLock<std::path::PathBuf> = std::sync::OnceLock::new();
        let first = std::env::var_os("PATH").and_then(|paths| {
            std::env::split_paths(&paths)
                .map(|dir| dir.join("git"))
                .find(|git| git.is_file())
        });
        if first.as_deref() == Some(Path::new("/usr/bin/git")) {
            return DEVELOPER.get_or_init(|| {
                Command::new("/usr/bin/xcrun")
                    .args(["--find", "git"])
                    .stdin(Stdio::null())
                    .stderr(Stdio::null())
                    .output()
                    .ok()
                    .filter(|output| output.status.success())
                    .and_then(|output| String::from_utf8(output.stdout).ok())
                    .map(|found| std::path::PathBuf::from(found.trim_end()))
                    .filter(|git| git.is_file())
                    .unwrap_or_else(|| "git".into())
            });
        }
    }
    Path::new("git")
}

fn base(path: &Path, lazy_fetch: bool) -> Command {
    let mut command = Command::new(program());
    for (key, _) in std::env::vars_os() {
        if key.to_string_lossy().starts_with("GIT_") {
            command.env_remove(key);
        }
    }
    if !lazy_fetch {
        command.arg("--no-lazy-fetch");
    }
    command
        .args([
            "--no-pager",
            "-c",
            "color.ui=false",
            "-c",
            "diff.suppressBlankEmpty=false",
            "-c",
            "log.showSignature=false",
            "-c",
            "core.quotePath=false",
            "-C",
        ])
        .arg(path)
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("GIT_OPTIONAL_LOCKS", "0")
        .env("GIT_NO_REPLACE_OBJECTS", "1")
        .env("LC_ALL", "C")
        .stdin(Stdio::null());
    command
}

fn without_prompts(command: &mut Command) -> &mut Command {
    command
        .env("SSH_ASKPASS", "/usr/bin/false")
        .env("SSH_ASKPASS_REQUIRE", "force")
        .env("GCM_INTERACTIVE", "never")
}

fn command(path: &Path, args: &[&str]) -> Command {
    let mut command = base(path, false);
    command.args(args);
    command
}

/// Reads only objects. Without the index Git starts no file system monitor, and
/// an unreadable index does not matter.
fn objects_command(path: &Path, args: &[&str]) -> Command {
    let mut command = base(path, false);
    command
        .args(["-c", "core.fsmonitor=false"])
        .args(args)
        .env("GIT_INDEX_FILE", "")
        .env("GIT_ATTR_NOSYSTEM", "1");
    command
}

fn quitting() -> RepositoryError {
    RepositoryError::new(
        ErrorKind::GitFailed,
        "L1 Git is quitting, so it did not run Git.",
    )
}

fn spawn_error(error: io::Error) -> RepositoryError {
    if error.kind() == io::ErrorKind::NotFound {
        RepositoryError::new(
            ErrorKind::GitMissing,
            "Git is not installed or is not on PATH. Install Git and try again.",
        )
    } else {
        RepositoryError::new(ErrorKind::GitFailed, format!("Could not run Git: {error}"))
    }
}

/// Every local read L1 Git serves. Each gets one deadline for all of its Git
/// commands, about 100 times or more its run time on the large fixture.
/// Branch status starts its deadline again after a fetch, probe, ref move, or
/// merge.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum LocalRead {
    Snapshot,
    /// Walks every commit, not a page of them.
    HistorySearch,
    Refs,
    CommitDetail,
    LineStats,
    FilePatch,
    RangeFiles,
    RangePatches,
    RangePatch,
    SinceReview,
    FileHistory,
    Blame,
    WorktreeStatus,
    WorktreePatch,
    ConflictFile,
    ConflictSummary,
    OperationProbe,
    BranchStatus,
    BranchMerged,
    WorktreeReview,
    PullCheckout,
    /// What the repository watcher reads: where a worktree's Git dirs are,
    /// which changed paths Git ignores, and on Linux which folders it ignores.
    Watch,
}

impl LocalRead {
    pub(crate) const fn budget(self) -> Duration {
        Duration::from_secs(match self {
            Self::Snapshot | Self::HistorySearch => 120,
            Self::Refs
            | Self::LineStats
            | Self::WorktreeStatus
            | Self::ConflictFile
            | Self::ConflictSummary
            | Self::OperationProbe
            | Self::WorktreePatch
            | Self::BranchMerged
            | Self::WorktreeReview
            | Self::PullCheckout
            | Self::Watch => 30,
            Self::CommitDetail | Self::FilePatch => 20,
            Self::RangeFiles
            | Self::RangePatches
            | Self::RangePatch
            | Self::SinceReview
            | Self::FileHistory
            | Self::Blame
            | Self::BranchStatus => 60,
        })
    }

    const fn subject(self) -> &'static str {
        match self {
            Self::Snapshot => "the commit history",
            Self::HistorySearch => "the whole history",
            Self::Refs => "the branches",
            Self::CommitDetail => "this commit",
            Self::LineStats => "the line counts",
            Self::FilePatch | Self::RangePatch => "this file's diff",
            Self::RangeFiles => "the changed files",
            Self::RangePatches => "the diffs of the changed files",
            Self::SinceReview => "the changes since your review",
            Self::FileHistory => "this file's history",
            Self::Blame => "this file's blame",
            Self::WorktreeStatus => "the worktree status",
            Self::ConflictFile => "this conflict",
            Self::ConflictSummary => "the conflicts",
            Self::OperationProbe => "the operation in progress",
            Self::WorktreePatch => "this file's changes",
            Self::BranchStatus => "the branch status",
            Self::BranchMerged => "whether the branch is merged",
            Self::WorktreeReview => "what the new worktree would check out",
            Self::PullCheckout => "the pull request's local copy",
            Self::Watch => "what to watch for outside changes",
        }
    }
}

#[derive(Debug, Clone, Copy)]
enum Work {
    Read(LocalRead),
    Write(LocalWrite),
}

#[derive(Debug, Clone, Copy)]
pub(crate) struct Deadline {
    work: Work,
    budget: Duration,
    at: Instant,
}

impl Deadline {
    pub(crate) fn of(read: LocalRead) -> Self {
        Self::start(read, read.budget())
    }

    pub(crate) fn start(read: LocalRead, budget: Duration) -> Self {
        Self::new(Work::Read(read), budget)
    }

    fn new(work: Work, budget: Duration) -> Self {
        Self {
            work,
            budget,
            at: Instant::now() + budget,
        }
    }

    pub(crate) fn renewed(self) -> Self {
        Self::new(self.work, self.budget)
    }

    pub(crate) fn remaining(&self) -> Duration {
        self.at.saturating_duration_since(Instant::now())
    }

    fn expired(&self) -> RepositoryError {
        let budget = if self.budget.subsec_millis() == 0 {
            format!("{} s", self.budget.as_secs())
        } else {
            format!("{} ms", self.budget.as_millis())
        };
        RepositoryError::new(
            ErrorKind::TimedOut,
            match self.work {
                Work::Read(read) => format!(
                    "Reading {} took longer than {budget}, so L1 Git stopped Git. Retry. If it happens again, check for a slow disk or a Git filter that does not finish.",
                    read.subject()
                ),
                Work::Write(write) => format!(
                    "{} took longer than {budget}, so L1 Git stopped Git. {} Retry. If it happens again, check for a Git filter or hook that does not finish.",
                    write.doing(),
                    write.left_behind()
                ),
            },
        )
    }

    fn broken(&self) -> RepositoryError {
        match self.work {
            Work::Read(_) => read_failed(),
            Work::Write(write) => RepositoryError::new(
                ErrorKind::GitFailed,
                format!(
                    "Git stopped unexpectedly while {}. {} Retry.",
                    write.doing().to_lowercase(),
                    write.left_behind()
                ),
            ),
        }
    }
}

struct Ran<T> {
    status: ExitStatus,
    stdout: T,
    stderr: CapturedPipe,
}

fn execute(
    command: Command,
    deadline: Deadline,
    input: Option<Vec<u8>>,
    cap: Option<usize>,
    stop: Option<&dyn Fn() -> bool>,
) -> Result<Ran<Capped>, RepositoryError> {
    execute_reading(command, deadline, input, stop, move |pipe| {
        capped(pipe, cap)
    })
}

/// Spawns Git in its own process group so an expired deadline, or `stop`
/// turning true, stops every process it started, such as a clean filter.
fn execute_reading<T: Send + 'static>(
    mut command: Command,
    deadline: Deadline,
    input: Option<Vec<u8>>,
    stop: Option<&dyn Fn() -> bool>,
    read: impl FnOnce(&mut ChildStdout) -> io::Result<T> + Send + 'static,
) -> Result<Ran<T>, RepositoryError> {
    command
        .stdin(if input.is_some() {
            Stdio::piped()
        } else {
            Stdio::null()
        })
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let mut child = Group::spawn(command)?;
    // Writing from another thread keeps a full stdout pipe from blocking Git.
    let writer = child
        .child
        .stdin
        .take()
        .zip(input)
        .map(|(mut stdin, input)| thread::spawn(move || stdin.write_all(&input)));
    let stderr = CapturedPipe::drain(child.child.stderr.take());
    let Some(mut pipe) = child.child.stdout.take() else {
        child.stop();
        return Err(deadline.broken());
    };
    let (sender, receiver) = mpsc::channel();
    thread::spawn(move || {
        let _ = sender.send(read(&mut pipe));
    });
    let stdout = loop {
        let wait = if cfg!(windows) || stop.is_some() {
            deadline.remaining().min(POLL)
        } else {
            deadline.remaining()
        };
        match receiver.recv_timeout(wait) {
            Ok(Ok(stdout)) => break stdout,
            Ok(Err(_)) => {
                child.stop();
                return Err(deadline.broken());
            }
            Err(mpsc::RecvTimeoutError::Timeout) if stop.is_some_and(|stop| stop()) => {
                child.stop();
                return Err(deadline.broken());
            }
            Err(mpsc::RecvTimeoutError::Timeout) if !deadline.remaining().is_zero() => {
                #[cfg(windows)]
                if matches!(child.exited(), Ok(true)) {
                    child.job.terminate();
                }
            }
            Err(_) => {
                child.stop();
                return Err(deadline.expired());
            }
        }
    };
    let mut pause = FIRST_EXIT_POLL;
    let status = loop {
        match child.exited() {
            Ok(true) => break child.wait().map_err(|_| deadline.broken())?,
            Ok(false) if deadline.remaining().is_zero() => {
                child.stop();
                return Err(deadline.expired());
            }
            Ok(false) => {
                thread::sleep(pause);
                pause = (pause * 2).min(LAST_EXIT_POLL);
            }
            Err(_) => {
                child.stop();
                return Err(deadline.broken());
            }
        }
    };
    if let Some(writer) = writer {
        match writer.join() {
            Ok(Ok(())) => {}
            Ok(Err(error)) if error.kind() == io::ErrorKind::BrokenPipe && !status.success() => {}
            _ => return Err(deadline.broken()),
        }
    }
    Ok(Ran {
        status,
        stdout,
        stderr,
    })
}

fn capped(pipe: &mut impl Read, cap: Option<usize>) -> io::Result<Capped> {
    let mut kept = Vec::new();
    let Some(cap) = cap else {
        pipe.read_to_end(&mut kept)?;
        return Ok(Capped::Within(kept));
    };
    pipe.take(cap as u64 + 1).read_to_end(&mut kept)?;
    let rest = io::copy(pipe, &mut io::sink())?;
    Ok(if kept.len() <= cap {
        Capped::Within(kept)
    } else {
        Capped::Over(kept.len() as u64 + rest)
    })
}

/// The status and output of a Git command. Its stderr is read only on exit
/// 129, to name a Git too old to run, so a process that holds stderr open
/// cannot delay any other exit.
pub(crate) struct Exit {
    pub(crate) status: ExitStatus,
    pub(crate) stdout: Vec<u8>,
}

fn whole(ran: Ran<Capped>) -> Result<Exit, RepositoryError> {
    let Capped::Within(stdout) = ran.stdout else {
        return Err(read_failed());
    };
    if ran.status.code() == Some(129)
        && let Some(error) = too_old(ran.status.code(), &text(&ran.stderr.after_exit()))
    {
        return Err(error);
    }
    Ok(Exit {
        status: ran.status,
        stdout,
    })
}

pub(crate) fn run(path: &Path, args: &[&str], deadline: Deadline) -> Result<Exit, RepositoryError> {
    whole(execute(command(path, args), deadline, None, None, None)?)
}

/// `run` with `input` on stdin, stopping Git once `stop` turns true.
pub(crate) fn run_until(
    path: &Path,
    args: &[&str],
    input: Option<Vec<u8>>,
    deadline: Deadline,
    stop: &dyn Fn() -> bool,
) -> Result<Exit, RepositoryError> {
    whole(execute(
        command(path, args),
        deadline,
        input,
        None,
        Some(stop),
    )?)
}

pub(crate) fn run_objects(
    path: &Path,
    args: &[&str],
    deadline: Deadline,
) -> Result<Exit, RepositoryError> {
    whole(execute(
        objects_command(path, args),
        deadline,
        None,
        None,
        None,
    )?)
}

pub(crate) fn config_flag(
    path: &Path,
    key: &str,
    if_unset: bool,
    deadline: Deadline,
) -> Result<bool, RepositoryError> {
    let output = run(path, &["config", "--type=bool", "--get", key], deadline)?;
    match output.status.code() {
        Some(0) => Ok(output.stdout == b"true\n"),
        Some(1) => Ok(if_unset),
        _ => Err(malformed()),
    }
}

/// `name` as Git reads it from its command line. Under
/// `core.precomposeunicode`, Git on macOS composes each argument's
/// decomposed characters its own way, which is not NFC, so `git tag` stores
/// a decomposed name composed. `git config --default` echoes an argument
/// after that step.
pub(crate) fn precomposed(
    path: &Path,
    name: &str,
    deadline: Deadline,
) -> Result<String, RepositoryError> {
    if name.is_ascii() {
        return Ok(name.to_owned());
    }
    let default = format!("--default={name}");
    let echoed = read(
        path,
        &[
            "config",
            "--file",
            "/dev/null",
            &default,
            "--get",
            "l1git.name",
        ],
        deadline,
    )?;
    Ok(line(&echoed))
}

/// `base()` passes `--no-lazy-fetch`, which Git before 2.45 rejects.
fn too_old(code: Option<i32>, stderr: &str) -> Option<RepositoryError> {
    (code == Some(129) && stderr.contains("no-lazy-fetch")).then(|| {
        RepositoryError::new(
            ErrorKind::GitFailed,
            "L1 Git requires Git 2.45 or later. Update Git and try again.",
        )
    })
}

pub(crate) fn read_failed() -> RepositoryError {
    RepositoryError::new(
        ErrorKind::GitFailed,
        "Git could not read this repository. Check its permissions and missing objects. For a partial clone, fetch the required objects with Git, then refresh.",
    )
}

fn succeeded(output: Exit) -> Result<Vec<u8>, RepositoryError> {
    if !output.status.success() {
        return Err(read_failed());
    }
    Ok(output.stdout)
}

pub(crate) fn read(
    path: &Path,
    args: &[&str],
    deadline: Deadline,
) -> Result<Vec<u8>, RepositoryError> {
    succeeded(run(path, args, deadline)?)
}

pub(crate) fn read_until(
    path: &Path,
    args: &[&str],
    deadline: Deadline,
    stop: &dyn Fn() -> bool,
) -> Result<Vec<u8>, RepositoryError> {
    succeeded(run_until(path, args, None, deadline, stop)?)
}

pub(crate) fn read_with_input(
    path: &Path,
    args: &[&str],
    input: Vec<u8>,
    deadline: Deadline,
) -> Result<Vec<u8>, RepositoryError> {
    succeeded(whole(execute(
        command(path, args),
        deadline,
        Some(input),
        None,
        None,
    )?)?)
}

pub(crate) enum Capped {
    Within(Vec<u8>),
    Over(u64),
}

pub(crate) struct CappedRun {
    pub(crate) code: Option<i32>,
    pub(crate) stdout: Capped,
    stderr: CapturedPipe,
}

impl CappedRun {
    /// Waits at most 1 s after Git exits for the rest of its stderr.
    pub(crate) fn stderr(self) -> String {
        text(&self.stderr.after_exit()).trim_end().to_owned()
    }
}

pub(crate) fn run_capped(
    path: &Path,
    args: &[&str],
    cap: usize,
    deadline: Deadline,
) -> Result<CappedRun, RepositoryError> {
    let ran = execute(command(path, args), deadline, None, Some(cap), None)?;
    Ok(CappedRun {
        code: ran.status.code(),
        stdout: ran.stdout,
        stderr: ran.stderr,
    })
}

pub(crate) fn read_capped(
    path: &Path,
    args: &[&str],
    cap: usize,
    deadline: Deadline,
) -> Result<Capped, RepositoryError> {
    let run = run_capped(path, args, cap, deadline)?;
    if run.code != Some(0) {
        return Err(read_failed());
    }
    Ok(run.stdout)
}

/// What `read` makes of Git's output as it arrives, and whether Git succeeded.
/// Git stops when `read` returns before the end.
pub(crate) fn run_objects_reading<T: Send + 'static>(
    path: &Path,
    args: &[&str],
    deadline: Deadline,
    read: impl FnOnce(&mut ChildStdout) -> io::Result<T> + Send + 'static,
) -> Result<(T, bool), RepositoryError> {
    let ran = execute_reading(objects_command(path, args), deadline, None, None, read)?;
    Ok((ran.stdout, ran.status.success()))
}

pub(crate) fn text(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).into_owned()
}

pub(crate) fn line(bytes: &[u8]) -> String {
    text(bytes.strip_suffix(b"\n").unwrap_or(bytes))
}

/// Quotes a path the way Git's diff headers do with `core.quotePath=false`.
pub(crate) fn quoted(prefix: &str, path: &str) -> String {
    let special = |c: char| c < ' ' || c == '"' || c == '\\' || c == '\x7f';
    if !path.contains(special) {
        return format!("{prefix}{path}");
    }
    let mut quoted = format!("\"{prefix}");
    for c in path.chars() {
        match c {
            '\x07' => quoted.push_str("\\a"),
            '\x08' => quoted.push_str("\\b"),
            '\t' => quoted.push_str("\\t"),
            '\n' => quoted.push_str("\\n"),
            '\x0b' => quoted.push_str("\\v"),
            '\x0c' => quoted.push_str("\\f"),
            '\r' => quoted.push_str("\\r"),
            '"' => quoted.push_str("\\\""),
            '\\' => quoted.push_str("\\\\"),
            c if special(c) => quoted.push_str(&format!("\\{:03o}", c as u32)),
            c => quoted.push(c),
        }
    }
    quoted.push('"');
    quoted
}

pub(crate) fn malformed() -> RepositoryError {
    RepositoryError::new(
        ErrorKind::GitFailed,
        "Git returned an unreadable record. Check the repository and your Git version.",
    )
}

const STDERR_CAP: usize = 64 * 1024;
const POLL: Duration = Duration::from_millis(10);
const FIRST_EXIT_POLL: Duration = Duration::from_micros(50);
const LAST_EXIT_POLL: Duration = Duration::from_millis(1);
const INHERITED_STDERR_WAIT: Duration = Duration::from_secs(1);

/// A process that Git starts, such as a hook, can keep a pipe open after
/// Git exits.
struct CapturedPipe(mpsc::Receiver<Vec<u8>>);

impl CapturedPipe {
    fn drain<R: Read + Send + 'static>(pipe: Option<R>) -> Self {
        let (sender, receiver) = mpsc::channel();
        if let Some(mut pipe) = pipe {
            thread::spawn(move || {
                let _ = sender.send(marked_tail(&mut pipe, STDERR_CAP));
            });
        }
        Self(receiver)
    }

    fn after_exit(self) -> Vec<u8> {
        self.0
            .recv_timeout(INHERITED_STDERR_WAIT)
            .unwrap_or_else(|_| "…".as_bytes().to_vec())
    }
}

fn marked_tail(pipe: &mut impl Read, cap: usize) -> Vec<u8> {
    let mut kept = Vec::new();
    let mut chunk = [0; 8192];
    let mut cut = false;
    loop {
        match pipe.read(&mut chunk) {
            Ok(0) => break,
            Ok(read) => kept.extend_from_slice(&chunk[..read]),
            Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
            Err(_) => {
                cut = true;
                break;
            }
        }
        if kept.len() > 2 * cap {
            kept.drain(..kept.len() - cap);
            cut = true;
        }
    }
    if kept.len() > cap {
        kept.drain(..kept.len() - cap);
        cut = true;
    }
    if !cut {
        return kept;
    }
    let start = kept
        .iter()
        .position(|byte| byte & 0xC0 != 0x80)
        .unwrap_or(kept.len());
    ["…".as_bytes(), &kept[start..]].concat()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn kept(printed: &str, cap: usize) -> String {
        String::from_utf8(marked_tail(&mut printed.as_bytes(), cap)).unwrap()
    }

    #[test]
    fn a_cut_output_keeps_its_last_bytes_and_marks_the_cut() {
        assert_eq!(kept("short\n", 9), "short\n");
        assert_eq!(kept("drop\nkept\nend\n", 9), "…kept\nend\n");
        assert_eq!(kept("aaaaaaaaaabbbb\n", 5), "…bbbb\n");
        assert_eq!(kept("aaaaabbbbb", 5), "…bbbbb");
    }

    #[cfg(unix)]
    #[test]
    fn a_successful_command_that_refuses_its_input_is_not_reported_as_successful() {
        let mut command = Command::new("sh");
        command.args(["-c", "exec 0<&-; exit 0"]);
        let result = execute(
            command,
            Deadline::of(LocalRead::Snapshot),
            Some(vec![b'x'; 1024 * 1024]),
            None,
            None,
        );
        assert!(matches!(result, Err(error) if error.kind == ErrorKind::GitFailed));
    }
}
