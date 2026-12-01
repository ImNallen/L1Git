import type { HistoryMatch, Oid, RepositorySnapshot } from "./repository";

export function normalizeSearch(text: string): string {
  return text.normalize("NFC").toLocaleLowerCase();
}

/** Where a history search stands for the current query. */
export type HistorySearch =
  | { kind: "idle" }
  | { kind: "searching" }
  | { kind: "found"; matches: readonly HistoryMatch[]; more: boolean }
  | { kind: "failed" };

/**
 * The matches History offers. A loaded match the branch filter hides drops
 * out. A match past the loaded commits stays until it loads.
 */
export function shownMatches(
  matches: readonly HistoryMatch[],
  loaded: ReadonlyMap<Oid, number>,
  visible: ReadonlySet<Oid>,
): HistoryMatch[] {
  return matches.filter(
    (match) => !loaded.has(match.oid) || visible.has(match.oid),
  );
}

export function matchCount(search: HistorySearch, selected: Oid | null) {
  switch (search.kind) {
    case "idle":
      return "";
    case "searching":
      return "Searching…";
    case "failed":
      return "Could not search";
    case "found": {
      const total = search.matches.length;
      if (total === 0) return "No matches";
      const all = `${total.toLocaleString()}${search.more ? "+" : ""}`;
      const at = search.matches.findIndex((match) => match.oid === selected);
      if (at >= 0) return `${(at + 1).toLocaleString()} of ${all}`;
      return `${all} ${total === 1 && !search.more ? "match" : "matches"}`;
    }
  }
}

/**
 * The match after or before `from`, a position in history, wrapping around.
 * Without `from` it is the first or the last match.
 */
export function nextMatch(
  matches: readonly HistoryMatch[],
  from: number | null,
  by: 1 | -1,
): HistoryMatch | null {
  const next =
    by === 1
      ? matches.find((match) => from === null || match.position > from)
      : matches.findLast((match) => from === null || match.position < from);
  return next ?? (by === 1 ? matches[0] : matches.at(-1)) ?? null;
}

/** Changes when a ref the history walks from moves, so a search reruns. */
export function historyTips(snapshot: RepositorySnapshot): string {
  return JSON.stringify([
    snapshot.head,
    snapshot.branches.map((branch) => [branch.reference, branch.oid]),
    snapshot.tags.map((tag) => [tag.reference, tag.oid]),
    snapshot.worktrees.map((worktree) => worktree.head),
  ]);
}
