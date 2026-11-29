import { describe, expect, it } from "vitest";
import {
  branchRefSchema,
  fastForwardReportSchema,
  overviewSchema,
} from "./domain/overview";
import type {
  Advance,
  FastForwardReport,
  RepositoryOverview,
} from "./domain/overview";
import { oidSchema, refSchema, rootSchema } from "./domain/repository";
import type { RepositoryRoot } from "./domain/repository";
import type { OperationProbe } from "./domain/merge";
import { createOverviewStore, repositoryWarnings } from "./overview";
import type { OverviewDeps } from "./overview";

const a = "a".repeat(40);
const b = "b".repeat(40);
const c = "c".repeat(40);
const root = (path: string) => rootSchema.parse(path);
const ref = (name: string) => branchRefSchema.parse(`refs/heads/${name}`);

function behind(name: string, target: string, dirty: string | null = null) {
  return {
    reference: `refs/heads/${name}`,
    name,
    oid: a,
    role: name === "main" ? "default" : "other",
    checkedOutAt: null,
    state: {
      kind: "behind",
      upstream: `refs/remotes/origin/${name}`,
      target,
      behind: 1,
      blocker: dirty === null ? null : { kind: "dirty", worktree: dirty },
    },
  };
}

function upToDate(name: string) {
  return {
    reference: `refs/heads/${name}`,
    name,
    oid: a,
    role: name === "main" ? "default" : "other",
    checkedOutAt: null,
    state: { kind: "upToDate", upstream: `refs/remotes/origin/${name}` },
  };
}

function overview(
  path: string,
  commonDir: string,
  branches: unknown[],
  fetch: { changed: boolean; failed?: boolean } | null = null,
): RepositoryOverview {
  return overviewSchema.parse({
    root: path,
    commonDir,
    name: path.split("/").at(-1),
    remotes: [],
    branches,
    fetch:
      fetch === null
        ? null
        : {
            changed: fetch.changed,
            moved: fetch.changed ? 1 : 0,
            coalesced: false,
            remotes: [
              {
                remote: "origin",
                outcome: fetch.failed
                  ? {
                      kind: "failed",
                      failure: "network",
                      message: "Could not resolve host",
                    }
                  : { kind: "fetched" },
              },
            ],
          },
  });
}

type Call = {
  label: string;
  resolve: (value: RepositoryOverview | FastForwardReport) => void;
  reject: (error: unknown) => void;
};

function harness() {
  const pending: Call[] = [];
  const calls: string[] = [];
  const advances: Advance[][] = [];
  const timers: { ms: number; run: () => void; stopped: boolean }[] = [];
  let visible = true;
  let visibilityListener = () => {};
  let clock = 0;
  const probed: string[] = [];
  const probes = new Map<RepositoryRoot, OperationProbe | "fails">();
  const push = <T>(label: string) =>
    new Promise<T>((resolve, reject) => {
      calls.push(label);
      pending.push({
        label,
        resolve: resolve as Call["resolve"],
        reject,
      });
    });
  const deps: OverviewDeps = {
    preparePush: async () => ({ kind: "unavailable", reason: "noUpstream" }),
    push: async () => {
      throw new Error("Unexpected push");
    },
    overview: (path, mode) =>
      push(`${typeof mode === "string" ? mode : mode.branch} ${path}`),
    fastForward: (path, sent) => {
      advances.push(sent);
      return push(`fastForward ${path}`);
    },
    operationProbe: async (path) => {
      probed.push(path);
      const probe = probes.get(path) ?? { kind: "idle" };
      if (probe === "fails") throw new Error("Probe failed");
      return probe;
    },
    now: () => clock,
    every(run, ms) {
      const timer = { ms, run, stopped: false };
      timers.push(timer);
      return () => {
        timer.stopped = true;
      };
    },
    visible: () => visible,
    onVisibilityChange(run) {
      visibilityListener = run;
      return () => {};
    },
  };
  const store = createOverviewStore(deps);
  const flush = () => new Promise((resolve) => setTimeout(resolve, 0));
  return {
    store,
    calls,
    probed,
    probes,
    advances,
    timers,
    pendingLabels: () => pending.map(({ label }) => label),
    setClock(value: number) {
      clock = value;
    },
    setVisible(value: boolean) {
      visible = value;
      visibilityListener();
    },
    async answer(
      respond: (label: string) => RepositoryOverview | FastForwardReport,
    ) {
      while (pending.length > 0) {
        for (const call of pending.splice(0)) call.resolve(respond(call.label));
        await flush();
      }
    },
    async answerOne(value: RepositoryOverview | FastForwardReport) {
      const call = pending.shift();
      if (!call) throw new Error("No call is pending.");
      call.resolve(value);
      await flush();
    },
    async failOne(error: unknown) {
      const call = pending.shift();
      if (!call) throw new Error("No call is pending.");
      call.reject(error);
      await flush();
    },
  };
}

