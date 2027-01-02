use crate::{
    AddRemote, AddRemoteReport, Advance, Applied, Blame, BranchMerged, BranchTip, CloneUrl,
    CommitDetail, CommitsFetch, Comparison, ConflictFile, ConflictSummary, Coordinator, EntryId,
    Expect, FastForwardReport, FetchMode, FilePatch, FileRevision, GitHubRepository, Head,
    HistoryMatches, LineStats, MergeAction, MergeReport, MergeReview, MergeSelection, MergeState,
    NewRepository, NewWorktree, Oid, Operation, OperationProbe, PatchContext, PublishChoice,
    PublishOptions, PullCheckout, PullHead, PullKey, PushAvailability, PushIntent, PushReport,
    RangeFiles, RangePatch, RebaseOf, RebaseReview, ReplayOf, ReplayReview, RepositoryError,
    RepositoryOverview, RepositoryRefs, RepositorySnapshot, Side, SinceReview, UndoHistory,
    WantedCommits, WholeFileConflict, WorktreePatch, WorktreeReview, WorktreeSource,
    WorktreeStatus,
    directories::{DirectoryListing, expand_home, home_dir, list_directories},
    file_history::blame_within,
    git::LocalRead,
    range::{range_files_within, range_patch_within, range_patches_within, since_review_within},
    repository::{
        commit_detail_within, file_patch_within, line_stats_within, refs_within,
        search_history_within,
    },
    status::worktree_patch_within,
    write::merged_within,
};
use serde::{Deserialize, Serialize};

#[derive(Debug, Deserialize)]
#[serde(tag = "op", rename_all = "camelCase", deny_unknown_fields)]
pub enum Request {
    MergeReview {
        path: String,
        selection: MergeSelection,
    },
    MergeState {
        path: String,
    },
    OperationProbe {
        path: String,
    },
    Merge {
        path: String,
        action: MergeAction,
    },
    ReplayReview {
        path: String,
        of: ReplayOf,
    },
    ReplayAbort {
        path: String,
        of: ReplayOf,
        head: Head,
    },
    RebaseReview {
        path: String,
        reference: String,
    },
    RebaseAbort {
        path: String,
        of: RebaseOf,
        head: Head,
    },
    Snapshot {
        path: String,
        /// How many of the newest commits to load.
        history: usize,
    },
    /// Answers once the commit-graph write that opening `path` started ends.
    WaitForCommitGraph {
        /// A snapshot's `root`.
        path: String,
    },
    SearchHistory {
        path: String,
        query: String,
    },
    Refs {
        path: String,
    },
    CommitDetail {
        path: String,
        comparison: Comparison,
    },
    LineStats {
        path: String,
        oids: Vec<String>,
    },
    FilePatch {
        path: String,
        comparison: Comparison,
        file: String,
        /// The file's path at the base, which is `file` unless it was renamed.
        /// With it the file reads as `RangePatches` reads it.
        #[serde(default)]
        from: Option<String>,
        #[serde(default)]
        context: PatchContext,
    },
    RangeFiles {
        path: String,
        base: Oid,
        head: Oid,
    },
    #[serde(rename_all = "camelCase")]
    RangePatches {
        path: String,
        merge_base: Oid,
        head: Oid,
    },
    SinceReview {
        path: String,
        base: Oid,
        reviewed: Oid,
        head: Oid,
    },
    FileHistory {
        path: String,
        oid: String,
        file: String,
        /// A unique ID, for CancelFileHistory.
        read: String,
    },
    CancelFileHistory {
        read: String,
    },
    Blame {
        path: String,
        oid: String,
        file: String,
    },
    Overview {
        path: String,
        mode: FetchMode,
    },
    FetchCommits {
        path: String,
        github: GitHubRepository,
        oids: WantedCommits,
    },
    PublishOptions {
        path: String,
    },
    AddRemote {
        path: String,
        remote: AddRemote,
    },
    PreparePublish {
        path: String,
        choice: PublishChoice,
    },
    PreparePush {
        path: String,
    },
    Push {
        path: String,
        intent: PushIntent,
    },
    FastForward {
        path: String,
        advances: Vec<Advance>,
    },
    WorktreeStatus {
        path: String,
    },
    ConflictFile {
        path: String,
        file: String,
    },
    ConflictSummary {
        path: String,
    },
    WholeFileConflict {
        path: String,
        file: String,
    },
    WorktreePatch {
        path: String,
        file: String,
        side: Side,
        #[serde(default)]
        context: PatchContext,
    },
    Write {
        path: String,
        operation: Operation,
        expect: Expect,
    },
    Undo {
        path: String,
        id: EntryId,
    },
    Redo {
        path: String,
        id: EntryId,
    },
    UndoHistory {
        path: String,
    },
    BranchMerged {
        path: String,
        branch: BranchTip,
    },
    ListDirectories {
        path: String,
    },
    /// The home folder that `~` names in a typed path.
    Home,
    CreateRepository {
        path: String,
    },
    CloneRepository {
        url: CloneUrl,
        path: String,
    },
    CancelClone {
        path: String,
    },
    WorktreeReview {
        path: String,
        source: WorktreeSource,
    },
    CreateWorktree {
        path: String,
        source: WorktreeSource,
        /// As typed. `~` expands as for CreateRepository.
        folder: String,
    },
    RemoveWorktree {
        path: String,
        /// A root from `snapshot.worktrees`.
        worktree: String,
    },
    PullCheckout {
        path: String,
        pull: PullKey,
        head: PullHead,
    },
    TryPullRequest {
        path: String,
        pull: PullKey,
        head: PullHead,
        /// As typed. `~` expands as for CreateRepository.
        folder: String,
    },
    UpdatePullRequest {
        path: String,
        pull: PullKey,
        head: PullHead,
        /// The tip of `pr/<number>` the user saw.
        seen: Oid,
        replace: bool,
    },
    RemovePullRequest {
        path: String,
        pull: PullKey,
        head: PullHead,
        seen: Oid,
    },
}

