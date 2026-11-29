import { listen } from "@tauri-apps/api/event";
import { z } from "zod";
import { rootSchema } from "./domain/repository";
import type { RepositoryRoot } from "./domain/repository";
import { native, send } from "./transport";
import type { Route } from "./transport";

/**
 * What Rust saw change on disk under one watched worktree root, after its
 * debounce. The webview never watches the disk; it names the roots to watch
 * and rereads when a change arrives. Focus stays the fallback, so a watch
 * that fails, or an event that never arrives, costs only freshness.
 */
const changeSchema = z.object({
  root: rootSchema,
  areas: z
    .array(z.enum(["files", "index", "refs", "operation", "worktrees"]))
    .nonempty(),
});
export type RepositoryChange = z.infer<typeof changeSchema>;

const watchRoute: Route = {
  command: "repository_watch",
  path: "/api/watch",
  error: z.unknown(),
};

let wanted: readonly RepositoryRoot[] | null = null;
let sending = false;

/**
 * Replaces the set of worktree roots Rust watches. Sends one set at a time,
 * so a newer set never arrives before an older one, and skips the sets a
 * newer one replaced while a send was out. A failure is dropped: a bridge or
 * shell without a watcher leaves focus as the only reread.
 */
export function watchRoots(roots: readonly RepositoryRoot[]) {
  wanted = roots;
  if (sending) return;
  sending = true;
  void (async () => {
    while (wanted !== null) {
      const next = wanted;
      wanted = null;
      await send(watchRoute, { roots: next }).catch(() => {});
    }
    sending = false;
  })();
}

const pollSchema = z.object({
  ok: z.literal(true),
  next: z.number().int().nonnegative(),
  changes: z.array(z.unknown()),
});

const RETRY_MS = 1_000;
const RETRY_LIMIT_MS = 30_000;

const pause = (ms: number, signal: AbortSignal) =>
  new Promise<void>((resolve) => {
    const timer = setTimeout(resolve, ms);
    signal.addEventListener(
      "abort",
      () => {
        clearTimeout(timer);
        resolve();
      },
      { once: true },
    );
  });

/** The dev bridge's long poll: each answer names the cursor for the next. */
async function poll(deliver: (value: unknown) => void, signal: AbortSignal) {
  // The first poll names no cursor, so a reloaded page starts from now.
  let after: number | null = null;
  let retry = 0;
  while (!signal.aborted) {
    try {
      const response: Response = await fetch("/api/changes", {
        method: "POST",
        headers: { "Content-Type": "application/json" },
        body: JSON.stringify(after === null ? {} : { after }),
        signal,
      });
      const answer = response.ok
        ? pollSchema.safeParse(await response.json())
        : null;
      if (answer?.success) {
        retry = 0;
        after = answer.data.next;
        answer.data.changes.forEach(deliver);
        continue;
      }
    } catch {
      // The bridge is down, restarting, or older than the watcher.
    }
    if (signal.aborted) return;
    retry = Math.min(RETRY_LIMIT_MS, retry === 0 ? RETRY_MS : retry * 2);
    await pause(retry, signal);
  }
}

/**
 * Calls `accept` with the changes that arrived in one task, so roots that
 * share a repository, as a commit's refs do, reach it together. A payload
 * that does not parse is dropped. Answers the unsubscribe.
 */
export function onRepositoryChanges(
  accept: (changes: readonly RepositoryChange[]) => void,
): () => void {
  let stopped = false;
  let batch: RepositoryChange[] = [];
  const deliver = (value: unknown) => {
    const parsed = changeSchema.safeParse(value);
    if (!parsed.success || stopped) return;
    batch.push(parsed.data);
    if (batch.length === 1)
      setTimeout(() => {
        const changes = batch;
        batch = [];
        if (!stopped) accept(changes);
      }, 0);
  };
  if (native) {
    let unlisten: (() => void) | null = null;
    listen<unknown>("l1git-repository-change", (event) =>
      deliver(event.payload),
    ).then(
      (stop) => {
        if (stopped) stop();
        else unlisten = stop;
      },
      () => {},
    );
    return () => {
      stopped = true;
      unlisten?.();
    };
  }
  const controller = new AbortController();
  void poll(deliver, controller.signal);
  return () => {
    stopped = true;
    controller.abort();
  };
}
