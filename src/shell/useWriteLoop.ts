import { useEffect, useEffectEvent } from "react";
import type { RepositoryRoot, RepositorySnapshot } from "../domain/repository";
import type { OverviewStore, OverviewView } from "../overview";
import { useWrites } from "../useWrites";
import type { WritesView } from "../useWrites";
import { onRepositoryChanges, watchRoots } from "../watch";
import type { RepositoryChange } from "../watch";
import { defineSlice } from "./actionSlices";
import type { ActionSlice } from "./actionSlices";
import type { OpenedRepository } from "./sync";
import type { ActiveWorktree } from "./useActiveWorktree";
import type { WorkspaceApi } from "./workspaceView";

/**
 * The one owner of "after a write, reread". In the shell, only this file calls
 * `refreshLocal` or `invalidatePush` and subscribes to `onRefsChanged`:
 *
 *   write starts   -> invalidatePush(commonDir)
 *   write ends     -> refreshLocal(commonDir) -> onRefsChanged
 *   onRefsChanged  -> rereadAll() when the active root changed
 *   ref-moving     -> reread.refs: refreshLocal + rereadOpenRepository
 *   outside writes -> rereadRefs(root): reread.refs for a write that skipped writes
 *   window focus   -> refreshRepository() + reloadRefs() + probe(), 1 s throttle
 *   merge state    -> observe(active root), so its sidebar pill follows at once
 *   outside change -> per repository Rust saw change on disk, dropped while
 *                     the document is hidden or a write runs in the open one:
 *     open, refs or worktrees -> rereadRefs, the outside-write path
 *     open, files or index    -> that worktree's status
 *     open, operation         -> refreshMerge() if active + probe(commonDir)
 *     other, refs or worktrees -> refreshLocal(commonDir)
 *     other, operation         -> probe(commonDir)
 *   watch set      -> catalog roots + the open repository's worktrees
 *
 * A ref-moving write and a window focus therefore request the snapshot more
 * than once; the refresh pins record the counts. Focus stays the fallback for
 * a watch that cannot start or a change it misses.
 */
export type WriteLoop = {
  writes: WritesView;
  /** Worktree statuses, undo history, and merge state; not the snapshot. */
  rereadChanges: () => void;
  /** refreshLocal for the open repository, then rereadAll. */
  refreshRepository: () => Promise<void>;
  rereadRefs: (root: RepositoryRoot) => void;
  actions: ActionSlice<"writing">;
};

