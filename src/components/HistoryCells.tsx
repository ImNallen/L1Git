import { useEffect, useState } from "react";
import type { ReactNode } from "react";
import type { HistoryPaging } from "../domain/historyPaging";
import { changeSummary } from "../domain/worktree";
import type { WorktreeRow } from "../domain/worktree";
import { shortRelativeTime } from "../domain/time";
import type { Commit, LineStats } from "../domain/repository";
import { formatChangeCount } from "../historyColumns";
import type { ColumnId } from "../historyColumns";

export function WorktreeDescription({ row }: { row: WorktreeRow }) {
  const summary =
    row.changes.kind === "error"
      ? "Could not read the changes"
      : changeSummary(row.changes.status.entries);
  return (
    <button
      className="commit-cell"
      tabIndex={-1}
      aria-label={`Uncommitted changes in ${row.worktree.name}, ${summary}`}
    >
      <span className="commit-subject worktree-subject">
        Uncommitted changes
      </span>
      <span className="worktree-summary" title={summary}>
        {summary}
      </span>
    </button>
  );
}

function ChangesCell({ stats }: { stats: LineStats | undefined }) {
  if (!stats) return <td role="gridcell" className="changes-cell" />;
  const { added, deleted } = stats;
  const lines = (count: number) =>
    `${count.toLocaleString()} line${count === 1 ? "" : "s"}`;
  const label = `${lines(added)} added, ${lines(deleted)} deleted`;
  return (
    <td
      role="gridcell"
      className="changes-cell"
      aria-label={label}
      title={label}
    >
      <span className="change-stat added">+{formatChangeCount(added)}</span>
      <span className={`change-stat deleted${deleted === 0 ? " zero" : ""}`}>
        {"\u2212"}
        {formatChangeCount(deleted)}
      </span>
    </td>
  );
}

function TextCell({
  className,
  title,
  children,
}: {
  className?: string;
  title: string;
  children: ReactNode;
}) {
  return (
    <td
      role="gridcell"
      className={className ? `text-cell ${className}` : "text-cell"}
      title={title}
    >
      <span>{children}</span>
    </td>
  );
}

type CellContext = {
  stats: LineStats | undefined;
  shortOid: string;
  now: number;
};

export const cells: Record<
  ColumnId,
  (commit: Commit, context: CellContext) => ReactNode
> = {
  author: (commit) => (
    <TextCell
      className="author-cell"
      title={`${commit.author} <${commit.email}>`}
    >
      {commit.author}
    </TextCell>
  ),
  date: (commit, { now }) => (
    <TextCell
      className="date-cell"
      title={new Date(commit.timestamp * 1000).toLocaleString()}
    >
      {shortRelativeTime(commit.timestamp, now)}
    </TextCell>
  ),
  sha: (commit, { shortOid }) => (
    <TextCell className="sha-cell" title={commit.oid}>
      {shortOid}
    </TextCell>
  ),
  changes: (_, { stats }) => <ChangesCell stats={stats} />,
};

export function useNowSeconds(ticking: boolean): number {
  const [now, setNow] = useState(() => Date.now() / 1000);
  useEffect(() => {
    if (!ticking) return;
    const tick = () => setNow(Date.now() / 1000);
    tick();
    const timer = window.setInterval(tick, 60_000);
    return () => window.clearInterval(timer);
  }, [ticking]);
  return now;
}

export const commitCount = (count: number) =>
  `${count.toLocaleString()} commit${count === 1 ? "" : "s"}`;

export function HistoryEnd({
  loaded,
  truncated,
  paging,
  onLoadOlder,
}: {
  loaded: number;
  truncated: boolean;
  paging: HistoryPaging;
  onLoadOlder: () => void;
}) {
  if (paging.kind === "loading")
    return (
      <div className="history-end" role="status" aria-busy="true">
        Loading older commits…
      </div>
    );
  if (paging.kind === "failed")
    return (
      <div className="history-end" role="alert" title={paging.problem.message}>
        Could not load older commits.
        <button className="button secondary" onClick={onLoadOlder}>
          Retry
        </button>
      </div>
    );
  if (truncated)
    return (
      <div className="history-end">
        <button className="button secondary" onClick={onLoadOlder}>
          Load older commits
        </button>
      </div>
    );
  if (loaded === 0) return null;
  return (
    <div className="history-end" role="status">
      Beginning of history · {commitCount(loaded)}
    </div>
  );
}
