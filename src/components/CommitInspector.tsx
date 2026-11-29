import { useRepositoryMotion } from "./useRepositoryMotion";
import { MotionBoundary } from "./MotionBoundary";
import { Collapse } from "./Collapse";
import { useCopy } from "./useCopy";
import { useInspectorMotion } from "./useInspectorMotion";
import { WorkspaceIcon } from "./WorkspaceIcon";
import { useEffect, useLayoutEffect, useMemo, useRef, useState } from "react";
import type { ReactNode, Ref } from "react";
import {
  ArrowLeftRight,
  ArrowRight,
  ArrowUpRight,
  Check,
  ChevronDown,
  ChevronRight,
  FolderGit2,
  GitCommitHorizontal,
  LoaderCircle,
} from "lucide-react";
import { initials } from "../domain/author";
import { sameComparison } from "../domain/comparison";
import type { Comparison } from "../domain/comparison";
import type {
  ChangedFile,
  Commit,
  RepositoryRoot,
  RepositorySnapshot,
  Worktree,
} from "../domain/repository";
import type { ListSide, WorktreeChanges } from "../domain/worktree";
import type { Selection } from "../domain/selection";
import { useLineStats } from "../useLineStats";
import type { DetailState } from "../useWorkspace";
import type { UserSelection } from "../shell/navigation";
import type { CommitPlacement } from "../shell/useHistoryPane";
import { ChangedFileTree, changeStatuses } from "./ChangedFileTree";
import { inProgress, operationWords } from "../domain/inProgress";
import { RefBadge } from "./RefBadges";
import { shortOid } from "../domain/shortOid";
import { MetaRow } from "./InspectorParts";
import type { OpenedFile } from "./InspectorParts";
import { WorktreeInspector } from "./WorktreeInspector";
import type { WorktreeWrites } from "./WorktreeInspector";

type Props = {
  state: DetailState;
  root: RepositoryRoot;
  selecting: UserSelection;
  comparison: Comparison | null;
  snapshot: RepositorySnapshot;
  placement: CommitPlacement;
  selectedFile: OpenedFile | null;
  onSelectFile: (path: string, side: ListSide | null) => void;
  onRetry: () => void;
  worktree: { worktree: Worktree; changes: WorktreeChanges | undefined } | null;
  onRefreshChanges: () => void;
  writes: WorktreeWrites;
};

export function InspectorFrame({
  ref,
  heading,
  children,
}: {
  ref?: Ref<HTMLElement>;
  heading?: ReactNode;
  children?: ReactNode;
}) {
  return (
    <aside ref={ref} className="inspector" aria-label="Commit inspector">
      <div className="inspector-heading">
        {heading ?? <span>Commit details</span>}
      </div>
      {children}
    </aside>
  );
}

const changeKinds = [
  { gitStatus: "added", symbol: "+", label: "added" },
  { gitStatus: "modified", symbol: "~", label: "modified" },
  { gitStatus: "deleted", symbol: "\u2212", label: "deleted" },
] as const;

/** Long bodies start clipped so the changed files stay in view. */
function CommitMessage({ body }: { body: string }) {
  const ref = useRef<HTMLPreElement>(null);
  const [expanded, setExpanded] = useState(false);
  const [overflows, setOverflows] = useState(false);
  useLayoutEffect(() => {
    const message = ref.current;
    if (!message || expanded) return;
    const measure = () =>
      setOverflows(message.scrollHeight > message.clientHeight + 1);
    measure();
    const observer = new ResizeObserver(measure);
    observer.observe(message);
    return () => observer.disconnect();
  }, [expanded, body]);
  if (body === "") return null;
  return (
    <div className="commit-message-block">
      <pre
        ref={ref}
        className={`commit-message${expanded ? "" : " clipped"}${overflows && !expanded ? " fading" : ""}`}
      >
        {body}
      </pre>
      {(overflows || expanded) && (
        <button
          className="message-toggle"
          aria-expanded={expanded}
          onClick={() => setExpanded(!expanded)}
        >
          {expanded ? "Show less" : "Show more"}
        </button>
      )}
    </div>
  );
}

