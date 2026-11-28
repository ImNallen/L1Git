import type { RepositorySnapshot } from "./repository";

export const HISTORY_PAGE = 1000;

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