#[derive(Debug, Serialize)]
#[serde(tag = "op", content = "data", rename_all = "camelCase")]
pub enum Response {
    MergeReview(MergeReview),
    MergeState(MergeState),
    OperationProbe(OperationProbe),
    Merge(MergeReport),
    ReplayReview(ReplayReview),
    ReplayAbort(MergeState),
    RebaseReview(RebaseReview),
    RebaseAbort(MergeState),
    Snapshot(RepositorySnapshot),
    WaitForCommitGraph,
    SearchHistory(HistoryMatches),
    Refs(RepositoryRefs),
    CommitDetail(CommitDetail),
    LineStats(Vec<LineStats>),
    FilePatch(FilePatch),
    RangeFiles(RangeFiles),
    RangePatches(Vec<RangePatch>),
    SinceReview(SinceReview),
    FileHistory(Vec<FileRevision>),
    CancelFileHistory,
    Blame(Blame),
    Overview(RepositoryOverview),
    FetchCommits(CommitsFetch),
    PublishOptions(PublishOptions),
    AddRemote(AddRemoteReport),
    PreparePublish(PushAvailability),
    PreparePush(PushAvailability),
    Push(PushReport),
    FastForward(FastForwardReport),
    WorktreeStatus(WorktreeStatus),
    WorktreePatch(WorktreePatch),
    ConflictFile(ConflictFile),
    ConflictSummary(Vec<ConflictSummary>),
    WholeFileConflict(Option<WholeFileConflict>),
    Write(Applied),
    Undo(Applied),
    Redo(Applied),
    UndoHistory(UndoHistory),
    BranchMerged(BranchMerged),
    ListDirectories(DirectoryListing),
    Home(Option<String>),
    CreateRepository(NewRepository),
    CloneRepository(NewRepository),
    CancelClone,
    WorktreeReview(WorktreeReview),
    CreateWorktree(NewWorktree),
    RemoveWorktree,
    PullCheckout(PullCheckout),
    TryPullRequest(PullCheckout),
    UpdatePullRequest(PullCheckout),
    RemovePullRequest(PullCheckout),
}