export function CommitInspector({
  state,
  root,
  selecting,
  comparison,
  snapshot,
  placement,
  selectedFile,
  onSelectFile,
  onRetry,
  worktree,
  onRefreshChanges,
  writes,
}: Props) {
  const {
    selection,
    compare,
    select: onSelect,
    swapCompare: onSwap,
  } = selecting;
  const { refs, lane } = placement;
  const { copy, copyText, forgetCopy } = useCopy();
  const [changesOpen, setChangesOpen] = useState(true);
  useEffect(() => {
    forgetCopy();
  }, [selection, forgetCopy]);
  const inspectedCommit =
    state.kind === "ready" && state.detail.target.kind === "commit"
      ? state.detail.target.commit
      : null;
  const inspected = useMemo(
    () => (inspectedCommit === null ? [] : [inspectedCommit]),
    [inspectedCommit],
  );
  const lineStats = useLineStats(root, inspected);
  const motionRoot = useRef<HTMLElement>(null);
  const repositoryMotion = useRepositoryMotion(motionRoot, root);
  const motion = useInspectorMotion(
    motionRoot,
    root,
    inspectedCommit?.oid ?? null,
    selection?.kind === "commit" ? selection.oid : null,
  );
  const current = (key: { root: RepositoryRoot; comparison: Comparison }) =>
    key.root === root &&
    comparison !== null &&
    sameComparison(key.comparison, comparison);
  const detail = state.kind === "ready" && current(state) ? state.detail : null;
  const error = state.kind === "error" && current(state) ? state.error : null;

  if (selection?.kind === "worktree" && compare === null) {
    const operation = worktree ? inProgress(writes.merge) : null;
    return (
      <InspectorFrame
        ref={motionRoot}
        heading={
          operation?.kind === "running" ? (
            <span>{operationWords[operation.verb].title}</span>
          ) : undefined
        }
      >
        <MotionBoundary {...repositoryMotion} />
        <MotionBoundary {...motion} />
        {worktree ? (
          <WorktreeInspector
            worktree={worktree.worktree}
            changes={worktree.changes}
            snapshot={snapshot}
            onSelect={onSelect}
            selectedFile={selectedFile}
            onSelectFile={onSelectFile}
            onRefresh={onRefreshChanges}
            writes={writes}
          />
        ) : (
          <div className="inspector-empty">
            <p>This worktree is no longer listed.</p>
          </div>
        )}
      </InspectorFrame>
    );
  }

  const pending = error ? (
    <div className="inspector-empty">
      <p role="alert">{error.message}</p>
      <button className="button secondary" onClick={onRetry}>
        Retry details
      </button>
    </div>
  ) : (
    <div className="inspector-empty">
      {selection ? (
        <>
          <LoaderCircle size={23} className="spin" />
          <p>{compare ? "Reading comparison…" : "Reading commit…"}</p>
        </>
      ) : (
        <>
          <GitCommitHorizontal size={30} />
          <p>Select a commit to inspect it.</p>
        </>
      )}
    </div>
  );

  if (compare !== null)
    return (
      <InspectorFrame
        ref={motionRoot}
        heading={
          <span className="compare-ends">
            <code>{shortOid(compare.base)}</code>
            <ArrowRight size={12} aria-label="to" />
            <code>
              {compare.target.kind === "commit"
                ? shortOid(compare.target.oid)
                : "Working copy"}
            </code>
            {compare.target.kind === "commit" && (
              <button
                className="button secondary compare-swap"
                onClick={onSwap}
                title="Swap the base and the target"
              >
                <ArrowLeftRight size={12} />
                <span>Swap</span>
              </button>
            )}
          </span>
        }
      >
        <MotionBoundary {...repositoryMotion} />
        <MotionBoundary {...motion} />
        {detail ? (
          <div className="inspector-content">
            <h2>
              {detail.target.kind === "worktree"
                ? "Compared with the working copy"
                : "Compared commits"}
            </h2>
            <dl className="commit-metadata">
              {detail.base.kind === "commit" && (
                <CompareEnd
                  label="Base"
                  commit={detail.base.commit}
                  onSelect={onSelect}
                />
              )}
              {detail.target.kind === "commit" ? (
                <CompareEnd
                  label="Target"
                  commit={detail.target.commit}
                  onSelect={onSelect}
                />
              ) : (
                <MetaRow label="Target" icon={<FolderGit2 size={13} />}>
                  <span className="meta-primary">
                    {snapshot.worktrees.find(
                      (listed) =>
                        detail.target.kind === "worktree" &&
                        listed.root === detail.target.root,
                    )?.name ?? "Working copy"}
                  </span>
                  <span className="meta-secondary" title={detail.target.root}>
                    {detail.target.root}
                  </span>
                </MetaRow>
              )}
            </dl>
            <ChangedFiles
              files={detail.files}
              treeKey={JSON.stringify(comparison)}
              title={`Compared ${compare.base} with ${compare.target.kind === "commit" ? compare.target.oid : "the working copy"}. Renames appear as added and deleted paths.`}
              empty={
                detail.target.kind === "worktree"
                  ? "No changes between this commit and the working copy."
                  : "No changes between these commits."
              }
              open={changesOpen}
              onToggle={() => setChangesOpen(!changesOpen)}
              selectedFile={selectedFile}
              onSelectFile={onSelectFile}
            />
          </div>
        ) : (
          pending
        )}
      </InspectorFrame>
    );

  const target = detail?.target.kind === "commit" ? detail.target : null;
  const stashed = target
    ? snapshot.stashes.filter((stash) => stash.oid === target.commit.oid)
    : [];
  // A stash's other parents hold its index and untracked files, not history.
  const parents =
    stashed.length > 0
      ? (target?.commit.parents.slice(0, 1) ?? [])
      : (target?.commit.parents ?? []);
  return (
    <InspectorFrame ref={motionRoot}>
      <MotionBoundary {...repositoryMotion} />
      <MotionBoundary {...motion} />
      {detail && target ? (
        <div className="inspector-content commit-details">
          <div className="commit-information">
            <button
              className={`sha-chip ${copy}`}
              onClick={() => void copyText(target.commit.oid)}
              aria-label={`Copy commit SHA ${target.commit.oid}`}
              title={copy === "copied" ? "Copied" : `Copy ${target.commit.oid}`}
            >
              <code>{shortOid(target.commit.oid)}</code>
              {copy === "copied" ? (
                <Check size={16} />
              ) : (
                <WorkspaceIcon name="Copy" />
              )}
            </button>
            <span className="visually-hidden" role="status">
              {copy === "copied" ? "Commit SHA copied" : ""}
            </span>
            {copy === "failed" && (
              <p className="copy-error">
                Could not copy. Select the SHA to copy it:{" "}
                <code>{target.commit.oid}</code>
              </p>
            )}
            <div className="commit-message-section">
              <h2>{target.commit.subject || "(no subject)"}</h2>
              <CommitMessage
                key={`message:${target.commit.oid}`}
                body={target.message.split("\n").slice(1).join("\n").trim()}
              />
            </div>
            <div className="inspector-refs">
              {refs.map((label, index) => (
                <RefBadge key={index} label={label} lane={lane} />
              ))}
              {stashed.map((stash) => (
                <span className="ref-badge stash" key={stash.name}>
                  {stash.name}
                </span>
              ))}
            </div>
            <dl className="commit-metadata">
              <MetaRow
                label="Author"
                avatar
                icon={initials(target.commit.author)}
              >
                <span className="meta-primary">{target.commit.author}</span>
                <span className="meta-secondary" title={target.commit.email}>
                  {target.commit.email}
                </span>
              </MetaRow>
              <div className="meta-row">
                <dt>Committed</dt>
                <dd>
                  <CommitTime timestamp={target.commit.timestamp} />
                </dd>
              </div>
              <MetaRow
                label={parents.length === 1 ? "Parent" : "Parents"}
                showLabel
                icon={<GitCommitHorizontal size={14} />}
              >
                <span className="meta-primary parents">
                  {parents.length === 0
                    ? "Root commit"
                    : parents.map((parent) => (
                        <button
                          className="sha-chip"
                          key={parent}
                          title={`Open parent ${parent}`}
                          onClick={() =>
                            onSelect({ kind: "commit", oid: parent })
                          }
                        >
                          <code>{shortOid(parent)}</code>
                          <ArrowUpRight size={12} />
                        </button>
                      ))}
                </span>
              </MetaRow>
            </dl>
          </div>
          <ChangedFiles
            files={detail.files}
            treeKey={target.commit.oid}
            lineStats={lineStats.get(target.commit.oid) ?? null}
            title={`${detail.base.kind === "emptyTree" ? "Compared with the empty tree" : "Compared with the first parent"}. Renames appear as added and deleted paths.`}
            empty="No paths changed against this base."
            open={changesOpen}
            onToggle={() => setChangesOpen(!changesOpen)}
            selectedFile={selectedFile}
            onSelectFile={onSelectFile}
          />
        </div>
      ) : (
        pending
      )}
    </InspectorFrame>
  );
}