const app = root("/code/app");
const appWorktree = root("/code/app-develop");
const api = root("/code/api");

describe("overview store", () => {
  it("reads and fetches each repository once when tracked twice", async () => {
    const h = harness();
    h.store.track([app, api]);
    h.store.track([app, api]);
    await h.answer((label) =>
      label.endsWith(app)
        ? overview(app, "/code/app/.git", [upToDate("main")])
        : overview(api, "/code/api/.git", [upToDate("main")]),
    );
    expect(h.calls).toEqual([
      "local /code/app",
      "local /code/api",
      "remote /code/app",
      "remote /code/api",
    ]);
  });

  it("fetches two saved worktrees of one repository once", async () => {
    const h = harness();
    h.store.track([app, appWorktree]);
    await h.answer((label) =>
      overview(label.split(" ")[1]!, "/code/app/.git", [upToDate("main")]),
    );
    expect(h.calls).toEqual([
      "local /code/app",
      "local /code/app-develop",
      "remote /code/app",
    ]);
    expect(
      h.store.getSnapshot().repositories.map(({ commonDir, roots }) => ({
        commonDir,
        roots,
      })),
    ).toEqual([{ commonDir: "/code/app/.git", roots: [app, appWorktree] }]);
  });

  it("joins a running fetch and merges fast-forwards queued behind it", async () => {
    const h = harness();
    const dir = root("/code/app/.git");
    const mainBehind = overview(app, dir, [behind("main", b)]);
    const bothBehind = overview(app, dir, [
      behind("main", b),
      behind("feat", c),
    ]);
    h.store.track([app]);
    await h.answerOne(mainBehind);
    await h.answerOne(
      overview(app, dir, mainBehind.branches, { changed: false }),
    );
    void h.store.refreshLocal(dir);
    void h.store.fetch();
    void h.store.fetch(dir);
    void h.store.updateAll(dir);
    expect(h.pendingLabels()).toEqual(["local /code/app", "remote /code/app"]);
    await h.answerOne(bothBehind);
    void h.store.updateAll(dir);
    expect(h.pendingLabels()).toEqual(["remote /code/app"]);
    await h.answerOne(
      overview(app, dir, bothBehind.branches, { changed: false }),
    );
    expect(h.calls).toEqual([
      "local /code/app",
      "remote /code/app",
      "local /code/app",
      "remote /code/app",
      "fastForward /code/app",
    ]);
    expect(h.advances).toEqual([
      [
        { reference: "refs/heads/main", from: a, to: b },
        { reference: "refs/heads/feat", from: a, to: c },
      ],
    ]);
  });

  it("waits while hidden and catches up once visible", async () => {
    const h = harness();
    h.store.setInterval(15);
    h.store.track([app]);
    await h.answer(() =>
      overview(app, "/code/app/.git", [upToDate("main")], {
        changed: false,
      }),
    );
    expect(h.timers.map(({ ms }) => ms)).toEqual([900_000]);
    h.setVisible(false);
    h.timers[0]!.run();
    h.timers[0]!.run();
    expect(h.pendingLabels()).toEqual([]);
    h.setVisible(true);
    expect(h.pendingLabels()).toEqual(["remote /code/app"]);
    await h.answer(() =>
      overview(app, "/code/app/.git", [upToDate("main")], { changed: false }),
    );
    h.setVisible(true);
    expect(h.pendingLabels()).toEqual([]);
    h.timers[0]!.run();
    expect(h.pendingLabels()).toEqual(["remote /code/app"]);
  });

  it("installs no timer when the interval is off", () => {
    const h = harness();
    h.store.setInterval(0);
    expect(h.timers).toEqual([]);
    h.store.setInterval(5);
    h.store.setInterval(5);
    h.store.setInterval(0);
    expect(h.timers.map(({ ms, stopped }) => ({ ms, stopped }))).toEqual([
      { ms: 300_000, stopped: true },
    ]);
  });

  it("reports moved refs only after a changing fetch or an advanced branch", async () => {
    const h = harness();
    const dir = root("/code/app/.git");
    const changes: RepositoryRoot[][] = [];
    h.store.onRefsChanged((roots) => changes.push(roots));
    h.store.track([app, appWorktree]);
    await h.answer((label) =>
      label.startsWith("local")
        ? overview(label.split(" ")[1]!, dir, [behind("main", b)])
        : overview(app, dir, [behind("main", b)], { changed: false }),
    );
    expect(changes).toEqual([]);
    void h.store.fetch();
    await h.answerOne(
      overview(app, dir, [behind("main", c)], { changed: true }),
    );
    expect(changes).toEqual([[app, appWorktree]]);
    void h.store.updateAll(dir);
    await h.answerOne(
      fastForwardReportSchema.parse({
        outcomes: [
          {
            kind: "skipped",
            reference: "refs/heads/main",
            reason: { kind: "changed" },
          },
        ],
        overview: overview(app, dir, [behind("main", c)]),
      }),
    );
    expect(changes).toEqual([[app, appWorktree]]);
    void h.store.updateAll(dir);
    await h.answerOne(
      fastForwardReportSchema.parse({
        outcomes: [
          { kind: "advanced", reference: "refs/heads/main", from: a, to: c },
        ],
        overview: overview(app, dir, [upToDate("main")]),
      }),
    );
    expect(changes).toEqual([
      [app, appWorktree],
      [app, appWorktree],
    ]);
    expect(h.advances).toEqual([
      [{ reference: "refs/heads/main", from: a, to: c }],
      [{ reference: "refs/heads/main", from: a, to: c }],
    ]);
  });

  it("rereads local status after a write moves a ref and reports the move", async () => {
    const h = harness();
    const dir = root("/code/app/.git");
    const changes: RepositoryRoot[][] = [];
    h.store.onRefsChanged((roots) => changes.push(roots));
    h.store.track([app, appWorktree]);
    await h.answer((label) =>
      label.startsWith("local")
        ? overview(label.split(" ")[1]!, dir, [upToDate("main")])
        : overview(app, dir, [upToDate("main")], { changed: false }),
    );
    h.calls.length = 0;
    const refreshed = h.store.refreshLocal(dir);
    expect(h.calls).toEqual([`local ${app}`]);
    await h.answerOne(overview(app, dir, [behind("main", b)]));
    await refreshed;
    expect(changes).toEqual([[app, appWorktree]]);
    expect(
      h.store.getSnapshot().repositories[0]?.overview.branches[0]?.state.kind,
    ).toBe("behind");
    const failed = h.store.refreshLocal(dir);
    await h.failOne(new Error("gone"));
    await failed;
    expect(changes).toEqual([
      [app, appWorktree],
      [app, appWorktree],
    ]);
  });

  it("updates each repository with exactly its ready pairs", async () => {
    const h = harness();
    h.store.track([app, api]);
    await h.answer((label) => {
      const [mode, path] = label.split(" ");
      const branches =
        path === app
          ? [behind("main", b), behind("develop", c, "/code/app-develop")]
          : [behind("main", c), behind("feat", b), upToDate("old")];
      return overview(
        path!,
        `${path}/.git`,
        branches,
        mode === "remote" ? { changed: false } : null,
      );
    });
    void h.store.updateAll(root("/code/app/.git"));
    void h.store.updateAll(root("/code/api/.git"));
    expect(h.pendingLabels()).toEqual([
      "fastForward /code/app",
      "fastForward /code/api",
    ]);
    expect(h.advances).toEqual([
      [{ reference: "refs/heads/main", from: a, to: b }],
      [
        { reference: "refs/heads/main", from: a, to: c },
        { reference: "refs/heads/feat", from: a, to: b },
      ],
    ]);
  });

  it("updates one repository's ready pairs when scoped to it", async () => {
    const h = harness();
    h.store.track([app, api]);
    await h.answer((label) => {
      const [mode, path] = label.split(" ");
      return overview(
        path!,
        `${path}/.git`,
        [behind("main", path === app ? b : c)],
        mode === "remote" ? { changed: false } : null,
      );
    });
    void h.store.updateAll(root("/code/api/.git"));
    expect(h.pendingLabels()).toEqual(["fastForward /code/api"]);
    expect(h.advances).toEqual([
      [{ reference: "refs/heads/main", from: a, to: c }],
    ]);
  });

  it("fast-forwards only the named branch, and nothing when it is not ready", async () => {
    const h = harness();
    h.store.track([app]);
    await h.answer((label) => {
      const [mode, path] = label.split(" ");
      return overview(
        path!,
        `${path}/.git`,
        [behind("main", b), behind("develop", c), upToDate("old")],
        mode === "remote" ? { changed: false } : null,
      );
    });
    void h.store.updateAll(root("/code/app/.git"), ref("old"));
    expect(h.pendingLabels()).toEqual([]);
    void h.store.updateAll(root("/code/app/.git"), ref("develop"));
    expect(h.pendingLabels()).toEqual(["fastForward /code/app"]);
    expect(h.advances).toEqual([
      [{ reference: "refs/heads/develop", from: a, to: c }],
    ]);
  });

  it("sorts repositories by attention, then by name", async () => {
    const h = harness();
    const repos = {
      "/code/zeta": [behind("main", b)],
      "/code/beta": [upToDate("main")],
      "/code/alpha": [upToDate("main"), behind("feat", b)],
      "/code/gamma": [upToDate("main")],
      "/code/delta": [upToDate("main")],
    } as Record<string, unknown[]>;
    h.store.track(Object.keys(repos).map(root));
    h.setClock(60_000);
    await h.answer((label) => {
      const [mode, path] = label.split(" ");
      return overview(
        path!,
        `${path}/.git`,
        repos[path!]!,
        mode === "remote"
          ? { changed: false, failed: path === "/code/gamma" }
          : null,
      );
    });
    const view = h.store.getSnapshot();
    expect(view.repositories.map(({ overview }) => overview.name)).toEqual([
      "zeta",
      "gamma",
      "alpha",
      "beta",
      "delta",
    ]);
  });

  it("reports each worktree's checked-out branch and every tracking branch", async () => {
    const dir = "/code/app/.git";
    const branches = [
      {
        ...behind("main", b),
        checkedOutAt: app,
        state: { ...behind("main", b).state, behind: 2 },
      },
      {
        ...upToDate("feature"),
        checkedOutAt: appWorktree,
        state: {
          kind: "diverged",
          upstream: "refs/remotes/origin/feature",
          ahead: 1,
          behind: 3,
        },
      },
      { ...upToDate("scratch"), state: { kind: "untracked" } },
    ];
    const h = harness();
    h.store.track([app, appWorktree]);
    await h.answer((label) => overview(label.split(" ")[1]!, dir, branches));
    const main = {
      upstream: "refs/remotes/origin/main",
      ahead: 0,
      behind: 2,
    };
    const feature = {
      upstream: "refs/remotes/origin/feature",
      ahead: 1,
      behind: 3,
    };
    const tracking = new Map([
      ["refs/heads/main", main],
      ["refs/heads/feature", feature],
    ]);
    expect(h.store.getSnapshot().syncByRoot).toEqual(
      new Map([
        [app, { head: { name: "main", divergence: main }, branches: tracking }],
        [
          appWorktree,
          {
            head: { name: "feature", divergence: feature },
            branches: tracking,
          },
        ],
      ]),
    );
  });

  it("lets a fetch of every remote cover a branch fetch, not the reverse", async () => {
    const h = harness();
    const dir = root("/code/app/.git");
    const main = refSchema.parse("refs/heads/main");
    const feat = refSchema.parse("refs/remotes/origin/feat");
    const local = overview(app, dir, [upToDate("main")]);
    const fetched = overview(app, dir, [upToDate("main")], { changed: false });
    h.store.track([app]);
    await h.answerOne(local);
    void h.store.fetchBranch(dir, main);
    expect(h.pendingLabels()).toEqual(["remote /code/app"]);
    await h.answerOne(fetched);

    void h.store.fetchBranch(dir, main);
    void h.store.fetchBranch(dir, main);
    void h.store.fetchBranch(dir, feat);
    void h.store.fetch(dir);
    void h.store.fetchBranch(dir, feat);
    expect(h.pendingLabels()).toEqual(["refs/heads/main /code/app"]);
    await h.answer(() => fetched);
    expect(h.calls).toEqual([
      "local /code/app",
      "remote /code/app",
      "refs/heads/main /code/app",
      "remote /code/app",
    ]);
  });

  it("keeps other remotes' fetch failures after a branch fetch", async () => {
    const h = harness();
    const dir = root("/code/app/.git");
    const failed = { kind: "failed", failure: "network", message: "Offline." };
    const withRemotes = (remotes: unknown[]) =>
      overviewSchema.parse({
        ...overview(app, dir, [upToDate("main")], { changed: false }),
        fetch: { changed: false, moved: 0, coalesced: false, remotes },
      });
    h.store.track([app]);
    await h.answerOne(overview(app, dir, [upToDate("main")]));
    await h.answerOne(
      withRemotes([
        { remote: "origin", outcome: failed },
        { remote: "archive", outcome: failed },
      ]),
    );
    void h.store.fetchBranch(dir, refSchema.parse("refs/heads/main"));
    await h.answerOne(
      withRemotes([{ remote: "origin", outcome: { kind: "fetched" } }]),
    );
    expect(repositoryWarnings(h.store.getSnapshot().repositories[0]!)).toEqual([
      "archive: Network error. Offline.",
    ]);
  });

  describe("pull", () => {
    const dir = root("/code/app/.git");
    const main = ref("main");
    const at = (row: object) => ({ ...row, checkedOutAt: app });
    const diverged = at({
      ...upToDate("main"),
      state: {
        kind: "diverged",
        upstream: "refs/remotes/origin/main",
        ahead: 1,
        behind: 1,
      },
    });
    async function opened() {
      const h = harness();
      h.store.track([app]);
      await h.answerOne(overview(app, dir, [at(upToDate("main"))]));
      await h.answerOne(
        overview(app, dir, [at(upToDate("main"))], { changed: false }),
      );
      return h;
    }

    it("fetches the upstream, then fast-forwards before later jobs run", async () => {
      const h = await opened();
      const pulled = h.store.pull(dir, app, main, "ffOnly");
      void h.store.fetch(dir);
      expect(h.pendingLabels()).toEqual(["refs/heads/main /code/app"]);
      await h.answerOne(
        overview(app, dir, [at(behind("main", b))], { changed: true }),
      );
      expect(h.pendingLabels()).toEqual(["fastForward /code/app"]);
      await h.answerOne(
        fastForwardReportSchema.parse({
          outcomes: [
            { kind: "advanced", reference: "refs/heads/main", from: a, to: b },
          ],
          overview: overview(app, dir, [at(upToDate("main"))]),
        }),
      );
      await expect(pulled).resolves.toEqual({
        kind: "fastForwarded",
        branch: main,
        commits: 1,
      });
      expect(h.advances).toEqual([
        [{ reference: "refs/heads/main", from: a, to: b }],
      ]);
      expect(h.pendingLabels()).toEqual(["remote /code/app"]);
    });

    it("reports no fast-forward when the core skips the advance", async () => {
      const h = await opened();
      const pulled = h.store.pull(dir, app, main, "ffOnly");
      await h.answerOne(
        overview(app, dir, [at(behind("main", b))], { changed: true }),
      );
      await h.answerOne(
        fastForwardReportSchema.parse({
          outcomes: [
            {
              kind: "skipped",
              reference: "refs/heads/main",
              reason: { kind: "changed" },
            },
          ],
          overview: overview(app, dir, [at(behind("main", b))]),
        }),
      );
      await expect(pulled).resolves.toBeNull();
      expect(
        repositoryWarnings(h.store.getSnapshot().repositories[0]!),
      ).toEqual([
        "Did not fast-forward main. It moved since the last fetch. Fetch again.",
      ]);
    });

    it("leaves an up-to-date branch alone", async () => {
      const h = await opened();
      const pulled = h.store.pull(dir, app, main, "ffIfPossible");
      await h.answerOne(
        overview(app, dir, [at(upToDate("main"))], { changed: false }),
      );
      await expect(pulled).resolves.toBeNull();
      expect(h.pendingLabels()).toEqual([]);
      expect(
        repositoryWarnings(h.store.getSnapshot().repositories[0]!),
      ).toEqual([]);
    });

    it("hands a diverged branch to a merge review or a rebase unless fast-forward only", async () => {
      const h = await opened();
      const merging = h.store.pull(dir, app, main, "ffIfPossible");
      await h.answerOne(overview(app, dir, [diverged], { changed: true }));
      await expect(merging).resolves.toEqual({ kind: "merge" });

      const rebasing = h.store.pull(dir, app, main, "rebase");
      await h.answerOne(overview(app, dir, [diverged], { changed: false }));
      await expect(rebasing).resolves.toEqual({
        kind: "rebase",
        onto: "refs/remotes/origin/main",
      });

      const refusing = h.store.pull(dir, app, main, "ffOnly");
      await h.answerOne(overview(app, dir, [diverged], { changed: false }));
      await expect(refusing).resolves.toBeNull();
      expect(h.pendingLabels()).toEqual([]);
      expect(
        repositoryWarnings(h.store.getSnapshot().repositories[0]!),
      ).toEqual([
        "Did not fast-forward main. It has diverged from its upstream. Use Pull (Fast-forward if possible) to merge instead.",
      ]);
    });

    it("pulls in a linked worktree that is not tracked itself", async () => {
      const h = await opened();
      const linked = root("/code/app-linked");
      const pulled = h.store.pull(dir, linked, main, "ffOnly");
      await h.answerOne(
        overview(app, dir, [{ ...behind("main", b), checkedOutAt: linked }], {
          changed: true,
        }),
      );
      expect(h.pendingLabels()).toEqual(["fastForward /code/app"]);
      await h.answerOne(
        fastForwardReportSchema.parse({
          outcomes: [
            { kind: "advanced", reference: "refs/heads/main", from: a, to: b },
          ],
          overview: overview(app, dir, [
            { ...upToDate("main"), checkedOutAt: linked },
          ]),
        }),
      );
      await expect(pulled).resolves.toEqual({
        kind: "fastForwarded",
        branch: main,
        commits: 1,
      });
      expect(h.advances).toEqual([
        [{ reference: "refs/heads/main", from: a, to: b }],
      ]);
    });

    it("moves nothing when the fetch fails", async () => {
      const h = await opened();
      const pulled = h.store.pull(dir, app, main, "ffOnly");
      await h.answerOne(
        overview(app, dir, [at(behind("main", b))], {
          changed: false,
          failed: true,
        }),
      );
      await expect(pulled).resolves.toBeNull();
      expect(h.pendingLabels()).toEqual([]);
    });
  });

  it("keeps an unreadable root visible and retries it on Fetch", async () => {
    const h = harness();
    h.store.track([app]);
    await h.failOne({
      kind: "missingPath",
      message: "This folder no longer exists.",
    });
    expect(h.store.getSnapshot().roots.get(app)).toEqual({
      kind: "unavailable",
      problem: {
        kind: "missingPath",
        message: "This folder no longer exists.",
      },
    });
    void h.store.fetch();
    expect(h.pendingLabels()).toEqual(["local /code/app"]);
  });

  describe("operations", () => {
    const merging: OperationProbe = { kind: "merge", attention: false };
    const operations = (h: ReturnType<typeof harness>) =>
      Object.fromEntries(h.store.getSnapshot().operations);

    it("probes each root once it opens, never one that is unavailable", async () => {
      const h = harness();
      h.probes.set(api, merging);
      h.store.track([app, api]);
      await h.answerOne(overview(app, "/code/app/.git", [upToDate("main")]));
      await h.failOne({ kind: "missingPath", message: "Gone." });
      expect(h.probed).toEqual([app]);
      expect(operations(h)).toEqual({ [app]: { kind: "idle" } });
    });

    it("probes again after a fetch and on demand, and drops a root whose probe fails", async () => {
      const h = harness();
      const dir = root("/code/app/.git");
      h.store.track([app, api]);
      await h.answer((label) =>
        overview(
          label.split(" ")[1]!,
          label.endsWith(app) ? dir : "/code/api/.git",
          [upToDate("main")],
        ),
      );
      h.probed.length = 0;
      h.probes.set(app, merging);
      void h.store.fetch(dir);
      await h.answer(() => overview(app, dir, [upToDate("main")]));
      expect(h.probed, "a fetch probes its repository's roots").toEqual([app]);
      expect(operations(h)[app]).toEqual(merging);
      h.probes.set(app, "fails");
      h.probes.set(api, { kind: "replay", replay: "revert" });
      h.store.probe();
      await new Promise((resolve) => setTimeout(resolve, 0));
      expect(operations(h)).toEqual({
        [api]: { kind: "replay", replay: "revert" },
      });
    });

    it("probes only the roots of one repository when asked for its common dir", async () => {
      const h = harness();
      const dir = root("/code/app/.git");
      h.store.track([app, api]);
      await h.answer((label) =>
        overview(
          label.split(" ")[1]!,
          label.endsWith(app) ? dir : "/code/api/.git",
          [upToDate("main")],
        ),
      );
      await new Promise((resolve) => setTimeout(resolve, 0));
      h.probed.length = 0;
      h.store.probe(dir);
      expect(h.probed).toEqual([app]);
    });

    it("takes an observed merge state over a probe still in flight", async () => {
      const h = harness();
      h.store.track([app]);
      await h.answer(() => overview(app, "/code/app/.git", [upToDate("main")]));
      h.probes.set(app, merging);
      h.store.probe();
      h.store.observe(app, { kind: "idle" });
      await new Promise((resolve) => setTimeout(resolve, 0));
      expect(operations(h)[app]).toEqual({ kind: "idle" });
    });

    it("lets a probe in flight name an operation the merge state only calls external", async () => {
      const h = harness();
      h.store.track([app]);
      await h.answer(() => overview(app, "/code/app/.git", [upToDate("main")]));
      h.probes.set(app, { kind: "external", operations: ["rebase"] });
      h.store.probe();
      h.store.observe(app, {
        kind: "attention",
        session: null,
        reason: "externalOperation",
        message: "A rebase is in progress.",
      });
      expect(operations(h)[app]).toEqual({ kind: "external", operations: [] });
      await new Promise((resolve) => setTimeout(resolve, 0));
      expect(operations(h)[app]).toEqual({
        kind: "external",
        operations: ["rebase"],
      });
    });
  });
});

