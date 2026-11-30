import { useEffect, useSyncExternalStore } from "react";
import * as repositories from "./repositories";
import {
  blockerReason,
  divergence,
  fetchFailureLabels,
  pullStep,
  readyAdvances,
  repositoryRank,
} from "./domain/overview";
import type {
  Advance,
  AdvanceOutcome,
  BranchRef,
  Divergence,
  FetchSummary,
  PullMode,
  PullStep,
  RepositoryOverview,
} from "./domain/overview";
import { probeOf } from "./domain/inProgress";
import type { MergeState, OperationProbe } from "./domain/merge";
import { problemFrom } from "./domain/repository";
import type { FullRef, Problem, RepositoryRoot } from "./domain/repository";
import type {
  PushIntent,
  PushOutcome,
  PushPreparation,
  PushResult,
} from "./domain/push";
import { shortBranch } from "./domain/refs";
import type { FetchInterval } from "./fetchSettings";

export type RootState =
  | { kind: "opening" }
  | { kind: "unavailable"; problem: Problem }
  | { kind: "open"; commonDir: RepositoryRoot };

type Activity =
  | { kind: "idle" }
  | { kind: "fetching" }
  | { kind: "pushing"; root: RepositoryRoot }
  | { kind: "updating"; branches: ReadonlySet<BranchRef> };

type FetchStatus =
  | { kind: "never" }
  | { kind: "fetched"; at: number; remotes: FetchSummary["remotes"] }
  | { kind: "failed"; at: number; problem: Problem };

export type RepositoryState = {
  commonDir: RepositoryRoot;
  roots: readonly RepositoryRoot[];
  overview: RepositoryOverview;
  activity: Activity;
  job: JobKind | null;
  fetch: FetchStatus;
  outcomes: ReadonlyMap<BranchRef, AdvanceOutcome>;
};

export type RootSync = {
  head: { name: string; divergence: Divergence } | null;
  branches: ReadonlyMap<string, Divergence>;
};

/** The pull steps that need the shell: a merge to review or a rebase to write. */
type PullHandOff = Extract<PullStep, { kind: "merge" | "rebase" }>;

type PullResult =
  | { kind: "fastForwarded"; branch: BranchRef; commits: number }
  | PullHandOff;

export type OverviewView = {
  pushByRoot: ReadonlyMap<RepositoryRoot, PushPreparation>;
  roots: ReadonlyMap<RepositoryRoot, RootState>;
  repositories: readonly RepositoryState[];
  syncByRoot: ReadonlyMap<RepositoryRoot, RootSync>;
  operations: ReadonlyMap<RepositoryRoot, OperationProbe>;
};

export type OverviewDeps = {
  overview: typeof repositories.overview;
  fastForward: typeof repositories.fastForward;
  preparePush: typeof repositories.preparePush;
  push: typeof repositories.push;
  operationProbe: typeof repositories.operationProbe;
  now: () => number;
  every: (run: () => void, ms: number) => () => void;
  visible: () => boolean;
  onVisibilityChange: (run: () => void) => () => void;
};

export type OverviewStore = {
  subscribe(listener: () => void): () => void;
  getSnapshot(): OverviewView;
  track(roots: readonly RepositoryRoot[]): void;
  /**
   * Fetches every repository, or only `commonDir`. Answers what the fetch of
   * `commonDir` found, else null, as it is when the fetch failed outright.
   */
  fetch(commonDir?: RepositoryRoot): Promise<FetchSummary | null>;
  /** Fetches only `branch`'s remote counterpart. A pending fetch of every remote covers it. */
  fetchBranch(
    commonDir: RepositoryRoot,
    branch: FullRef,
  ): Promise<FetchSummary | null>;
  /**
   * Fetches `branch`'s upstream, then fast-forwards it in `root`, a worktree of
   * `commonDir` that need not be tracked itself. Answers the fast-forward, or
   * the step left to the caller when the branch has diverged, else null.
   */
  pull(
    commonDir: RepositoryRoot,
    root: RepositoryRoot,
    branch: BranchRef,
    mode: PullMode,
  ): Promise<PullResult | null>;
  /** Fast-forwards every ready branch of `commonDir`, or only `branch`, and answers each outcome. */
  updateAll(
    commonDir: RepositoryRoot,
    branch?: BranchRef,
  ): Promise<readonly AdvanceOutcome[]>;
  setInterval(minutes: FetchInterval): void;
  onRefsChanged(listener: (roots: RepositoryRoot[]) => void): () => void;
  refreshLocal(commonDir: RepositoryRoot): Promise<void>;
  push(root: RepositoryRoot, intent: PushIntent): Promise<PushResult | null>;
  invalidatePush(commonDir: RepositoryRoot): void;
  /** Probes every tracked root, or only the roots of `commonDir`. */
  probe(commonDir?: RepositoryRoot): void;
  observe(root: RepositoryRoot, state: MergeState): void;
};

