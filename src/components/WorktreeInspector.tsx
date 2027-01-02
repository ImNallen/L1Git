import type { MergeState } from "../domain/merge";
import { mergeAllows } from "../domain/merge";
import { useDraftImpact } from "../draftProtection";
import {
  isDirty,
  markBlock,
  markReasons,
  resolutionKey,
  resolutionOf,
} from "../resolutionDrafts";
import {
  useCallback,
  useEffect,
  useEffectEvent,
  useRef,
  useState,
} from "react";
import {
  ArrowUpRight,
  ChevronDown,
  ChevronRight,
  FolderGit2,
  GitCommitHorizontal,
} from "lucide-react";
import type {
  RepositoryRoot,
  RepositorySnapshot,
  Worktree,
} from "../domain/repository";
import { headBranchName } from "../domain/refs";
import { clampMessage, listWrites, worktreeGroups } from "../domain/worktree";
import type {
  ListSide,
  WorktreeChanges,
  WorktreeGroup,
} from "../domain/worktree";
import type { Selection } from "../domain/selection";
import { discardablePaths } from "../domain/operations";
import type { FileWrite, Write } from "../domain/operations";
import {
  changedFileTreeInput,
  listsRow,
  rowsAfterThenBefore,
} from "../domain/changedFiles";
import type { Outcome } from "../useWrites";
import { ChangedFileTree } from "./ChangedFileTree";
import { CommitBox } from "./CommitBox";
import type { RowAction, RowLabel } from "./ChangedFileTree";
import {
  conflictLabel,
  draftConflictLabel,
  inProgress,
  operationGroups,
  progressLabel,
} from "../domain/inProgress";
import type { OperationGroup } from "../domain/inProgress";
import {
  OperationMessage,
  OperationOverview,
  undoNote,
  useConflictSummaries,
} from "./OperationInspector";
import { shortOid } from "../domain/shortOid";
import { MetaRow } from "./InspectorParts";
import { FileRowsSkeleton, ReadingStatus, WhenSlow } from "./Skeleton";
import type { OpenedFile } from "./InspectorParts";

export type WorktreeWrites = {
  busy: boolean;
  merge: MergeState | null;
  write: (
    worktree: RepositoryRoot,
    kind: FileWrite,
    paths: readonly string[],
  ) => Promise<unknown>;
  commit: (worktree: RepositoryRoot, write: Write) => Promise<Outcome>;
  confirmDiscard: (
    worktree: RepositoryRoot,
    paths: readonly string[],
    returnFocus?: () => void,
  ) => void;
  confirmStash: (worktree: RepositoryRoot, paths: readonly string[]) => void;
  lostFocus: () => void;
};

const GROUP_MAX_ROWS = 12;

type RowFocus = { row: string; side: ListSide };

