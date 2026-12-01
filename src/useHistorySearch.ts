import { useEffect, useState } from "react";
import * as repositories from "./repositories";
import { latestReader } from "./latestReader";
import type { HistoryMatches, RepositoryRoot } from "./domain/repository";
import type { HistorySearch } from "./domain/search";

type Key = {
  root: RepositoryRoot;
  query: string;
  /** `historyTips` when the search was wanted. */
  tips: string;
  /** Bumps to search again with nothing else changed. */
  attempt: number;
};

type Answer = { root: RepositoryRoot; query: string; search: HistorySearch };

const same = (left: Key, right: Key) =>
  left.root === right.root &&
  left.query === right.query &&
  left.tips === right.tips &&
  left.attempt === right.attempt;

/**
 * Searches the whole history of `root` for `query`, again whenever `tips`
 * changes or `again` is called. Keystrokes typed while a search runs wait
 * for it, and only the newest query is searched next. The last answer for the
 * same query stays while a new search runs.
 */
export function useHistorySearch(
  root: RepositoryRoot,
  query: string,
  tips: string,
): { search: HistorySearch; again: () => void } {
  const trimmed = query.trim();
  const [attempt, setAttempt] = useState(0);
  const [answer, setAnswer] = useState<Answer | null>(null);
  const [reader] = useState(() =>
    latestReader<Key, HistoryMatches>({
      read: (key) => repositories.searchHistory(key.root, key.query),
      deliver: (key, outcome) =>
        setAnswer({
          root: key.root,
          query: key.query,
          search: outcome.ok
            ? { kind: "found", ...outcome.value }
            : { kind: "failed" },
        }),
      same,
    }),
  );
  useEffect(() => {
    reader.want(
      trimmed === "" ? null : { root, query: trimmed, tips, attempt },
    );
    return () => reader.want(null);
  }, [reader, root, trimmed, tips, attempt]);
  const search: HistorySearch =
    trimmed === ""
      ? { kind: "idle" }
      : answer?.root === root && answer.query === trimmed
        ? answer.search
        : { kind: "searching" };
  return { search, again: () => setAttempt((count) => count + 1) };
}
