import type { Problem, RepositorySnapshot } from "./repository";

export const HISTORY_PAGE = 1000;

/** Whether a page of older commits is being read, or why the last read failed. */
export type HistoryPaging =
  | { kind: "idle" }
  | { kind: "loading" }
  | { kind: "failed"; problem: Problem };

/**
 * How many commits to read so `count` of them load: whole pages, and at
 * least a page past the `loaded` ones.
 */
export function historyThrough(loaded: number, count: number): number {
  return Math.max(
    loaded + HISTORY_PAGE,
    Math.ceil(count / HISTORY_PAGE) * HISTORY_PAGE,
  );
}

/**
 * A reread reads a page past the loaded commits, so commits that arrived
 * since can't push loaded ones out. `keepLoaded` trims the extra back off.
 */
export function historyToReread(loaded: RepositorySnapshot | null): number {
  return (loaded?.commits.length ?? 0) + HISTORY_PAGE;
}

/**
 * Ends a reread at the commit the loaded history ended with. A reread that
 * no longer has that commit keeps everything it read.
 */
export function keepLoaded(
  loaded: RepositorySnapshot | null,
  read: RepositorySnapshot,
): RepositorySnapshot {
  const last = loaded?.commits.at(-1);
  if (last === undefined) return read;
  const end = read.commits.findIndex((commit) => commit.oid === last.oid) + 1;
  if (end === 0 || end === read.commits.length) return read;
  const commits = read.commits.slice(0, end);
  const kept = new Set(commits.map((commit) => commit.oid));
  return {
    ...read,
    commits,
    squashes: read.squashes.filter(
      (squash) => kept.has(squash.commit) && kept.has(squash.tip),
    ),
    historyTruncated: true,
  };
}