function WorktreeFiles({
  managed,
  resolvable,
  blocked,
  group,
  labels,
  collapse,
  selectedFile,
  onSelectFile,
  busy,
  onWrite,
  discardable,
  onDiscard,
  onStash,
  onRowFocus,
  refocusPath,
  onFocused,
}: {
  group: WorktreeGroup | OperationGroup;
  labels?: ReadonlyMap<string, RowLabel>;
  collapse?: { open: boolean; onToggle: () => void };
  managed: boolean;
  resolvable: ReadonlySet<string>;
  blocked: ReadonlyMap<string, string>;
  selectedFile: OpenedFile | null;
  onSelectFile: (path: string, side: ListSide) => void;
  busy: boolean;
  onWrite: (
    kind: FileWrite,
    side: ListSide,
    paths: string[],
    row?: string,
  ) => void;
  discardable: ReadonlySet<string>;
  onDiscard: (paths: string[], row?: string) => void;
  onStash: (paths: string[]) => void;
  onRowFocus: (focus: RowFocus) => void;
  refocusPath: string | null;
  onFocused: () => void;
}) {
  const { title, files, side } = group;
  const operation = "kind" in group;
  const { kind, row } = listWrites[side];
  const all = operation && side !== "unstaged" ? null : listWrites[side].all;
  const actions: RowAction[] = [
    {
      label: row,
      disabled: busy,
      appliesTo: resolvable,
      blockedBy: blocked,
      run: (paths, target) => onWrite(kind, side, paths, target),
    },
  ];
  if (side === "conflict")
    actions.unshift({
      label: "Open in resolver",
      disabled: false,
      run: ([path]) => {
        if (path !== undefined) onSelectFile(path, side);
      },
    });
  const discarding = side === "unstaged";
  if (discarding && !managed)
    actions.push({
      label: "Discard changes…",
      disabled: busy,
      run: onDiscard,
      appliesTo: discardable,
    });
  if (!managed)
    actions.push({
      label: "Stash…",
      disabled: busy,
      run: (paths) => onStash(paths),
    });
  const discardAll =
    !managed && discarding && files.some((file) => discardable.has(file.path));
  return (
    <section
      className={`worktree-group${operation ? " operation-group" : ""}`}
      aria-label={title}
    >
      <header className="worktree-group-header">
        {collapse ? (
          <button
            className="changed-files-title"
            aria-expanded={collapse.open}
            onClick={collapse.onToggle}
          >
            {collapse.open ? (
              <ChevronDown size={12} />
            ) : (
              <ChevronRight size={12} />
            )}
            {title}
            <span className="count">{files.length}</span>
          </button>
        ) : (
          <h3 className="changed-files-title">
            {title}
            <span className="count">{files.length}</span>
          </h3>
        )}
        {all !== null && (
          <button
            className="button secondary list-action"
            aria-disabled={
              busy || files.some((file) => !resolvable.has(file.path))
            }
            onClick={() => {
              if (!busy && files.every((file) => resolvable.has(file.path)))
                onWrite(
                  kind,
                  side,
                  files.map((file) => file.path),
                );
            }}
          >
            {all}
          </button>
        )}
        {discardAll && (
          <button
            className="button secondary list-action"
            aria-disabled={busy}
            onClick={() => {
              if (!busy) onDiscard(files.map((file) => file.path));
            }}
          >
            Discard all…
          </button>
        )}
      </header>
      {(collapse?.open ?? true) && (
        <ChangedFileTree
          key={files
            .map(
              (file) =>
                `${file.status}:${file.path}:${labels?.get(file.path)?.text ?? ""}`,
            )
            .join("\0")}
          files={files}
          labels={labels}
          selectedPath={selectedFile?.side === side ? selectedFile.path : null}
          onSelectFile={(path) => onSelectFile(path, side)}
          maxRows={GROUP_MAX_ROWS}
          actions={actions}
          refocusPath={refocusPath}
          onFocused={onFocused}
          onRowFocus={(row) => onRowFocus({ row, side })}
        />
      )}
    </section>
  );
}

function rowPermissions(
  group: WorktreeGroup | OperationGroup,
  reasonFor: (path: string) => string | null,
) {
  const blocked = new Map<string, string>();
  for (const { path } of group.files) {
    const reason = reasonFor(path);
    if (reason !== null) blocked.set(path, reason);
  }
  return {
    blocked,
    resolvable: new Set(
      group.files.map(({ path }) => path).filter((path) => !blocked.has(path)),
    ),
  };
}