pub fn run(coordinator: &Coordinator, request: Request) -> Result<Response, RepositoryError> {
    let deadline = |read| coordinator.deadline(read);
    let typed = |path: &str| expand_home(path, home_dir().as_deref());
    Ok(match request {
        Request::MergeReview { path, selection } => {
            Response::MergeReview(coordinator.review_merge(&path, &selection)?)
        }
        Request::MergeState { path } => Response::MergeState(coordinator.merge_state(&path)?),
        Request::OperationProbe { path } => Response::OperationProbe(
            crate::write::operation_within(&path, deadline(LocalRead::OperationProbe))?,
        ),
        Request::Merge { path, action } => Response::Merge(coordinator.merge(&path, &action)?),
        Request::ReplayReview { path, of } => {
            Response::ReplayReview(coordinator.review_replay(&path, &of)?)
        }
        Request::ReplayAbort { path, of, head } => {
            Response::ReplayAbort(coordinator.abort_replay(&path, &of, &head)?)
        }
        Request::RebaseReview { path, reference } => {
            Response::RebaseReview(coordinator.review_rebase(&path, &reference)?)
        }
        Request::RebaseAbort { path, of, head } => {
            Response::RebaseAbort(coordinator.abort_rebase(&path, &of, &head)?)
        }
        Request::Snapshot { path, history } => {
            Response::Snapshot(coordinator.snapshot(&path, history)?)
        }
        Request::WaitForCommitGraph { path } => {
            coordinator.wait_for_commit_graph(&path);
            Response::WaitForCommitGraph
        }
        Request::SearchHistory { path, query } => Response::SearchHistory(search_history_within(
            &path,
            &query,
            deadline(LocalRead::HistorySearch),
        )?),
        Request::Refs { path } => Response::Refs(refs_within(&path, deadline(LocalRead::Refs))?),
        Request::CommitDetail { path, comparison } => Response::CommitDetail(commit_detail_within(
            &path,
            &comparison,
            deadline(LocalRead::CommitDetail),
        )?),
        Request::LineStats { path, oids } => Response::LineStats(line_stats_within(
            &path,
            &oids,
            deadline(LocalRead::LineStats),
        )?),
        Request::FilePatch {
            path,
            comparison,
            file,
            from,
            context,
        } => Response::FilePatch(match from {
            Some(from) => range_patch_within(
                &path,
                &comparison,
                &from,
                &file,
                context,
                deadline(LocalRead::RangePatch),
            )?,
            None => file_patch_within(
                &path,
                &comparison,
                &file,
                context,
                deadline(LocalRead::FilePatch),
            )?,
        }),
        Request::RangeFiles { path, base, head } => Response::RangeFiles(range_files_within(
            &path,
            &base,
            &head,
            deadline(LocalRead::RangeFiles),
        )?),
        Request::RangePatches {
            path,
            merge_base,
            head,
        } => Response::RangePatches(range_patches_within(
            &path,
            &merge_base,
            &head,
            deadline(LocalRead::RangePatches),
        )?),
        Request::SinceReview {
            path,
            base,
            reviewed,
            head,
        } => Response::SinceReview(since_review_within(
            &path,
            &base,
            &reviewed,
            &head,
            deadline(LocalRead::SinceReview),
        )?),
        Request::FileHistory {
            path,
            oid,
            file,
            read,
        } => Response::FileHistory(coordinator.file_history(&path, &oid, &file, &read)?),
        Request::CancelFileHistory { read } => {
            coordinator.cancel_file_history(&read);
            Response::CancelFileHistory
        }
        Request::Blame { path, oid, file } => Response::Blame(blame_within(
            &path,
            &oid,
            &file,
            deadline(LocalRead::Blame),
        )?),
        Request::Overview { path, mode } => Response::Overview(coordinator.overview(&path, mode)?),
        Request::FetchCommits { path, github, oids } => {
            Response::FetchCommits(coordinator.fetch_commits(&path, &github, &oids)?)
        }
        Request::PublishOptions { path } => {
            Response::PublishOptions(coordinator.publish_options(&path)?)
        }
        Request::AddRemote { path, remote } => {
            Response::AddRemote(coordinator.add_remote(&path, &remote)?)
        }
        Request::PreparePublish { path, choice } => {
            Response::PreparePublish(coordinator.prepare_publish(&path, &choice)?)
        }
        Request::PreparePush { path } => Response::PreparePush(coordinator.prepare_push(&path)?),
        Request::Push { path, intent } => Response::Push(coordinator.push(&path, &intent)?),
        Request::FastForward { path, advances } => {
            Response::FastForward(coordinator.fast_forward(&path, &advances)?)
        }
        Request::WorktreeStatus { path } => {
            Response::WorktreeStatus(coordinator.worktree_status(&path)?)
        }
        Request::ConflictFile { path, file } => Response::ConflictFile(
            crate::write::conflict_file_within(&path, &file, deadline(LocalRead::ConflictFile))?,
        ),
        Request::ConflictSummary { path } => Response::ConflictSummary(
            crate::write::conflict_summary_within(&path, deadline(LocalRead::ConflictSummary))?,
        ),
        Request::WholeFileConflict { path, file } => Response::WholeFileConflict(
            crate::write::whole_file_within(&path, &file, deadline(LocalRead::ConflictFile))?,
        ),
        Request::WorktreePatch {
            path,
            file,
            side,
            context,
        } => Response::WorktreePatch(worktree_patch_within(
            &path,
            &file,
            side,
            context,
            deadline(LocalRead::WorktreePatch),
        )?),
        Request::Write {
            path,
            operation,
            expect,
        } => Response::Write(coordinator.write(&path, &operation, &expect)?),
        Request::Undo { path, id } => Response::Undo(coordinator.undo(&path, id)?),
        Request::Redo { path, id } => Response::Redo(coordinator.redo(&path, id)?),
        Request::UndoHistory { path } => Response::UndoHistory(coordinator.undo_history(&path)?),
        Request::BranchMerged { path, branch } => Response::BranchMerged(merged_within(
            &path,
            &branch,
            deadline(LocalRead::BranchMerged),
        )?),
        Request::ListDirectories { path } => {
            Response::ListDirectories(list_directories(&path, home_dir().as_deref())?)
        }
        Request::Home => Response::Home(home_dir().map(|home| home.to_string_lossy().into_owned())),
        Request::CreateRepository { path } => {
            Response::CreateRepository(coordinator.create_repository(&typed(&path)?)?)
        }
        Request::CloneRepository { url, path } => {
            Response::CloneRepository(coordinator.clone_repository(&url.0, &typed(&path)?)?)
        }
        Request::CancelClone { path } => {
            coordinator.cancel_clone(&typed(&path)?);
            Response::CancelClone
        }
        Request::WorktreeReview { path, source } => {
            Response::WorktreeReview(coordinator.review_worktree(&path, &source)?)
        }
        Request::CreateWorktree {
            path,
            source,
            folder,
        } => Response::CreateWorktree(coordinator.create_worktree(
            &path,
            &source,
            &typed(&folder)?,
        )?),
        Request::RemoveWorktree { path, worktree } => {
            coordinator.remove_worktree(&path, &worktree)?;
            Response::RemoveWorktree
        }
        Request::PullCheckout { path, pull, head } => {
            Response::PullCheckout(coordinator.pull_request_checkout(&path, &pull, &head)?)
        }
        Request::TryPullRequest {
            path,
            pull,
            head,
            folder,
        } => Response::TryPullRequest(coordinator.try_pull_request(
            &path,
            &pull,
            &head,
            &typed(&folder)?,
        )?),
        Request::UpdatePullRequest {
            path,
            pull,
            head,
            seen,
            replace,
        } => Response::UpdatePullRequest(
            coordinator.update_pull_request(&path, &pull, &head, &seen, replace)?,
        ),
        Request::RemovePullRequest {
            path,
            pull,
            head,
            seen,
        } => Response::RemovePullRequest(
            coordinator.remove_pull_request(&path, &pull, &head, &seen)?,
        ),
    })
}