function CompareEnd({
  label,
  commit,
  onSelect,
}: {
  label: "Base" | "Target";
  commit: Commit;
  onSelect: (selection: Selection) => void;
}) {
  return (
    <MetaRow label={label} icon={<GitCommitHorizontal size={14} />}>
      <span className="meta-primary" title={commit.subject}>
        {commit.subject || "(no subject)"}
      </span>
      <span className="meta-secondary parents">
        <span aria-hidden="true">{label}</span>
        <button
          className="sha-chip"
          title={`Open ${commit.oid}`}
          onClick={() => onSelect({ kind: "commit", oid: commit.oid })}
        >
          <code>{shortOid(commit.oid)}</code>
          <ArrowUpRight size={12} />
        </button>
      </span>
    </MetaRow>
  );
}

function CommitTime({ timestamp }: { timestamp: number }) {
  const at = new Date(timestamp * 1000);
  return (
    <time dateTime={at.toISOString()}>
      {at.toLocaleDateString("en-GB", {
        day: "numeric",
        month: "short",
        year: "numeric",
      })}{" "}
      ·{" "}
      {at.toLocaleTimeString("en-GB", {
        hour: "2-digit",
        minute: "2-digit",
      })}
    </time>
  );
}

function ChangedFiles({
  files,
  lineStats,
  treeKey,
  title,
  empty,
  open,
  onToggle,
  selectedFile,
  onSelectFile,
}: {
  files: ChangedFile[];
  lineStats?: { added: number; deleted: number } | null;
  treeKey: string;
  title: string;
  empty: string;
  open: boolean;
  onToggle: () => void;
  selectedFile: OpenedFile | null;
  onSelectFile: (path: string, side: ListSide | null) => void;
}) {
  return (
    <section className="changed-files-section">
      <button
        className="changed-files-heading"
        aria-expanded={open}
        aria-controls="changed-files"
        onClick={onToggle}
        title={title}
      >
        <span className="changed-files-title">
          {open ? <ChevronDown size={13} /> : <ChevronRight size={13} />}
          Changed files
          <span className="count">{files.length}</span>
        </span>
        <span className="change-summary">
          {lineStats ? (
            <>
              <span className="change-stat added">+{lineStats.added}</span>
              <span
                className={`change-stat deleted${lineStats.deleted === 0 ? " zero" : ""}`}
              >
                −{lineStats.deleted}
              </span>
            </>
          ) : (
            lineStats === undefined &&
            changeKinds.flatMap(({ gitStatus, symbol, label }) => {
              const count = files.filter(
                (file) => changeStatuses[file.status].gitStatus === gitStatus,
              ).length;
              return count === 0
                ? []
                : [
                    <span
                      key={gitStatus}
                      className={`change-stat ${gitStatus}`}
                      title={`${count} ${label}`}
                      aria-label={`${count} ${label}`}
                    >
                      {symbol}
                      {count}
                    </span>,
                  ];
            })
          )}
        </span>
      </button>
      <Collapse open={open} className="changed-files-collapse">
        <div id="changed-files" className="changed-files">
          {files.length > 0 ? (
            <ChangedFileTree
              key={`${treeKey}\0${files.map((file) => `${file.status}:${file.path}`).join("\0")}`}
              files={files.map((file) => ({
                path: file.path,
                status: changeStatuses[file.status].gitStatus,
              }))}
              selectedPath={selectedFile?.path ?? null}
              onSelectFile={(path) => onSelectFile(path, null)}
            />
          ) : (
            <p className="muted">{empty}</p>
          )}
        </div>
      </Collapse>
    </section>
  );
}