export function WorktreeInspector({
  worktree,
  changes,
  snapshot,
  onSelect,
  selectedFile,
  onSelectFile,
  onRefresh,
  writes,
}: {
  worktree: Worktree;
  changes: WorktreeChanges | undefined;
  snapshot: RepositorySnapshot;
  onSelect: (selection: Selection) => void;
  selectedFile: OpenedFile | null;
  onSelectFile: (path: string, side: ListSide) => void;
  onRefresh: () => void;
  writes: WorktreeWrites;
}) {
  useDraftImpact();
  const [focusAfter, setFocusAfter] = useState<RowFocus | null>(null);
  const clearFocus = useCallback(() => setFocusAfter(null), []);
  const lastRow = useRef<RowFocus | null>(null);
  const resume = useRef<(RowFocus & { near?: string[] }) | null>(null);
  const writing = useRef(false);
  const lists = useRef<HTMLDivElement>(null);
  const operation = inProgress(writes.merge);
  const running = operation.kind === "running" ? operation : null;
  const idle = writes.merge === null || writes.merge.kind === "idle";
  const [cleanShown, setCleanShown] = useState<string | null>(null);
  const groups: (WorktreeGroup | OperationGroup)[] =
    changes?.kind !== "ready"
      ? []
      : running
        ? operationGroups(running.progress, changes.status.entries)
        : worktreeGroups(changes.status.entries).filter(
            (group) => group.files.length > 0,
          );
  const conflictSummaries = useConflictSummaries(
    worktree.root,
    writes.merge,
    groups
      .find((group) => group.side === "conflict")
      ?.files.map(({ path }) => path) ?? [],
  );
  const summaryOf = (path: string) =>
    conflictSummaries.kind === "ready"
      ? conflictSummaries.value.get(path)
      : undefined;
  const unresolvedLabel = (path: string) => {
    const draft = resolutionOf(resolutionKey(worktree.root, path));
    if (draft && isDirty(draft)) return draftConflictLabel(draft.text);
    if (draft && markBlock(draft) === "markers") return "Leftover markers";
    const summary = summaryOf(path);
    return summary ? conflictLabel(summary) : "Conflicted";
  };
  const markReason = (path: string) => {
    const draft = resolutionOf(resolutionKey(worktree.root, path));
    if (draft !== null) {
      const block = markBlock(draft);
      return block === null ? null : markReasons[block];
    }
    if (conflictSummaries.kind === "error") return markReasons.unreadable;
    const summary = summaryOf(path);
    if (summary === undefined) return markReasons.reading;
    return summary.kind === "text" && summary.conflicts > 0
      ? markReasons.conflicts
      : null;
  };
  const rowReason = (side: ListSide, path: string) => {
    const owned = mergeAllows(writes.merge, {
      kind: side === "staged" ? "unstageFiles" : "stageFiles",
      entries:
        changes?.kind === "ready"
          ? changes.status.entries.filter((entry) => entry.path === path)
          : [],
    });
    if (!owned) return "This file is outside the operation's affected paths.";
    return side === "conflict" ? markReason(path) : null;
  };
  const labelsOf = (group: WorktreeGroup | OperationGroup) =>
    !("kind" in group) ||
    (group.kind !== "unresolved" && group.kind !== "resolved")
      ? undefined
      : new Map(
          group.files.map(({ path }): [string, RowLabel] => [
            path,
            group.kind === "resolved"
              ? { text: "Resolved", tone: "success" }
              : {
                  text: unresolvedLabel(path),
                  tone: "warning",
                },
          ]),
        );
  const collapseOf = (group: WorktreeGroup | OperationGroup) =>
    running &&
    "kind" in group &&
    (group.kind === "clean" || group.kind === "staged")
      ? {
          open: cleanShown === running.key,
          onToggle: () =>
            setCleanShown(cleanShown === running.key ? null : running.key),
        }
      : undefined;
  const discardable =
    changes?.kind === "ready"
      ? discardablePaths(changes.status)
      : new Set<string>();
  const listed = (row: string, side?: ListSide) =>
    groups.some(
      (group) =>
        (side ?? group.side) === group.side && listsRow(group.files, row),
    );
  const followWrite = useEffectEvent((busy: boolean) => {
    if (busy) {
      writing.current = true;
      const row =
        resume.current ??
        focusAfter ??
        (lists.current?.contains(document.activeElement)
          ? lastRow.current
          : null);
      const files = groups.find((group) => group.side === row?.side)?.files;
      resume.current = row && {
        ...row,
        near: rowsAfterThenBefore(files ?? [], row.row),
      };
      return;
    }
    if (!writing.current) return;
    writing.current = false;
    const row = resume.current;
    resume.current = null;
    const target =
      row === null
        ? undefined
        : listed(row.row)
          ? row.row
          : row.near?.find((near) => listed(near, row.side));
    if (row !== null && target !== undefined)
      setFocusAfter({ row: target, side: row.side });
    else writes.lostFocus();
  });
  useEffect(() => {
    followWrite(writes.busy);
  }, [writes.busy]);
  const listsFocus = (group: WorktreeGroup) =>
    focusAfter !== null && listsRow(group.files, focusAfter.row);
  const focusTarget =
    groups.find(
      (group) => listsFocus(group) && group.side === focusAfter?.side,
    ) ?? groups.find(listsFocus);
  const unlisted = focusAfter !== null && focusTarget === undefined;
  useEffect(() => {
    if (unlisted) clearFocus();
  }, [unlisted, clearFocus]);
  const onWrite = (
    kind: FileWrite,
    side: ListSide,
    paths: string[],
    row?: string,
  ) => {
    const files = groups.find((group) => group.side === side)?.files ?? [];
    const last = lastRow.current;
    const first = changedFileTreeInput(files).paths.at(0);
    resume.current =
      row !== undefined
        ? { row, side }
        : last?.side === side && listsRow(files, last.row)
          ? last
          : first === undefined
            ? null
            : { row: first, side };
    void writes.write(worktree.root, kind, paths);
  };
  const { head } = worktree;
  const branch = headBranchName(head, snapshot.branches);
  return (
    <div className="worktree-inspector">
      <div className="inspector-content">
        {running ? (
          <>
            <OperationOverview running={running} />
            <header className="operation-files-header">
              <h3>Files</h3>
              <span>{progressLabel(running.progress)}</span>
            </header>
          </>
        ) : (
          <>
            <header className="worktree-group-header">
              <h2>Uncommitted changes</h2>
              {changes?.kind === "ready" &&
                changes.status.entries.length > 0 &&
                idle && (
                  <button
                    className="button secondary list-action"
                    aria-disabled={writes.busy}
                    onClick={() => {
                      if (!writes.busy) writes.confirmStash(worktree.root, []);
                    }}
                  >
                    Stash…
                  </button>
                )}
            </header>
            <dl className="commit-metadata">
              <MetaRow label="Worktree" icon={<FolderGit2 size={13} />}>
                <span className="meta-primary">{worktree.name}</span>
                <span className="meta-secondary" title={worktree.root}>
                  {worktree.root}
                </span>
              </MetaRow>
              <MetaRow label="HEAD" icon={<GitCommitHorizontal size={14} />}>
                <span className="meta-primary parents">
                  {head.kind === "unborn" ? (
                    "No commits yet"
                  ) : (
                    <button
                      className="sha-chip"
                      title={`Open HEAD ${head.oid}`}
                      onClick={() =>
                        onSelect({ kind: "commit", oid: head.oid })
                      }
                    >
                      <code>{shortOid(head.oid)}</code>
                      <ArrowUpRight size={12} />
                    </button>
                  )}
                </span>
                <span className="meta-secondary">
                  {branch === null ? "Detached HEAD" : `On ${branch}`}
                </span>
              </MetaRow>
            </dl>
          </>
        )}
        {changes === undefined ? (
          <WhenSlow>
            <div className="worktree-groups skeleton">
              <ReadingStatus what="changes" />
              <FileRowsSkeleton />
            </div>
          </WhenSlow>
        ) : changes.kind === "error" ? (
          <div className="inspector-empty">
            {changes.error.kind === "gitFailed" ? (
              <pre className="problem-detail" role="alert">
                {clampMessage(changes.error.message)}
              </pre>
            ) : (
              <p role="alert">{changes.error.message}</p>
            )}
            <button className="button secondary" onClick={onRefresh}>
              Refresh
            </button>
          </div>
        ) : changes.status.entries.length === 0 ? (
          <p className="muted">No uncommitted changes.</p>
        ) : (
          <div className="worktree-groups" ref={lists}>
            {groups.map((group) => (
              <WorktreeFiles
                key={group.title}
                group={group}
                labels={labelsOf(group)}
                collapse={collapseOf(group)}
                managed={!idle}
                {...rowPermissions(group, (path) =>
                  rowReason(group.side, path),
                )}
                selectedFile={selectedFile}
                onSelectFile={onSelectFile}
                busy={writes.busy}
                onWrite={onWrite}
                discardable={discardable}
                onStash={(paths) => writes.confirmStash(worktree.root, paths)}
                onDiscard={(paths, row) =>
                  writes.confirmDiscard(
                    worktree.root,
                    paths,
                    row === undefined
                      ? undefined
                      : () => setFocusAfter({ row, side: "unstaged" }),
                  )
                }
                onRowFocus={(focus) => (lastRow.current = focus)}
                refocusPath={
                  group === focusTarget ? (focusAfter?.row ?? null) : null
                }
                onFocused={clearFocus}
              />
            ))}
          </div>
        )}
        {running && running.phase !== "empty" && running.verb !== "rebase" && (
          <OperationMessage running={running} />
        )}
      </div>
      {running && <p className="operation-footer">{undoNote(running)}</p>}
      {changes?.kind === "ready" && idle && (
        <CommitBox
          status={changes.status}
          branch={headBranchName(changes.status.head, snapshot.branches)}
          staged={
            groups.find((group) => group.side === "staged")?.files.length ?? 0
          }
          busy={writes.busy}
          onCommit={writes.commit}
        />
      )}
    </div>
  );
}
