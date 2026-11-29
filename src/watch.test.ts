import { afterEach, describe, expect, it, vi } from "vitest";
import { rootSchema } from "./domain/repository";

const invoke = vi.fn();
const listen = vi.fn();
const fetch = vi.fn();
const root = rootSchema.parse("/work/l1-demo");
const linked = rootSchema.parse("/work/l1-demo-feature");

async function load(native: boolean) {
  vi.resetModules();
  vi.doMock("@tauri-apps/api/core", () => ({ isTauri: () => native, invoke }));
  vi.doMock("@tauri-apps/api/event", () => ({ listen }));
  vi.stubGlobal("fetch", fetch);
  return import("./watch");
}

const answer = (status: number, body: unknown) =>
  new Response(JSON.stringify(body), { status });

/** A fetch that stays open until the test answers it or its signal aborts. */
function heldFetch() {
  const calls: {
    body: unknown;
    answer: (response: Response) => void;
    aborted: () => boolean;
  }[] = [];
  fetch.mockImplementation(
    (_path: string, init: RequestInit) =>
      new Promise<Response>((resolve, reject) => {
        const signal = init.signal!;
        calls.push({
          body: JSON.parse(init.body as string),
          answer: resolve,
          aborted: () => signal.aborted,
        });
        signal.addEventListener("abort", () =>
          reject(new DOMException("aborted", "AbortError")),
        );
      }),
  );
  return calls;
}

const tick = () => new Promise((resolve) => setTimeout(resolve, 0));

afterEach(() => {
  invoke.mockReset();
  listen.mockReset();
  fetch.mockReset();
  vi.useRealTimers();
  vi.unstubAllGlobals();
});

describe("watch set", () => {
  it("posts the roots to /api/watch and drops a bridge that has no watcher", async () => {
    const { watchRoots } = await load(false);
    fetch.mockResolvedValueOnce(answer(404, "Not Found"));
    watchRoots([root, linked]);
    await tick();
    expect(fetch).toHaveBeenCalledWith("/api/watch", {
      method: "POST",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify({ roots: [root, linked] }),
    });
  });

  it("sends one set at a time and skips a set a newer one replaced", async () => {
    const { watchRoots } = await load(false);
    let first = (_: Response) => {};
    fetch.mockImplementationOnce(
      () => new Promise<Response>((resolve) => (first = resolve)),
    );
    fetch.mockResolvedValue(answer(200, { ok: true }));
    watchRoots([root]);
    watchRoots([root, linked]);
    watchRoots([linked]);
    await tick();
    expect(fetch).toHaveBeenCalledTimes(1);
    first(answer(200, { ok: true }));
    await tick();
    expect(
      fetch.mock.calls.map(([, init]) => (init as RequestInit).body),
    ).toEqual([
      JSON.stringify({ roots: [root] }),
      JSON.stringify({ roots: [linked] }),
    ]);
  });

  it("invokes repository_watch in the app and drops its failure", async () => {
    const { watchRoots } = await load(true);
    invoke.mockRejectedValueOnce("no watcher");
    watchRoots([root]);
    await tick();
    expect(invoke).toHaveBeenCalledWith("repository_watch", {
      request: { roots: [root] },
    });
  });
});

describe("changes in the browser", () => {
  it("long-polls /api/changes from the cursor each answer names, dropping what does not parse", async () => {
    const { onRepositoryChanges } = await load(false);
    const calls = heldFetch();
    const accepted: unknown[] = [];
    const stop = onRepositoryChanges((changes) => accepted.push(changes));
    await tick();
    expect(calls.map(({ body }) => body)).toEqual([{}]);
    calls[0]!.answer(
      answer(200, {
        ok: true,
        next: 3,
        changes: [
          { root, areas: ["refs"] },
          { root: linked, areas: [] },
          { root: "relative", areas: ["files"] },
          { root: linked, areas: ["files", "index"] },
        ],
      }),
    );
    await tick();
    await tick();
    expect(accepted).toEqual([
      [
        { root, areas: ["refs"] },
        { root: linked, areas: ["files", "index"] },
      ],
    ]);
    expect(calls.map(({ body }) => body)).toEqual([{}, { after: 3 }]);
    stop();
    expect(calls[1]!.aborted()).toBe(true);
    await tick();
    expect(calls).toHaveLength(2);
  });

  it("backs off while the bridge is down, then polls again", async () => {
    vi.useFakeTimers();
    const { onRepositoryChanges } = await load(false);
    fetch.mockRejectedValueOnce(new TypeError("Failed to fetch"));
    fetch.mockResolvedValueOnce(answer(404, "Not Found"));
    fetch.mockReturnValue(new Promise(() => {}));
    const stop = onRepositoryChanges(() => {});
    await vi.advanceTimersByTimeAsync(0);
    expect(fetch).toHaveBeenCalledTimes(1);
    await vi.advanceTimersByTimeAsync(999);
    expect(fetch).toHaveBeenCalledTimes(1);
    await vi.advanceTimersByTimeAsync(1);
    expect(fetch).toHaveBeenCalledTimes(2);
    await vi.advanceTimersByTimeAsync(1_999);
    expect(fetch).toHaveBeenCalledTimes(2);
    await vi.advanceTimersByTimeAsync(1);
    expect(fetch).toHaveBeenCalledTimes(3);
    stop();
  });

  it("stops polling once unsubscribed during a backoff", async () => {
    vi.useFakeTimers();
    const { onRepositoryChanges } = await load(false);
    fetch.mockRejectedValue(new TypeError("Failed to fetch"));
    const stop = onRepositoryChanges(() => {});
    await vi.advanceTimersByTimeAsync(0);
    stop();
    await vi.advanceTimersByTimeAsync(60_000);
    expect(fetch).toHaveBeenCalledTimes(1);
  });
});

describe("changes in the app", () => {
  it("listens for l1git-repository-change and unlistens on unsubscribe", async () => {
    const { onRepositoryChanges } = await load(true);
    const unlisten = vi.fn();
    let emit = (_: { payload: unknown }) => {};
    listen.mockImplementation(
      (_name: string, handler: (event: { payload: unknown }) => void) => {
        emit = handler;
        return Promise.resolve(unlisten);
      },
    );
    const accepted: unknown[] = [];
    const stop = onRepositoryChanges((changes) => accepted.push(changes));
    await tick();
    expect(listen).toHaveBeenCalledWith(
      "l1git-repository-change",
      expect.any(Function),
    );
    emit({ payload: { root, areas: ["operation"] } });
    emit({ payload: { root, areas: ["unknown"] } });
    emit({ payload: { root: linked, areas: ["worktrees"] } });
    await tick();
    expect(accepted).toEqual([
      [
        { root, areas: ["operation"] },
        { root: linked, areas: ["worktrees"] },
      ],
    ]);
    stop();
    expect(unlisten).toHaveBeenCalledTimes(1);
    expect(fetch).not.toHaveBeenCalled();
  });

  it("unlistens a listener that starts after the unsubscribe", async () => {
    const { onRepositoryChanges } = await load(true);
    const unlisten = vi.fn();
    listen.mockResolvedValue(unlisten);
    onRepositoryChanges(() => {})();
    await tick();
    expect(unlisten).toHaveBeenCalledTimes(1);
  });
});