type Request =
  /** A null `branch` fetches every remote. */
  | { kind: "fetch"; branch: FullRef | null }
  | { kind: "fastForward"; advances: Map<BranchRef, Advance> }
  | {
      kind: "pull";
      root: RepositoryRoot;
      branch: BranchRef;
      mode: PullMode;
      report: (result: PullResult) => void;
    }
  | {
      kind: "push";
      root: RepositoryRoot;
      intent: PushIntent;
      owner: Extract<RootState, { kind: "open" }>;
      report: (result: PushResult) => void;
    };
/** What a fetch or fast-forward job found, shared by every caller it covered. */
type Settled = {
  fetched: FetchSummary | null;
  advanced: readonly AdvanceOutcome[];
};
const nothingSettled: Settled = { fetched: null, advanced: [] };
type Job = {
  request: Request;
  done: Promise<Settled>;
  finish: (settled: Settled) => void;
};
type JobKind = Request["kind"];
type Repository = Omit<RepositoryState, "commonDir" | "roots" | "job"> & {
  running: Job | null;
  queue: Job[];
};

const idle: Activity = { kind: "idle" };

/** Whether the fetch reached every remote it tried. */
export const reached = (
  summary: FetchSummary | null,
): summary is FetchSummary =>
  summary?.remotes.every(({ outcome }) => outcome.kind !== "failed") ?? false;

