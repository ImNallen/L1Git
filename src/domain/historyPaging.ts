import type { Problem, RepositorySnapshot } from "./repository";

export const HISTORY_PAGE = 1000;

/** Whether a page of older commits is being read, or why the last read failed. */
export type HistoryPaging =
  | { kind: "idle" }
  | { kind: "loading" }
  | { kind: "failed"; problem: Problem };

/**
 * A reread keeps every commit already loaded. Once the whole history is
 * loaded it reads a page more, so new commits don't push the first one out.
 */
export function historyToReread(loaded: RepositorySnapshot | null): number {
  if (loaded === null) return HISTORY_PAGE;
  const count = loaded.commits.length;
  return Math.max(
    HISTORY_PAGE,
    loaded.historyTruncated ? count : count + HISTORY_PAGE,
  );
}