describe("repository warnings", () => {
  it("describes fetch failures and skipped fast-forwards", () => {
    expect(
      repositoryWarnings({
        fetch: {
          kind: "fetched",
          at: 0,
          remotes: [
            { remote: "origin", outcome: { kind: "fetched" } },
            {
              remote: "archive",
              outcome: {
                kind: "failed",
                failure: "network",
                message: "Could not resolve host.",
              },
            },
          ],
        },
        outcomes: new Map([
          [
            ref("main"),
            {
              kind: "advanced",
              reference: ref("main"),
              from: oidSchema.parse(a),
              to: oidSchema.parse(b),
            },
          ],
          [
            ref("develop"),
            {
              kind: "skipped",
              reference: ref("develop"),
              reason: { kind: "dirty", worktree: root("/code/app-develop") },
            },
          ],
        ]),
      }),
    ).toEqual([
      "archive: Network error. Could not resolve host.",
      "Did not fast-forward develop. Uncommitted changes in app-develop. Commit or stash first.",
    ]);
  });

  it("reports a fetch that failed outright", () => {
    expect(
      repositoryWarnings({
        fetch: {
          kind: "failed",
          at: 0,
          problem: { kind: "gitFailed", message: "Git exited with status 1." },
        },
        outcomes: new Map(),
      }),
    ).toEqual(["Could not fetch. Git exited with status 1."]);
  });
});