export function createOverviewStore(deps: OverviewDeps): OverviewStore {
  const listeners = new Set<() => void>();
  const refListeners = new Set<(roots: RepositoryRoot[]) => void>();
  let tracked: readonly RepositoryRoot[] = [];
  const roots = new Map<RepositoryRoot, RootState>();
  const repos = new Map<RepositoryRoot, Repository>();
  const pushes = new Map<RepositoryRoot, PushPreparation>();
  const preparations = new Map<RepositoryRoot, symbol>();
  const operations = new Map<RepositoryRoot, OperationProbe>();
  const probes = new Map<RepositoryRoot, symbol>();
  let intervalMinutes: FetchInterval = 0;
  let stopTimer: (() => void) | null = null;
  let missedTick = false;
  let view = buildView();
  deps.onVisibilityChange(() => {
    if (!missedTick || !deps.visible()) return;
    missedTick = false;
    void fetch();
  });

  function emit() {
    view = buildView();
    for (const listener of listeners) listener();
  }

  function rootsOf(commonDir: RepositoryRoot): RepositoryRoot[] {
    return tracked.filter((root) => {
      const state = roots.get(root);
      return state?.kind === "open" && state.commonDir === commonDir;
    });
  }

  function buildView(): OverviewView {
    const states: RepositoryState[] = [...repos].map(([commonDir, repo]) => ({
      commonDir,
      roots: rootsOf(commonDir),
      overview: repo.overview,
      activity: repo.activity,
      job: repo.running?.request.kind ?? null,
      fetch: repo.fetch,
      outcomes: repo.outcomes,
    }));
    const fetchFailed = ({ fetch }: RepositoryState) =>
      fetch.kind === "failed" ||
      (fetch.kind === "fetched" &&
        fetch.remotes.some(({ outcome }) => outcome.kind === "failed"));
    states.sort(
      (a, b) =>
        repositoryRank(a.overview, fetchFailed(a)) -
          repositoryRank(b.overview, fetchFailed(b)) ||
        a.overview.name.localeCompare(b.overview.name),
    );
    const syncByRoot = new Map<RepositoryRoot, RootSync>();
    for (const state of states) {
      const tracking = state.overview.branches.flatMap((branch) => {
        const sync = divergence(branch.state);
        return sync === null ? [] : [{ branch, divergence: sync }];
      });
      const branches = new Map<string, Divergence>(
        tracking.map((entry) => [entry.branch.reference, entry.divergence]),
      );
      for (const root of state.roots) {
        const head = tracking.find(
          ({ branch }) => branch.checkedOutAt === root,
        );
        syncByRoot.set(root, {
          head: head
            ? { name: head.branch.name, divergence: head.divergence }
            : null,
          branches,
        });
      }
    }
    return {
      roots: new Map(roots),
      repositories: states,
      syncByRoot,
      pushByRoot: new Map(pushes),
      operations: new Map(
        [...operations].filter(([root]) => roots.get(root)?.kind === "open"),
      ),
    };
  }

  function notifyRefsChanged(commonDir: RepositoryRoot) {
    const changed = rootsOf(commonDir);
    for (const listener of refListeners) listener(changed);
  }

  function invalidatePush(commonDir: RepositoryRoot) {
    for (const root of rootsOf(commonDir)) {
      preparations.set(root, Symbol());
      pushes.set(root, { kind: "loading" });
    }
  }

  async function prepareRoot(root: RepositoryRoot) {
    const owner = roots.get(root);
    if (owner?.kind !== "open") return;
    const generation = Symbol();
    preparations.set(root, generation);
    pushes.set(root, { kind: "loading" });
    emit();
    let availability: PushPreparation;
    try {
      availability = await deps.preparePush(root);
    } catch (error) {
      availability = { kind: "failed", message: problemFrom(error).message };
    }
    if (roots.get(root) !== owner || preparations.get(root) !== generation)
      return;
    pushes.set(root, availability);
    emit();
  }

  async function prepareRoots(
    commonDir: RepositoryRoot,
    except?: RepositoryRoot,
  ) {
    await Promise.all(
      rootsOf(commonDir)
        .filter((root) => root !== except)
        .map(prepareRoot),
    );
  }

  function settleOperation(root: RepositoryRoot, probe: OperationProbe | null) {
    const shown = operations.get(root);
    if (probe === null) operations.delete(root);
    else operations.set(root, probe);
    if (JSON.stringify(shown) !== JSON.stringify(probe ?? undefined)) emit();
  }

  async function probeRoot(root: RepositoryRoot) {
    const owner = roots.get(root);
    if (owner?.kind !== "open") return;
    const generation = Symbol();
    probes.set(root, generation);
    let probe: OperationProbe | null;
    try {
      probe = await deps.operationProbe(root);
    } catch {
      probe = null;
    }
    if (roots.get(root) !== owner || probes.get(root) !== generation) return;
    settleOperation(root, probe);
  }

  function probeRoots(commonDir?: RepositoryRoot) {
    for (const root of commonDir === undefined ? tracked : rootsOf(commonDir))
      void probeRoot(root);
  }

  async function open(root: RepositoryRoot) {
    const opening: RootState = { kind: "opening" };
    roots.set(root, opening);
    let overview: RepositoryOverview;
    try {
      overview = await deps.overview(root, "local");
    } catch (error) {
      if (roots.get(root) !== opening) return;
      roots.set(root, { kind: "unavailable", problem: problemFrom(error) });
      emit();
      return;
    }
    if (roots.get(root) !== opening) return;
    roots.set(root, { kind: "open", commonDir: overview.commonDir });
    void probeRoot(root);
    if (!repos.has(overview.commonDir)) {
      repos.set(overview.commonDir, {
        overview,
        activity: idle,
        fetch: { kind: "never" },
        outcomes: new Map(),
        running: null,
        queue: [],
      });
      void enqueue(overview.commonDir, { kind: "fetch", branch: null });
    } else {
      void prepareRoot(root);
    }
    emit();
  }

  function enqueue(
    commonDir: RepositoryRoot,
    request: Request,
  ): Promise<Settled> {
    const repo = repos.get(commonDir);
    if (!repo) return Promise.resolve(nothingSettled);
    const pending = [...(repo.running ? [repo.running] : []), ...repo.queue];
    if (request.kind === "fetch") {
      const covers = (job: Job) =>
        job.request.kind === "fetch" &&
        (job.request.branch === null || job.request.branch === request.branch);
      const joined = pending.find(covers);
      if (joined) return joined.done;
      const widened =
        request.branch === null &&
        repo.queue.find((job) => job.request.kind === "fetch");
      if (widened) {
        widened.request = request;
        return widened.done;
      }
    } else if (request.kind === "fastForward") {
      const queued = repo.queue.find(
        (job) => job.request.kind === "fastForward",
      );
      if (queued?.request.kind === "fastForward") {
        for (const [reference, advance] of request.advances)
          queued.request.advances.set(reference, advance);
        return queued.done;
      }
    }
    let finish: (settled: Settled) => void = () => {};
    const done = new Promise<Settled>((resolve) => (finish = resolve));
    repo.queue.push({ request, done, finish });
    void pump(commonDir, repo);
    return done;
  }

  async function pump(commonDir: RepositoryRoot, repo: Repository) {
    if (repo.running) return;
    const job = repo.queue.shift();
    if (!job) return;
    repo.running = job;
    let settled = nothingSettled;
    try {
      settled = await run(commonDir, repo, job.request);
    } finally {
      repo.running = null;
      repo.activity = idle;
      job.finish(settled);
      if (repos.get(commonDir) === repo) {
        probeRoots(commonDir);
        emit();
        void pump(commonDir, repo);
      }
    }
  }

  async function runPush(
    commonDir: RepositoryRoot,
    repo: Repository,
    request: Extract<Request, { kind: "push" }>,
  ) {
    const { root } = request;
    repo.activity = { kind: "pushing", root };
    const generation = preparations.get(root);
    emit();
    let outcome: PushOutcome;
    let refreshProblem: string | null = null;
    let availability: PushPreparation;
    try {
      const report = await deps.push(root, request.intent);
      outcome = report.outcome;
      if (report.refresh.kind === "refreshed") {
        repo.overview = report.refresh.overview;
        availability = report.refresh.availability;
      } else {
        refreshProblem = report.refresh.message;
        availability = { kind: "failed", message: refreshProblem };
      }
    } catch {
      outcome = {
        kind: "uncertain",
        message:
          "Could not receive the push result. Check the remote before retrying.",
      };
      availability = {
        kind: "failed",
        message: "Refresh to check the current push destination.",
      };
    }
    if (repos.get(commonDir) !== repo) return;
    if (pushes.has(root) && roots.get(root) === request.owner) {
      if (preparations.get(root) === generation) pushes.set(root, availability);
      request.report({ intent: request.intent, outcome, refreshProblem });
    }
    notifyRefsChanged(commonDir);
    await prepareRoots(commonDir, root);
  }

  async function run(
    commonDir: RepositoryRoot,
    repo: Repository,
    request: Request,
  ): Promise<Settled> {
    const root = request.kind === "push" ? request.root : rootsOf(commonDir)[0];
    if (root === undefined) return nothingSettled;
    if (request.kind === "push" && roots.get(root) !== request.owner)
      return nothingSettled;
    invalidatePush(commonDir);
    if (request.kind === "push") {
      await runPush(commonDir, repo, request);
      return nothingSettled;
    }
    let settled = nothingSettled;
    if (request.kind === "fetch") {
      const fetched = await fetchInto(commonDir, repo, root, request.branch);
      settled = { fetched, advanced: [] };
    } else if (request.kind === "fastForward") {
      const advances = [...request.advances.values()];
      settled = {
        fetched: null,
        advanced: await advance(commonDir, repo, root, advances),
      };
    } else if (
      reached(await fetchInto(commonDir, repo, root, request.branch)) &&
      repos.get(commonDir) === repo
    ) {
      const step = pullStep(
        repo.overview.branches.find(
          ({ reference }) => reference === request.branch,
        ),
        request.root,
        request.mode,
      );
      switch (step.kind) {
        case "nothing":
          break;
        case "fastForward": {
          const outcomes = await advance(commonDir, repo, root, [step.advance]);
          if (outcomes.some(({ kind }) => kind === "advanced"))
            request.report({
              kind: "fastForwarded",
              branch: request.branch,
              commits: step.commits,
            });
          break;
        }
        case "refuse":
          repo.outcomes = new Map([
            ...repo.outcomes,
            [
              request.branch,
              {
                kind: "skipped",
                reference: request.branch,
                reason: { kind: "failed", message: step.reason },
              },
            ],
          ]);
          break;
        case "merge":
        case "rebase":
          request.report(step);
          break;
        default: {
          const exhaustive: never = step;
          return exhaustive;
        }
      }
    }
    if (repos.get(commonDir) === repo) await prepareRoots(commonDir);
    return settled;
  }

  /** Null when the fetch failed before it reached a remote. */
  async function fetchInto(
    commonDir: RepositoryRoot,
    repo: Repository,
    root: RepositoryRoot,
    branch: FullRef | BranchRef | null,
  ): Promise<FetchSummary | null> {
    repo.activity = { kind: "fetching" };
    emit();
    try {
      const overview = await deps.overview(
        root,
        branch === null ? "remote" : { branch },
      );
      const remotes = overview.fetch?.remotes ?? [];
      const kept =
        branch !== null && repo.fetch.kind === "fetched"
          ? repo.fetch.remotes.filter(
              ({ remote }) => !remotes.some((each) => each.remote === remote),
            )
          : [];
      repo.overview = overview;
      repo.fetch = {
        kind: "fetched",
        at: deps.now(),
        remotes: [...kept, ...remotes],
      };
      repo.outcomes = new Map();
      if (overview.fetch?.changed && repos.get(commonDir) === repo)
        notifyRefsChanged(commonDir);
      return (
        overview.fetch ?? {
          changed: false,
          moved: 0,
          coalesced: false,
          remotes,
        }
      );
    } catch (error) {
      repo.fetch = {
        kind: "failed",
        at: deps.now(),
        problem: problemFrom(error),
      };
      return null;
    }
  }

  async function advance(
    commonDir: RepositoryRoot,
    repo: Repository,
    root: RepositoryRoot,
    advances: Advance[],
  ) {
    repo.activity = {
      kind: "updating",
      branches: new Set(advances.map(({ reference }) => reference)),
    };
    emit();
    let outcomes: AdvanceOutcome[];
    try {
      const report = await deps.fastForward(root, advances);
      repo.overview = report.overview;
      outcomes = report.outcomes;
    } catch (error) {
      const { message } = problemFrom(error);
      outcomes = advances.map(({ reference }) => ({
        kind: "skipped",
        reference,
        reason: { kind: "failed", message },
      }));
    }
    repo.outcomes = new Map([
      ...repo.outcomes,
      ...outcomes.map((outcome) => [outcome.reference, outcome] as const),
    ]);
    if (
      outcomes.some(({ kind }) => kind === "advanced") &&
      repos.get(commonDir) === repo
    )
      notifyRefsChanged(commonDir);
    return outcomes;
  }

  function fetch(commonDir?: RepositoryRoot): Promise<FetchSummary | null> {
    if (commonDir !== undefined)
      return enqueue(commonDir, { kind: "fetch", branch: null }).then(
        ({ fetched }) => fetched,
      );
    for (const [root, state] of roots)
      if (state.kind === "unavailable") void open(root);
    emit();
    return Promise.all(
      [...repos.keys()].map((dir) =>
        enqueue(dir, { kind: "fetch", branch: null }),
      ),
    ).then(() => null);
  }

  async function refreshLocal(commonDir: RepositoryRoot) {
    const root = rootsOf(commonDir)[0];
    const owner = repos.get(commonDir);
    if (root === undefined || !owner) return;
    invalidatePush(commonDir);
    emit();
    try {
      const overview = await deps.overview(root, "local");
      const repo = repos.get(commonDir);
      if (repo === owner) {
        repo.overview = overview;
        emit();
      }
    } finally {
      if (repos.get(commonDir) === owner) {
        notifyRefsChanged(commonDir);
        await prepareRoots(commonDir);
      }
    }
  }

  return {
    subscribe(listener) {
      listeners.add(listener);
      return () => listeners.delete(listener);
    },
    getSnapshot: () => view,
    track(next) {
      const changed =
        next.length !== tracked.length ||
        next.some((root, index) => tracked[index] !== root);
      if (!changed) return;
      tracked = [...next];
      for (const root of [...roots.keys()])
        if (!tracked.includes(root)) {
          roots.delete(root);
          pushes.delete(root);
          preparations.delete(root);
          operations.delete(root);
          probes.delete(root);
        }
      for (const commonDir of [...repos.keys()])
        if (rootsOf(commonDir).length === 0) repos.delete(commonDir);
      for (const root of tracked) if (!roots.has(root)) void open(root);
      emit();
    },
    fetch,
    fetchBranch: (commonDir, branch) =>
      enqueue(commonDir, { kind: "fetch", branch }).then(
        ({ fetched }) => fetched,
      ),
    invalidatePush(commonDir) {
      invalidatePush(commonDir);
      emit();
    },
    push(root, intent) {
      const owner = roots.get(root);
      if (owner?.kind !== "open") return Promise.resolve(null);
      let result: PushResult | null = null;
      return enqueue(owner.commonDir, {
        kind: "push",
        root,
        intent,
        owner,
        report: (pushed) => (result = pushed),
      }).then(() => result);
    },
    refreshLocal: (commonDir) => refreshLocal(commonDir).catch(() => {}),
    pull(commonDir, root, branch, mode) {
      let result: PullResult | null = null;
      return enqueue(commonDir, {
        kind: "pull",
        root,
        branch,
        mode,
        report: (pulled) => (result = pulled),
      }).then(() => result);
    },
    updateAll(commonDir, branch) {
      const repo = repos.get(commonDir);
      const advances = (repo ? readyAdvances(repo.overview) : []).filter(
        (advance) => branch === undefined || advance.reference === branch,
      );
      if (advances.length === 0) return Promise.resolve([]);
      const asked = new Set(advances.map(({ reference }) => reference));
      return enqueue(commonDir, {
        kind: "fastForward",
        advances: new Map(
          advances.map((advance) => [advance.reference, advance]),
        ),
      }).then(({ advanced }) =>
        advanced.filter(({ reference }) => asked.has(reference)),
      );
    },
    setInterval(minutes) {
      if (minutes === intervalMinutes) return;
      intervalMinutes = minutes;
      stopTimer?.();
      stopTimer = null;
      missedTick = false;
      if (minutes === 0) return;
      stopTimer = deps.every(() => {
        if (deps.visible()) void fetch();
        else missedTick = true;
      }, minutes * 60_000);
    },
    probe: (commonDir) => probeRoots(commonDir),
    observe(root, state) {
      if (roots.get(root)?.kind !== "open") return;
      const probe = probeOf(state, operations.get(root));
      if (probe.kind !== "external") probes.set(root, Symbol());
      settleOperation(root, probe);
    },
    onRefsChanged(listener) {
      refListeners.add(listener);
      return () => refListeners.delete(listener);
    },
  };
}

