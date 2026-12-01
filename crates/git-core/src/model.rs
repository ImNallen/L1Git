use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(tag = "kind", rename_all = "camelCase", deny_unknown_fields)]
pub enum Head {
    Attached { reference: String, oid: String },
    Unborn { reference: String },
    Detached { oid: String },
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum Branch {
    Local {
        reference: String,
        name: String,
        oid: String,
        upstream: Option<String>,
    },
    Remote {
        reference: String,
        name: String,
        oid: String,
        remote: String,
    },
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct Tag {
    pub reference: String,
    pub name: String,
    /// The commit the tag points at, through any annotated tag objects.
    pub oid: String,
    /// What the ref holds: the commit for a lightweight tag, or the tag
    /// object for an annotated one.
    pub object: String,
    /// Whether `object` is a tag object made under this tag's name. A
    /// lightweight tag can hold another tag's object, as `git tag latest
    /// v1.0` makes.
    pub annotated: bool,
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct Stash {
    /// The reflog selector, such as `stash@{0}`.
    pub name: String,
    pub oid: String,
    pub message: String,
    pub timestamp: i64,
}

/// A submodule and the commit the superproject's index records for it.
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct Submodule {
    pub path: String,
    pub oid: String,
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct Worktree {
    pub root: String,
    pub name: String,
    pub head: Head,
    /// This worktree is the snapshot's root.
    pub current: bool,
    /// The repository's main worktree, which Git never removes.
    pub main: bool,
}

/// A repository by its place on a forge: `host` is the lowercase hostname,
/// without a port, and `owner/repo` its path there. Which hosts are GitHub is
/// the webview's to say.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GitHubRepository {
    pub host: String,
    pub owner: String,
    pub repo: String,
}

impl GitHubRepository {
    /// GitHub ignores the case of every name.
    pub(crate) fn is(&self, other: &Self) -> bool {
        self.host.eq_ignore_ascii_case(&other.host)
            && self.owner.eq_ignore_ascii_case(&other.owner)
            && self.repo.eq_ignore_ascii_case(&other.repo)
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct Remote {
    pub name: String,
    pub url: String,
    pub github: Option<GitHubRepository>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Commit {
    pub oid: String,
    pub parents: Vec<String>,
    pub subject: String,
    pub author: String,
    pub email: String,
    pub timestamp: i64,
}

/// `commit` carries the combined changes of the branch that ends at `tip`.
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct Squash {
    pub tip: String,
    pub commit: String,
}

/// The refs of a repository without its history, for sidebar rows.
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct RepositoryRefs {
    pub root: String,
    pub name: String,
    pub head: Head,
    pub branches: Vec<Branch>,
    /// Tags that point at commits, sorted by ref name.
    pub tags: Vec<Tag>,
    /// Newest first. The history never includes them.
    pub stashes: Vec<Stash>,
    pub submodules: Vec<Submodule>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RepositorySnapshot {
    pub root: String,
    pub name: String,
    pub head: Head,
    pub branches: Vec<Branch>,
    pub tags: Vec<Tag>,
    pub stashes: Vec<Stash>,
    pub submodules: Vec<Submodule>,
    /// Every worktree of the repository except bare and prunable entries.
    pub worktrees: Vec<Worktree>,
    pub remotes: Vec<Remote>,
    pub commits: Vec<Commit>,
    pub squashes: Vec<Squash>,
    /// More commits exist beyond the loaded ones.
    pub history_truncated: bool,
}

/// A commit that matches a history search.
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct HistoryMatch {
    pub oid: Oid,
    /// Where the commit sits in `RepositorySnapshot::commits` once enough
    /// history is loaded.
    pub position: usize,
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct HistoryMatches {
    /// In history order, at most `HISTORY_MATCH_LIMIT`.
    pub matches: Vec<HistoryMatch>,
    /// More commits match than `matches` holds.
    pub more: bool,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
pub enum ChangeStatus {
    #[serde(rename = "A")]
    Added,
    #[serde(rename = "D")]
    Deleted,
    #[serde(rename = "M")]
    Modified,
    #[serde(rename = "T")]
    TypeChanged,
}

#[derive(Debug, Clone, Serialize)]
pub struct ChangedFile {
    pub path: String,
    pub status: ChangeStatus,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Comparison {
    pub base: Base,
    pub target: Target,
}

impl Comparison {
    pub fn commit(oid: impl Into<String>) -> Self {
        Self {
            base: Base::FirstParent {},
            target: Target::Commit { oid: oid.into() },
        }
    }

    pub fn between(base: impl Into<String>, target: impl Into<String>) -> Self {
        Self {
            base: Base::Commit { oid: base.into() },
            target: Target::Commit { oid: target.into() },
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(tag = "kind", rename_all = "camelCase", deny_unknown_fields)]
pub enum Base {
    FirstParent {},
    Commit { oid: String },
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(tag = "kind", rename_all = "camelCase", deny_unknown_fields)]
pub enum Target {
    Commit { oid: String },
    Worktree { root: String },
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CommitDetail {
    pub base: BaseDetail,
    pub target: TargetDetail,
    pub files: Vec<ChangedFile>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum BaseDetail {
    EmptyTree,
    FirstParent,
    Commit { commit: Commit },
}

#[derive(Debug, Clone, Serialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum TargetDetail {
    Commit { commit: Commit, message: String },
    Worktree { root: String, head: Head },
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum FilePatch {
    Text { patch: String, lossy: bool },
    Binary,
    TooLarge { bytes: u64 },
}

/// A commit in a file's history, with the file's path in that commit.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FileRevision {
    pub commit: Commit,
    pub path: String,
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum Blame {
    Text {
        contents: String,
        lossy: bool,
        ranges: Vec<BlameRange>,
    },
    Binary,
    TooLarge {
        bytes: u64,
    },
}

/// `lines` lines from line `start`, counted from 1, last changed by `oid`.
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct BlameRange {
    pub oid: String,
    pub start: u32,
    pub lines: u32,
    pub author: String,
    pub email: String,
    pub timestamp: i64,
    pub summary: String,
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct LineStats {
    pub oid: String,
    pub added: u64,
    pub deleted: u64,
}

/// The uncommitted changes of one worktree, in the order Git lists them:
/// changed paths, then unmerged paths, then untracked paths, each by path.
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct WorktreeStatus {
    pub root: String,
    pub head: Head,
    pub entries: Vec<StatusEntry>,
    pub staged_stamp: StagedStamp,
}

/// A SHA-1 of the staged fields of a status read, so a commit can refuse
/// when the staged files differ from the ones the user saw.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct StagedStamp(String);

impl StagedStamp {
    pub(crate) fn of(digest: &sha1_smol::Sha1) -> Self {
        Self(digest.digest().to_string())
    }
}

impl TryFrom<String> for StagedStamp {
    type Error = RepositoryError;
    fn try_from(value: String) -> Result<Self, Self::Error> {
        if value.len() == 40 && lower_hex(&value) {
            Ok(Self(value))
        } else {
            Err(RepositoryError::stale(
                StaleReason::PathChanged,
                "Use the stagedStamp that worktreeStatus returned.",
            ))
        }
    }
}

impl From<StagedStamp> for String {
    fn from(value: StagedStamp) -> Self {
        value.0
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(tag = "kind", rename_all = "camelCase", deny_unknown_fields)]
pub enum StatusEntry {
    Ordinary {
        path: String,
        #[serde(deserialize_with = "Option::deserialize")]
        submodule: Option<SubmoduleState>,
        sides: Sides,
        /// `None` when the index deletes the path or holds it with
        /// `git add -N`, which Git reports as zeros.
        #[serde(deserialize_with = "Option::deserialize")]
        index: Option<IndexObject>,
    },
    Renamed {
        path: String,
        original: String,
        how: Moved,
        #[serde(deserialize_with = "Option::deserialize")]
        submodule: Option<SubmoduleState>,
        side: MoveSide,
    },
    Unmerged {
        path: String,
        conflict: Conflict,
        #[serde(deserialize_with = "Option::deserialize")]
        submodule: Option<SubmoduleState>,
        stages: Stages,
    },
    Untracked {
        path: String,
    },
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(tag = "kind", rename_all = "camelCase", deny_unknown_fields)]
pub enum Sides {
    Staged {
        staged: ChangeStatus,
    },
    Unstaged {
        unstaged: ChangeStatus,
    },
    Both {
        staged: ChangeStatus,
        unstaged: ChangeStatus,
    },
}

/// A move between the index and the working tree comes from a path added with
/// `git add -N`, and its index side never carries a separate change.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(tag = "kind", rename_all = "camelCase", deny_unknown_fields)]
pub enum MoveSide {
    /// `index` is the entry of `path`. A rename's original has none. A copy's
    /// original keeps its own, which this record does not carry.
    Staged {
        #[serde(deserialize_with = "Option::deserialize")]
        unstaged: Option<ChangeStatus>,
        index: IndexObject,
    },
    /// `path` is held with `git add -N`, and `original` is the entry of the
    /// original path.
    Unstaged { original: IndexObject },
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum Moved {
    Renamed,
    Copied,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SubmoduleState {
    pub commit_changed: bool,
    pub modified: bool,
    pub untracked: bool,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Hash)]
pub enum Mode {
    #[serde(rename = "100644")]
    File,
    #[serde(rename = "100755")]
    Executable,
    #[serde(rename = "120000")]
    Symlink,
    #[serde(rename = "160000")]
    Submodule,
}

impl Mode {
    pub(crate) fn parse(octal: &[u8]) -> Option<Self> {
        [Self::File, Self::Executable, Self::Symlink, Self::Submodule]
            .into_iter()
            .find(|mode| mode.octal().as_bytes() == octal)
    }

    pub(crate) const fn octal(self) -> &'static str {
        match self {
            Self::File => "100644",
            Self::Executable => "100755",
            Self::Symlink => "120000",
            Self::Submodule => "160000",
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, Hash)]
#[serde(deny_unknown_fields)]
pub struct IndexObject {
    pub mode: Mode,
    pub oid: Oid,
}

/// Stages 1 to 3 of an unmerged path. A side that deleted the path has none.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Stages {
    #[serde(deserialize_with = "Option::deserialize")]
    pub base: Option<IndexObject>,
    #[serde(deserialize_with = "Option::deserialize")]
    pub ours: Option<IndexObject>,
    #[serde(deserialize_with = "Option::deserialize")]
    pub theirs: Option<IndexObject>,
}

pub const CONFLICT_TEXT_LIMIT: usize = 256 * 1024;

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum ConflictFile {
    Editable {
        snapshot: Box<ConflictSnapshot>,
    },
    External {
        root: String,
        path: String,
        reason: ConflictUnsupported,
    },
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ConflictSnapshot {
    pub root: String,
    pub path: String,
    pub head: Head,
    pub entry: StatusEntry,
    pub version: ConflictVersion,
    pub base: String,
    pub current: String,
    pub incoming: String,
    pub working: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(try_from = "String", into = "String")]
pub struct ConflictVersion(String);

impl TryFrom<String> for ConflictVersion {
    type Error = &'static str;
    fn try_from(value: String) -> Result<Self, Self::Error> {
        if value.len() == 40 && lower_hex(&value) {
            Ok(Self(value))
        } else {
            Err("Use the conflict version that L1 Git read.")
        }
    }
}
impl From<ConflictVersion> for String {
    fn from(value: ConflictVersion) -> Self {
        value.0
    }
}

#[derive(Debug, Clone, Copy, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum ConflictUnsupported {
    Structural,
    Binary,
    Encoding,
    TooLarge,
    SpecialFile,
    Attributes,
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum ConflictSummary {
    /// `conflictFile` reads this path as editable. `conflicts` counts the
    /// conflict regions whose markers are still in the working file.
    Text { path: String, conflicts: u32 },
    /// No lines to merge, so one side is kept whole. A side that is `None` has
    /// no file, and keeping it deletes the path. `version` is what
    /// `resolveWhole` expects, and it covers the file on disk.
    WholeFile {
        path: String,
        version: ConflictVersion,
        shape: WholeFileShape,
        current: Option<ConflictSide>,
        incoming: Option<ConflictSide>,
        disk: WholeFileDisk,
    },
    External {
        path: String,
        reason: ConflictUnsupported,
    },
}

#[derive(Debug, Clone, Copy, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum WholeFileShape {
    DeletedByThem,
    DeletedByUs,
    AddedByUs,
    AddedByThem,
    Binary,
    Symlink,
}

/// The file on disk against the two sides, compared as Git would stage it:
/// the blob it hashes to and its mode, or a link's target. A side that is
/// `None` matches when the path is absent. When both sides match, this is
/// `MatchesCurrent`.
#[derive(Debug, Clone, Copy, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum WholeFileDisk {
    MatchesCurrent,
    MatchesIncoming,
    /// Absent, while both sides have a file.
    Missing,
    /// Present, and neither side's content.
    Edited,
    /// Too large to hash within the cap, with no cheap proof of a difference.
    Unknown,
}

/// One side's blob. `size` is the blob's, before line-ending conversion.
#[derive(Debug, Clone, Copy, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ConflictSide {
    pub mode: Mode,
    pub size: u64,
}

/// `head` is what `resolveWhole` expects, with `version`.
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct WholeFileConflict {
    pub head: Head,
    pub version: ConflictVersion,
    pub shape: WholeFileShape,
    /// The common ancestor's text, or `None` when it has no file or no text.
    pub base: Option<String>,
    pub current: Option<WholeFileSide>,
    pub incoming: Option<WholeFileSide>,
    pub disk: WholeFileDisk,
}

/// `text` is the blob as UTF-8 without NUL bytes, at most
/// `CONFLICT_TEXT_LIMIT` bytes, or a link's target. Otherwise it is `None`.
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct WholeFileSide {
    pub mode: Mode,
    pub size: u64,
    pub text: Option<String>,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum ConflictKeep {
    Current,
    Incoming,
}

/// `Staged` compares HEAD, or the empty tree before the first commit, with the
/// index. `Unstaged` compares the index with the working tree.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum Side {
    Staged,
    Unstaged,
}

/// `Hunks` keeps three lines around each change. `Whole` keeps every line, so
/// its one hunk holds both sides of the file.
#[derive(Debug, Clone, Copy, Default, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum PatchContext {
    #[default]
    Hunks,
    Whole,
}

impl PatchContext {
    /// `--unified` implies `--patch`, so this is the whole patch format.
    pub(crate) const fn patch_format(self) -> &'static str {
        match self {
            Self::Hunks => "--unified=3",
            Self::Whole => "--unified=2147483647",
        }
    }
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum WorktreePatch {
    Diff {
        diff: FilePatch,
    },
    Submodule {
        submodule: SubmoduleState,
    },
    /// `diff` compares the working-tree file, conflict markers included, with
    /// HEAD. It is absent for a submodule and when that file is gone or matches
    /// HEAD.
    Conflicted {
        conflict: Conflict,
        diff: Option<FilePatch>,
    },
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum Conflict {
    BothDeleted,
    AddedByUs,
    DeletedByThem,
    AddedByThem,
    DeletedByUs,
    BothAdded,
    BothModified,
}

/// A full 40- or 64-digit lowercase object id.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct Oid(String);

impl Oid {
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl TryFrom<String> for Oid {
    type Error = RepositoryError;
    fn try_from(value: String) -> Result<Self, Self::Error> {
        if matches!(value.len(), 40 | 64) && lower_hex(&value) {
            Ok(Self(value))
        } else {
            Err(RepositoryError::new(
                ErrorKind::InvalidOid,
                "Use a full commit ID.",
            ))
        }
    }
}

/// One or two commits to fetch. `git fetch` without any would fetch branches.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(try_from = "Vec<Oid>")]
pub struct WantedCommits(Vec<Oid>);

impl WantedCommits {
    pub(crate) fn oids(&self) -> &[Oid] {
        &self.0
    }
}

impl TryFrom<Vec<Oid>> for WantedCommits {
    type Error = RepositoryError;
    fn try_from(oids: Vec<Oid>) -> Result<Self, Self::Error> {
        if matches!(oids.len(), 1 | 2) {
            Ok(Self(oids))
        } else {
            Err(RepositoryError::new(
                ErrorKind::InvalidOid,
                "Fetch one or two commits at a time.",
            ))
        }
    }
}

fn lower_hex(value: &str) -> bool {
    value
        .bytes()
        .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
}

impl From<Oid> for String {
    fn from(value: Oid) -> Self {
        value.0
    }
}

/// A `refs/heads/*` name. Remote-tracking refs, tags, and `HEAD` cannot be
/// constructed.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct BranchRef(String);

impl BranchRef {
    pub fn as_str(&self) -> &str {
        &self.0
    }
    pub fn name(&self) -> &str {
        &self.0["refs/heads/".len()..]
    }
}

impl TryFrom<String> for BranchRef {
    type Error = RepositoryError;
    fn try_from(value: String) -> Result<Self, Self::Error> {
        if value
            .strip_prefix("refs/heads/")
            .is_some_and(valid_ref_name)
        {
            Ok(Self(value))
        } else {
            Err(RepositoryError::new(
                ErrorKind::InvalidRef,
                "L1 Git changes only local branches, under refs/heads/.",
            ))
        }
    }
}

/// A `refs/tags/*` name.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct TagRef(String);

impl TagRef {
    pub fn as_str(&self) -> &str {
        &self.0
    }
    pub fn name(&self) -> &str {
        &self.0["refs/tags/".len()..]
    }
}

impl TryFrom<String> for TagRef {
    type Error = RepositoryError;
    fn try_from(value: String) -> Result<Self, Self::Error> {
        if value.strip_prefix("refs/tags/").is_some_and(valid_ref_name) {
            Ok(Self(value))
        } else {
            Err(RepositoryError::new(
                ErrorKind::InvalidRef,
                "L1 Git changes only tags under refs/tags/ here.",
            ))
        }
    }
}

impl From<TagRef> for String {
    fn from(value: TagRef) -> Self {
        value.0
    }
}

/// The rules of `git check-ref-format` for the part of a ref after its
/// `refs/<kind>/` prefix.
fn valid_ref_name(name: &str) -> bool {
    !name.is_empty()
        && !name.ends_with('/')
        && !name.ends_with('.')
        && !name.contains("..")
        && !name.contains("@{")
        && name != "@"
        && name
            .split('/')
            .all(|part| !part.is_empty() && !part.starts_with('.') && !part.ends_with(".lock"))
        && name
            .chars()
            .all(|c| !c.is_control() && !" ~^:?*[\\".contains(c))
}

/// Whether a local branch's tip is in the history of HEAD and of the
/// branch's upstream.
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct BranchMerged {
    /// False when HEAD is unborn.
    pub head: bool,
    /// None when the branch has no upstream, or its upstream ref is gone.
    pub upstream: Option<UpstreamMerged>,
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct UpstreamMerged {
    pub reference: String,
    pub merged: bool,
}

/// A `refs/remotes/*` name, a remote-tracking branch a new branch can start
/// from.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct RemoteRef(String);

impl RemoteRef {
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl TryFrom<String> for RemoteRef {
    type Error = RepositoryError;
    fn try_from(value: String) -> Result<Self, Self::Error> {
        if value
            .strip_prefix("refs/remotes/")
            .is_some_and(|name| name.contains('/') && valid_ref_name(name))
        {
            Ok(Self(value))
        } else {
            Err(RepositoryError::new(
                ErrorKind::InvalidRef,
                "Start a branch from a remote-tracking branch under refs/remotes/.",
            ))
        }
    }
}

impl From<RemoteRef> for String {
    fn from(value: RemoteRef) -> Self {
        value.0
    }
}

impl From<BranchRef> for String {
    fn from(value: BranchRef) -> Self {
        value.0
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum FetchMode {
    /// Refs already on disk. Never contacts a remote.
    Local,
    /// Fetch every remote of the repository first, once per common dir.
    Remote,
    /// Fetch only the remote branch behind one branch. A fetch of every remote
    /// that finished after the request covers it.
    Branch(FetchBranch),
}

/// A branch with a counterpart on a remote: a local branch whose upstream is a
/// remote's branch, or a remote-tracking branch.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum FetchBranch {
    Local(BranchRef),
    Remote(RemoteRef),
}

/// One repository seen through one worktree root. Two worktrees of a repository
/// share `common_dir` and `branches` and differ in `root`.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RepositoryOverview {
    pub root: String,
    pub common_dir: String,
    pub name: String,
    /// Which of these is the repository its pull requests open in depends on
    /// the GitHubs the user signs in to, so the webview picks.
    pub remotes: Vec<Remote>,
    /// Every local branch, sorted by ref name.
    pub branches: Vec<BranchStatus>,
    /// Present only when this call fetched or joined a fetch.
    pub fetch: Option<FetchSummary>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct BranchStatus {
    pub reference: BranchRef,
    pub name: String,
    pub oid: Oid,
    pub role: BranchRole,
    pub checked_out_at: Option<String>,
    pub state: BranchState,
}

#[derive(Debug, Clone, Copy, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum BranchRole {
    /// The local branch tracking the remote HEAD, else `main` or `master`.
    Default,
    /// Another long-lived branch name, such as `develop` or `trunk`.
    Mainline,
    Other,
}

/// How a branch relates to its upstream. `Behind` has no `ahead` count because
/// zero commits ahead is what makes it a fast-forward.
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum BranchState {
    Untracked,
    Gone {
        upstream: String,
    },
    UpToDate {
        upstream: String,
    },
    Ahead {
        upstream: String,
        ahead: u32,
    },
    Diverged {
        upstream: String,
        ahead: u32,
        behind: u32,
    },
    Behind {
        upstream: String,
        target: Oid,
        behind: u32,
        /// `None` means L1 Git can fast-forward the branch now.
        blocker: Option<Blocker>,
    },
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum Blocker {
    /// Tracked files in the worktree have uncommitted changes.
    Dirty { worktree: String },
    /// The worktree has another branch checked out or an unfinished merge, rebase,
    /// am, cherry-pick, revert, or bisect.
    InUse { worktree: String },
    /// Git could not tell whether a worktree has the branch checked out.
    Unverified { message: String },
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct FetchSummary {
    /// Whether any local or remote-tracking branch moved.
    pub changed: bool,
    /// How many local or remote-tracking branches appeared, moved, or went away.
    pub moved: u32,
    /// This call waited for a fetch that finished after it started instead of
    /// fetching again.
    pub coalesced: bool,
    pub remotes: Vec<RemoteFetch>,
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct RemoteFetch {
    pub remote: String,
    pub outcome: FetchOutcome,
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum FetchOutcome {
    Fetched,
    /// `remote.<name>.skipFetchAll` or `remote.<name>.skipDefaultUpdate` is set.
    Skipped,
    Failed {
        failure: FetchFailure,
        /// Git's own words with credentials removed from URLs.
        message: String,
    },
}

#[derive(Debug, Clone, Copy, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum FetchFailure {
    Auth,
    Network,
    TimedOut,
    Busy,
    Other,
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum CommitsFetch {
    Done,
    /// No remote of this repository is the one on GitHub that the request names.
    NoRemote,
    Failed {
        failure: FetchFailure,
        /// Git's own words with credentials removed from URLs.
        message: String,
    },
}

/// Move `reference` from `from` to `to`, exactly the pair shown in a `Behind` row.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Advance {
    pub reference: BranchRef,
    pub from: Oid,
    pub to: Oid,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FastForwardReport {
    /// In request order.
    pub outcomes: Vec<AdvanceOutcome>,
    /// Read after the last move, before another fetch or move can start.
    pub overview: RepositoryOverview,
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum AdvanceOutcome {
    /// The branch is at `to`, including when it already was.
    Advanced {
        reference: BranchRef,
        from: Oid,
        to: Oid,
    },
    Skipped {
        reference: BranchRef,
        reason: SkipReason,
    },
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum SkipReason {
    /// The branch or its upstream no longer matches the request.
    Changed,
    NotBehind,
    Dirty {
        worktree: String,
    },
    InUse {
        worktree: String,
    },
    Failed {
        message: String,
    },
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum ErrorKind {
    MissingPath,
    NotRepository,
    BareRepository,
    GitMissing,
    GitFailed,
    InvalidRef,
    InvalidOid,
    UnchangedPath,
    UnsupportedPath,
    UnreadablePath,
    TimedOut,
    /// The repository no longer matches what the request says the user saw.
    StaleView {
        #[serde(flatten)]
        reason: StaleReason,
    },
    /// Another Git process holds a lock the write needs.
    LockHeld,
    /// A hook stopped the write.
    HookFailed {
        /// What Git and the hook printed, up to 64 KiB.
        output: String,
    },
    /// A merge, rebase, cherry-pick, revert, or am is unfinished, or a path
    /// is unmerged.
    Conflict,
    /// Git cannot tell who the author or committer is.
    MissingIdentity {
        /// Git's advice, which names the `git config` commands to run.
        output: String,
    },
    /// The commit landed, but another process moved HEAD or its branch at
    /// the same time, so it sits somewhere other than the user saw.
    Raced,
    /// The write landed and has an undo entry, but a hook that Git runs
    /// after it, such as `post-checkout`, failed.
    AfterHookFailed {
        /// What Git and the hook printed, up to 64 KiB.
        output: String,
    },
    /// A cherry-pick or revert did not commit, and Git's state now holds it, so
    /// `mergeState` reads `replay`.
    ReplayStopped {
        /// Empty for a plain conflict. Otherwise what Git or a hook printed, up to
        /// 64 KiB.
        output: String,
    },
    /// A rebase stopped on a step L1 Git can continue, so `mergeState` reads
    /// `rebase`.
    RebaseStopped {
        /// Empty for a plain conflict. Otherwise what Git or a hook printed, up to
        /// 64 KiB.
        output: String,
    },
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
#[serde(tag = "reason", rename_all = "camelCase")]
pub enum StaleReason {
    /// HEAD is not the commit the request or the undo entry names.
    HeadMoved,
    /// A path's index entries, its file, or the patch shown for it differ
    /// from the request or the undo entry.
    PathChanged,
    /// Git would also change `paths`, which the request does not name.
    PathNotChosen { paths: Vec<String> },
    /// The staged files differ from the `stagedStamp` a commit carries.
    StagedChanged,
    /// The entry is not the next one to undo or redo.
    HistoryChanged,
    /// A branch's tip, or the worktrees that have it checked out, differ from
    /// the request or the undo entry.
    BranchChanged,
    /// A tag no longer holds what the request or the undo entry names.
    TagChanged,
    /// The stash entry is no longer the one the request or the undo entry names.
    StashChanged,
}

#[derive(Debug, Clone, Serialize)]
pub struct RepositoryError {
    #[serde(flatten)]
    pub kind: ErrorKind,
    pub message: String,
}

impl RepositoryError {
    pub(crate) fn new(kind: ErrorKind, message: impl Into<String>) -> Self {
        Self {
            kind,
            message: message.into(),
        }
    }

    pub(crate) fn stale(reason: StaleReason, message: impl Into<String>) -> Self {
        Self::new(ErrorKind::StaleView { reason }, message)
    }
}

impl std::fmt::Display for RepositoryError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for RepositoryError {}