export function useWriteLoop({
  app,
  snapshot,
  overview: { view, store },
  opened,
  active,
  reloadRefs,
}: {
  app: Pick<
    WorkspaceApi,
    | "rereadWorktree"
    | "rereadOpenRepository"
    | "refreshChanges"
    | "refresh"
    | "activeRoot"
    | "catalog"
  >;
  snapshot: Pick<RepositorySnapshot, "root" | "worktrees"> | null;
  overview: { view: OverviewView; store: OverviewStore };
  opened: OpenedRepository;
  active: Pick<ActiveWorktree, "root" | "refreshMerge" | "mergeState">;
  reloadRefs: () => void;
}): WriteLoop {
  const snapshotRoot = snapshot?.root ?? null;
  const rereadRefs = (worktree: RepositoryRoot, repository: RepositoryRoot) => {
    const state = view.roots.get(worktree) ?? view.roots.get(repository);
    if (state?.kind === "open") void store.refreshLocal(state.commonDir);
    return app.rereadOpenRepository(repository);
  };
  const writes = useWrites(
    snapshotRoot,
    {
      worktree: app.rereadWorktree,
      repository: app.rereadOpenRepository,
      refs: rereadRefs,
    },
    active.root,
  );
  const writeCommonDir = opened.repository?.commonDir;
  useEffect(() => {
    if (writes.running === null || writeCommonDir === undefined) return;
    store.invalidatePush(writeCommonDir);
    return () => {
      void store.refreshLocal(writeCommonDir);
    };
  }, [writes.running, writeCommonDir, store]);
  const rereadChanges = () => {
    app.refreshChanges();
    writes.rereadHistory();
    active.refreshMerge();
  };
  const rereadAll = () => {
    rereadChanges();
    return app.refresh();
  };
  const refreshRepository = () => {
    if (opened.repository) void store.refreshLocal(opened.repository.commonDir);
    return rereadAll();
  };
  const rereadOnFocus = useEffectEvent(() => {
    void refreshRepository();
    reloadRefs();
  });
  const rereadOnRefsChanged = useEffectEvent(rereadAll);
  const rereadOnChange = useEffectEvent(
    (changes: readonly RepositoryChange[]) => {
      if (document.hidden) return;
      const openCommonDir = opened.repository?.commonDir;
      const commonDirOf = (root: RepositoryRoot) => {
        const state = view.roots.get(root);
        return state?.kind === "open" ? state.commonDir : undefined;
      };
      const inOpen = ({ root }: RepositoryChange) =>
        snapshot !== null &&
        (root === snapshot.root ||
          snapshot.worktrees.some((worktree) => worktree.root === root) ||
          (openCommonDir !== undefined && commonDirOf(root) === openCommonDir));
      const touches = (
        { areas }: RepositoryChange,
        ...wanted: RepositoryChange["areas"]
      ) => areas.some((area) => wanted.includes(area));
      const open = changes.filter(inOpen);
      if (snapshot !== null && open.length > 0 && writes.running === null) {
        const moved = open.find((change) =>
          touches(change, "refs", "worktrees"),
        );
        // The refs reread ends in rereadAll, which reads every status.
        if (moved) void rereadRefs(moved.root, snapshot.root);
        else
          for (const change of open)
            if (touches(change, "files", "index"))
              void app.rereadWorktree(change.root);
        const operation = open.filter((change) => touches(change, "operation"));
        if (
          operation.some(({ root }) => root === active.root) &&
          !(moved && openCommonDir !== undefined)
        )
          active.refreshMerge();
        if (operation.length > 0 && openCommonDir !== undefined)
          store.probe(openCommonDir);
      }
      const others = new Map<RepositoryRoot, RepositoryChange[]>();
      for (const change of changes) {
        const commonDir = commonDirOf(change.root);
        if (commonDir === undefined || inOpen(change)) continue;
        others.set(commonDir, [...(others.get(commonDir) ?? []), change]);
      }
      for (const [commonDir, changed] of others) {
        if (changed.some((change) => touches(change, "refs", "worktrees")))
          void store.refreshLocal(commonDir);
        if (changed.some((change) => touches(change, "operation")))
          store.probe(commonDir);
      }
    },
  );
  useEffect(
    () => onRepositoryChanges((changes) => rereadOnChange(changes)),
    [],
  );
  const watched = [
    ...new Set([
      ...app.catalog.entries.map((entry) => entry.root),
      ...(snapshot?.worktrees.map((worktree) => worktree.root) ?? []),
    ]),
  ];
  const watchedKey = watched.join("\0");
  const watchSet = useEffectEvent(() => watchRoots(watched));
  useEffect(() => watchSet(), [watchedKey]);
  // Focus rereads what a watcher could not see, or saw while hidden.
  useEffect(() => {
    let last = 0;
    const reread = () => {
      if (document.hidden || performance.now() - last < 1000) return;
      last = performance.now();
      rereadOnFocus();
      store.probe();
    };
    window.addEventListener("focus", reread);
    document.addEventListener("visibilitychange", reread);
    return () => {
      window.removeEventListener("focus", reread);
      document.removeEventListener("visibilitychange", reread);
    };
  }, [store]);
  const { root: activeWorktree, mergeState } = active;
  useEffect(() => {
    if (activeWorktree !== null && mergeState !== null)
      store.observe(activeWorktree, mergeState);
  }, [store, activeWorktree, mergeState]);
  const { activeRoot } = app;
  useEffect(
    () =>
      store.onRefsChanged((roots) => {
        if (roots.some((root) => root === activeRoot))
          void rereadOnRefsChanged();
      }),
    [store, activeRoot],
  );
  return {
    writes,
    rereadChanges,
    refreshRepository,
    rereadRefs: (root) => void rereadRefs(root, root),
    actions: defineSlice({
      context: { writing: writes.running !== null },
      commands: {},
    }),
  };
}