let singleton: OverviewStore | null = null;

/** @public Pin tests read it through the harness's dynamic module map. */
export function overviewStore(): OverviewStore {
  singleton ??= createOverviewStore({
    overview: repositories.overview,
    fastForward: repositories.fastForward,
    preparePush: repositories.preparePush,
    push: repositories.push,
    operationProbe: repositories.operationProbe,
    now: Date.now,
    every(run, ms) {
      const handle = window.setInterval(run, ms);
      return () => window.clearInterval(handle);
    },
    visible: () => document.visibilityState === "visible",
    onVisibilityChange(run) {
      document.addEventListener("visibilitychange", run);
      return () => document.removeEventListener("visibilitychange", run);
    },
  });
  return singleton;
}

export function useOverview(
  roots: readonly RepositoryRoot[],
  intervalMinutes: FetchInterval,
) {
  const store = overviewStore();
  useEffect(() => store.track(roots), [store, roots]);
  useEffect(() => store.setInterval(intervalMinutes), [store, intervalMinutes]);
  const view = useSyncExternalStore(store.subscribe, store.getSnapshot);
  return { view, store };
}

export function repositoryWarnings(
  repo: Pick<RepositoryState, "fetch" | "outcomes">,
): string[] {
  const fetch =
    repo.fetch.kind === "failed"
      ? [`Could not fetch. ${repo.fetch.problem.message}`]
      : repo.fetch.kind === "fetched"
        ? repo.fetch.remotes.flatMap(({ remote, outcome }) =>
            outcome.kind === "failed"
              ? [
                  `${remote}: ${fetchFailureLabels[outcome.failure]}. ${outcome.message}`,
                ]
              : [],
          )
        : [];
  const skipped = [...repo.outcomes.values()].flatMap((outcome) =>
    outcome.kind === "skipped"
      ? [
          `Did not fast-forward ${shortBranch(outcome.reference)}. ${skipText(outcome.reason)}`,
        ]
      : [],
  );
  return [...fetch, ...skipped];
}

function skipText(
  reason: Extract<AdvanceOutcome, { kind: "skipped" }>["reason"],
): string {
  switch (reason.kind) {
    case "changed":
      return "It moved since the last fetch. Fetch again.";
    case "notBehind":
      return "It is no longer behind its upstream. Fetch again.";
    case "dirty":
    case "inUse":
      return blockerReason(reason);
    case "failed":
      return reason.message;
    default: {
      const exhaustive: never = reason;
      return exhaustive;
    }
  }
}
