import { afterEach, describe, expect, it, vi } from "vitest";
import { singleCommit } from "./domain/comparison";
import {
  localRefSchema,
  oidSchema,
  problemFrom,
  refSchema,
  rootSchema,
} from "./domain/repository";
import type { Head } from "./domain/repository";

const invoke = vi.fn();
const fetch = vi.fn();
const root = rootSchema.parse("/work/l1-demo");
const oid = oidSchema.parse("a".repeat(40));
const stats = [{ oid, added: 4, deleted: 2 }];

async function load(native: boolean) {
  vi.resetModules();
  vi.doMock("@tauri-apps/api/core", () => ({ isTauri: () => native, invoke }));
  vi.stubGlobal("fetch", fetch);
  return import("./repositories");
}

function reply(status: number, body: unknown) {
  fetch.mockResolvedValueOnce(new Response(JSON.stringify(body), { status }));
}

afterEach(() => {
  invoke.mockReset();
  fetch.mockReset();
  vi.unstubAllGlobals();
});

describe("native transport", () => {
  it("sends one repository_run request and returns the matching data", async () => {
    const { lineStats } = await load(true);
    invoke.mockResolvedValueOnce({ op: "lineStats", data: stats });
    expect(await lineStats(root, [oid])).toEqual(stats);
    expect(invoke).toHaveBeenCalledWith("repository_run", {
      request: { op: "lineStats", path: root, oids: [oid] },
    });
  });

  it("rejects an answer for another operation", async () => {
    const { lineStats } = await load(true);
    invoke.mockResolvedValueOnce({
      op: "refs",
      data: {
        root,
        name: "l1-demo",
        head: { kind: "detached", oid },
        branches: [],
        tags: [],
        stashes: [],
        submodules: [],
      },
    });
    await expect(lineStats(root, [oid])).rejects.toThrow(
      "L1 Git's core answered refs to a lineStats request.",
    );
  });

  it("rejects malformed data", async () => {
    const { lineStats } = await load(true);
    invoke.mockResolvedValueOnce({
      op: "lineStats",
      data: [{ oid: "HEAD", added: 4, deleted: 2 }],
    });
    await expect(lineStats(root, [oid])).rejects.toMatchObject({
      issues: [
        {
          path: ["data", 0, "oid"],
          message:
            "Invalid string: must match pattern /^(?:[a-f0-9]{40}|[a-f0-9]{64})$/",
        },
      ],
    });
  });
});

describe("bridge transport", () => {
  it("posts to /api/run and reads the flat success body", async () => {
    const { lineStats } = await load(false);
    reply(200, { ok: true, op: "lineStats", data: stats });
    expect(await lineStats(root, [oid])).toEqual(stats);
    expect(fetch).toHaveBeenCalledWith("/api/run", {
      method: "POST",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify({ op: "lineStats", path: root, oids: [oid] }),
    });
  });

  it("throws the repository error from a failure body", async () => {
    const { refs } = await load(false);
    const error = {
      kind: "bareRepository",
      message: "Bare repositories are not supported yet.",
    };
    reply(200, { ok: false, error });
    await expect(refs(root)).rejects.toEqual(error);
  });

  it("throws a timed-out read as a repository error", async () => {
    const { commitDetail } = await load(false);
    const error = {
      kind: "timedOut",
      message:
        "Reading this commit took longer than 20 s, so L1 Git stopped Git. Retry. If it happens again, check for a slow disk or a Git filter that does not finish.",
    };
    reply(200, { ok: false, error });
    await expect(commitDetail(root, singleCommit(oid))).rejects.toEqual(error);
  });

  it("keeps the core's message for a staleView reason it does not know", async () => {
    const { commitDetail } = await load(false);
    const message = "HEAD went somewhere new. Refresh and try again.";
    reply(200, {
      ok: false,
      error: { kind: "staleView", reason: "headWandered", message },
    });
    const failure = commitDetail(root, singleCommit(oid)).catch(problemFrom);
    await expect(failure).resolves.toEqual({
      kind: "staleView",
      reason: "unknown",
      message,
    });
  });

  it("rejects a staleView that carries a field its reason does not define", async () => {
    const { commitDetail } = await load(false);
    for (const error of [
      { reason: "pathChanged", paths: ["f"] },
      { reason: "pathNotChosen", paths: ["f"], path: "f" },
    ]) {
      reply(200, {
        ok: false,
        error: { kind: "staleView", message: "Refresh.", ...error },
      });
      await expect(
        commitDetail(root, singleCommit(oid)),
      ).rejects.toHaveProperty("issues");
    }
  });

  it("names the bridge's reason for a 400", async () => {
    const { commitDetail } = await load(false);
    reply(400, { error: "missing field `comparison`" });
    await expect(commitDetail(root, singleCommit(oid))).rejects.toThrow(
      "The development bridge rejected the request. missing field `comparison`",
    );
  });

  it("points at pnpm dev for other refusals", async () => {
    const { refs } = await load(false);
    reply(404, { error: "Unknown route." });
    await expect(refs(root)).rejects.toThrow(
      "The development bridge rejected the request. Check that pnpm dev is running on this port.",
    );
  });

  it("points at pnpm dev for a JSON 400 without an error field", async () => {
    const { refs } = await load(false);
    reply(400, { message: "nope" });
    await expect(refs(root)).rejects.toThrow(
      "The development bridge rejected the request. Check that pnpm dev is running on this port.",
    );
  });

  it("points at pnpm dev for a 400 that did not come from the bridge", async () => {
    const { refs } = await load(false);
    fetch.mockResolvedValueOnce(
      new Response("<html>Bad Request</html>", { status: 400 }),
    );
    await expect(refs(root)).rejects.toThrow(
      "The development bridge rejected the request. Check that pnpm dev is running on this port.",
    );
  });
});

it("sends the prepared push intent unchanged and validates strict push outcomes", async () => {
  const { pushIntentSchema } = await import("./domain/push");
  const intent = pushIntentSchema.parse({
    purpose: "upstream",
    branch: "refs/heads/main",
    source: oid,
    remote: "origin",
    destination: "refs/heads/reviewed",
    endpoint: "Local or unrecognized remote",
    tracksEndpoint: true,
    mode: { kind: "fastForward" },
    fingerprint: "b".repeat(40),
  });
  const { preparePush, push } = await load(true);
  invoke.mockResolvedValueOnce({
    op: "preparePush",
    data: { kind: "ready", intent },
  });
  expect(await preparePush(root)).toEqual({ kind: "ready", intent });
  const report = {
    outcome: { kind: "pushed" },
    refresh: { kind: "failed", message: "Refresh needed." },
  };
  invoke.mockResolvedValueOnce({ op: "push", data: report });
  expect(await push(root, intent)).toEqual(report);
  expect(invoke).toHaveBeenLastCalledWith("repository_run", {
    request: { op: "push", path: root, intent },
  });
  invoke.mockResolvedValueOnce({
    op: "push",
    data: { ...report, outcome: { kind: "pushed", message: "unexpected" } },
  });
  await expect(push(root, intent)).rejects.toHaveProperty("issues");
});

it.each([true, false])(
  "shares publication options, preparation, and confirmed tracking outcomes across native=%s",
  async (native) => {
    const { publishOptions, preparePublish, push } = await load(native);
    const { publishChoiceSchema, pushIntentSchema } =
      await import("./domain/push");
    const choice = publishChoiceSchema.parse({
      remote: "origin",
      destination: "refs/heads/release",
    });
    const intent = pushIntentSchema.parse({
      purpose: "publish",
      branch: "refs/heads/topic",
      source: oid,
      ...choice,
      endpoint: "/remote.git",
      tracksEndpoint: true,
      mode: { kind: "fastForward" },
      fingerprint: "b".repeat(40),
    });
    const options = {
      kind: "available",
      branch: intent.branch,
      source: oid,
      remotes: [
        {
          name: "origin",
          availability: { kind: "eligible", endpoint: intent.endpoint },
        },
      ],
    };
    const reply = (op: string, data: unknown) => {
      if (native) invoke.mockResolvedValueOnce({ op, data });
      else fetch.mockResolvedValueOnce(Response.json({ ok: true, op, data }));
    };
    reply("publishOptions", options);
    expect(await publishOptions(root)).toEqual(options);
    reply("preparePublish", { kind: "ready", intent });
    expect(await preparePublish(root, choice)).toEqual({
      kind: "ready",
      intent,
    });
    const report = {
      outcome: { kind: "published", tracking: { kind: "set" } },
      refresh: { kind: "failed", message: "Refresh failed." },
    };
    reply("push", report);
    expect(await push(root, intent)).toEqual(report);
    if (native)
      expect(invoke).toHaveBeenLastCalledWith("repository_run", {
        request: { op: "push", path: root, intent },
      });
    else
      expect(JSON.parse(fetch.mock.calls.at(-1)?.[1]?.body ?? "")).toEqual({
        op: "push",
        path: root,
        intent,
      });
  },
);

it.each([true, false])(
  "adds a remote over native=%s and parses saved refresh failure",
  async (native) => {
    const { addRemote } = await load(native);
    const remote = { name: "origin", url: "../endpoint" };
    const report = {
      name: "origin",
      refresh: { kind: "failed", message: "Added. Reload remotes." },
    };
    if (native) invoke.mockResolvedValueOnce({ op: "addRemote", data: report });
    else
      fetch.mockResolvedValueOnce(
        Response.json({ ok: true, op: "addRemote", data: report }),
      );
    expect(await addRemote(root, remote)).toEqual(report);
    if (native)
      expect(invoke).toHaveBeenLastCalledWith("repository_run", {
        request: { op: "addRemote", path: root, remote },
      });
    else
      expect(JSON.parse(fetch.mock.calls.at(-1)?.[1]?.body ?? "")).toEqual({
        op: "addRemote",
        path: root,
        remote,
      });
    if (native)
      invoke.mockResolvedValueOnce({
        op: "addRemote",
        data: { ...report, url: remote.url },
      });
    else
      fetch.mockResolvedValueOnce(
        Response.json({
          ok: true,
          op: "addRemote",
          data: { ...report, url: remote.url },
        }),
      );
    await expect(addRemote(root, remote)).rejects.toHaveProperty("issues");
  },
);

it.each([true, false])(
  "sends replayAbort through native=%s transport and validates its answer",
  async (native) => {
    const api = await load(native);
    const of = { kind: "revert" as const, commit: oid };
    const head = {
      kind: "attached" as const,
      reference: "refs/heads/main",
      oid,
    } as Head;
    const answered = { op: "replayAbort", data: { kind: "idle" } };
    if (native) invoke.mockResolvedValueOnce(answered);
    else reply(200, { ok: true, ...answered });
    expect(await api.replayAbort(root, of, head)).toEqual({ kind: "idle" });
    const sent = native
      ? (invoke.mock.calls[0]?.[1] as { request: unknown }).request
      : (JSON.parse(
          (fetch.mock.calls[0]?.[1] as { body: string }).body,
        ) as unknown);
    expect(sent).toEqual({ op: "replayAbort", path: root, of, head });
    const invalid = { op: "replayAbort", data: { kind: "idle", force: true } };
    if (native) invoke.mockResolvedValueOnce(invalid);
    else reply(200, { ok: true, ...invalid });
    await expect(api.replayAbort(root, of, head)).rejects.toThrow();
  },
);

it.each([true, false])(
  "validates merge state through native=%s transport",
  async (native) => {
    const api = await load(native);
    const data = {
      kind: "attention",
      reason: "recoveryRequired",
      session: null,
      message: "Resolve the foreign operation with Git.",
    };
    if (native) invoke.mockResolvedValueOnce({ op: "mergeState", data });
    else reply(200, { ok: true, op: "mergeState", data });
    expect(await api.mergeState(root)).toEqual(data);
    const invalid = { op: "mergeState", data: { ...data, force: true } };
    if (native) invoke.mockResolvedValueOnce(invalid);
    else reply(200, { ok: true, ...invalid });
    await expect(api.mergeState(root)).rejects.toThrow();
  },
);

it.each([true, false])(
  "sends conflictSummary and operationProbe through native=%s transport and validates the answers",
  async (native) => {
    const api = await load(native);
    const answer = (op: string, data: unknown) => {
      if (native) invoke.mockResolvedValueOnce({ op, data });
      else reply(200, { ok: true, op, data });
    };
    const summary = [
      { kind: "text", path: "a.txt", conflicts: 2 },
      {
        kind: "wholeFile",
        path: "b.txt",
        version: "e".repeat(40),
        shape: "deletedByThem",
        current: { mode: "100644", size: 5 },
        incoming: null,
        disk: "edited",
      },
      { kind: "external", path: "c", reason: "specialFile" },
    ];
    answer("conflictSummary", summary);
    expect(await api.conflictSummary(root)).toEqual(summary);
    const probe = { kind: "external", operations: ["rebase"] };
    answer("operationProbe", probe);
    expect(await api.operationProbe(root)).toEqual(probe);
    const sent = (call: number) =>
      native
        ? (invoke.mock.calls[call]?.[1] as { request: unknown }).request
        : (JSON.parse(
            (fetch.mock.calls[call]?.[1] as { body: string }).body,
          ) as unknown);
    expect([sent(0), sent(1)]).toEqual([
      { op: "conflictSummary", path: root },
      { op: "operationProbe", path: root },
    ]);
    answer("conflictSummary", [{ ...summary[0], conflicts: -1 }]);
    await expect(api.conflictSummary(root)).rejects.toThrow();
    answer("operationProbe", { kind: "merge" });
    await expect(api.operationProbe(root)).rejects.toThrow();
  },
);

it("sends a range's reads and its fetch and validates their answers", async () => {
  const { fetchCommits, filePatch, rangeFiles, rangePatches, sinceReview } =
    await load(true);
  const head = oidSchema.parse("b".repeat(40));
  const sent = () =>
    (invoke.mock.lastCall?.[1] as { request: unknown }).request;
  const file = {
    path: "lib/b.ts",
    status: "R",
    from: "src/b.ts",
    similarity: 94,
    added: 3,
    deleted: 1,
    oldBlob: oid,
    newBlob: head,
    oldMode: "100644",
    newMode: "100644",
    submodule: false,
  };
  const ready = {
    kind: "ready",
    mergeBase: oid,
    files: [
      file,
      {
        ...file,
        path: "logo.png",
        status: "A",
        from: null,
        similarity: null,
        added: null,
        deleted: null,
        oldBlob: null,
        oldMode: null,
      },
    ],
    contentMissing: false,
    shallow: false,
  };
  for (const data of [
    ready,
    { kind: "treesMissing" },
    { kind: "missing", oids: [head] },
    { kind: "unrelated", shallow: true },
  ]) {
    invoke.mockResolvedValueOnce({ op: "rangeFiles", data });
    expect(await rangeFiles(root, oid, head)).toEqual(data);
  }
  expect(sent()).toEqual({ op: "rangeFiles", path: root, base: oid, head });
  invoke.mockResolvedValueOnce({
    op: "rangeFiles",
    data: { ...ready, files: [{ ...file, status: "C" }] },
  });
  await expect(rangeFiles(root, oid, head)).rejects.toHaveProperty("issues");

  const patch = { kind: "text", patch: "", lossy: false };
  const patches = [
    { path: "lib/b.ts", patch },
    { path: "logo.png", patch: null },
  ];
  invoke.mockResolvedValueOnce({ op: "rangePatches", data: patches });
  expect(await rangePatches(root, oid, head)).toEqual(patches);
  expect(sent()).toEqual({
    op: "rangePatches",
    path: root,
    mergeBase: oid,
    head,
  });

  const reviewed = oidSchema.parse("c".repeat(40));
  const since = {
    kind: "ready",
    since: oid,
    fromBase: { kind: "leftOut" },
    reviewed: [file],
    files: [{ ...file, status: "M", from: null, similarity: null }],
    contentMissing: false,
  };
  for (const data of [
    since,
    { ...since, since: reviewed, fromBase: { kind: "none" } },
    { ...since, fromBase: { kind: "untold", why: "conflict" } },
    { kind: "treesMissing" },
    { kind: "missing", oids: [reviewed] },
    { kind: "unrelated", shallow: false },
  ]) {
    invoke.mockResolvedValueOnce({ op: "sinceReview", data });
    expect(await sinceReview(root, oid, reviewed, head)).toEqual(data);
  }
  expect(sent()).toEqual({
    op: "sinceReview",
    path: root,
    base: oid,
    reviewed,
    head,
  });
  invoke.mockResolvedValueOnce({
    op: "sinceReview",
    data: { ...since, fromBase: { kind: "untold", why: "busy" } },
  });
  await expect(sinceReview(root, oid, reviewed, head)).rejects.toHaveProperty(
    "issues",
  );

  invoke.mockResolvedValueOnce({ op: "filePatch", data: patch });
  const comparison = singleCommit(head);
  await filePatch(root, comparison, "lib/b.ts", "whole", "src/b.ts");
  expect(sent()).toEqual({
    op: "filePatch",
    path: root,
    comparison,
    file: "lib/b.ts",
    from: "src/b.ts",
    context: "whole",
  });

  const github = { host: "github.com", owner: "octo", repo: "app" };
  for (const data of [
    { kind: "done" },
    { kind: "noRemote" },
    { kind: "failed", failure: "auth", message: "Permission denied." },
  ]) {
    invoke.mockResolvedValueOnce({ op: "fetchCommits", data });
    expect(await fetchCommits(root, github, [oid, head])).toEqual(data);
  }
  expect(sent()).toEqual({
    op: "fetchCommits",
    path: root,
    github,
    oids: [oid, head],
  });
});

it("sends Try it locally's review, create, and remove and validates their answers", async () => {
  const { createWorktree, removeWorktree, worktreeReview } = await load(true);
  const source = {
    kind: "remote" as const,
    reference: refSchema.parse("refs/remotes/origin/feat/x"),
    oid,
  };
  const review = {
    folder: "/work/.worktrees/l1-demo-feat-x",
    branch: {
      kind: "new",
      reference: "refs/heads/feat/x",
      upstream: source.reference,
    },
  };
  invoke.mockResolvedValueOnce({ op: "worktreeReview", data: review });
  expect(await worktreeReview(root, source)).toEqual(review);
  const created = {
    root: review.folder,
    name: "l1-demo-feat-x",
    trouble: {
      kind: "afterHookFailed",
      message:
        "Git made the worktree l1-demo-feat-x, but the post-checkout hook failed.",
      output: "npm ERR!",
    },
  };
  invoke.mockResolvedValueOnce({ op: "createWorktree", data: created });
  expect(await createWorktree(root, source, "~/elsewhere")).toEqual(created);
  expect(invoke).toHaveBeenLastCalledWith("repository_run", {
    request: {
      op: "createWorktree",
      path: root,
      source,
      folder: "~/elsewhere",
    },
  });
  invoke.mockResolvedValueOnce({ op: "removeWorktree" });
  await removeWorktree(root, rootSchema.parse(review.folder));
  expect(invoke).toHaveBeenLastCalledWith("repository_run", {
    request: { op: "removeWorktree", path: root, worktree: review.folder },
  });
  await expect(
    createWorktree(root, { ...source, kind: "commit" } as never, "/x"),
  ).rejects.toHaveProperty("issues");
});

it("sends a pull request's copy requests and validates their answers", async () => {
  const { pullCheckout, removePullRequest, tryPullRequest, updatePullRequest } =
    await load(true);
  const pull = {
    github: { host: "github.com", owner: "octo", repo: "l1git" },
    number: 7,
  };
  const head = {
    reference: localRefSchema.parse("refs/heads/feat/x"),
    oid,
    from: { kind: "fork" as const, repository: pull.github, edits: false },
  };
  const plan = {
    folder: "/work/.worktrees/l1-demo-pr-7",
    pushes: { kind: "nowhere", why: "noEdits" },
  };
  const absent = { kind: "absent", branch: "refs/heads/pr/7", plan };
  const ready = {
    kind: "ready",
    branch: "refs/heads/pr/7",
    tip: oid,
    relation: { kind: "upToDate" },
    worktree: {
      root: plan.folder,
      name: "l1-demo-pr-7",
      main: false,
      changes: { kind: "clean" },
    },
  };
  const sent = () => invoke.mock.lastCall?.[1].request;
  invoke.mockResolvedValueOnce({ op: "pullCheckout", data: absent });
  expect(await pullCheckout(root, pull, head)).toEqual(absent);
  expect(sent()).toEqual({ op: "pullCheckout", path: root, pull, head });
  invoke.mockResolvedValueOnce({ op: "tryPullRequest", data: ready });
  expect(await tryPullRequest(root, pull, head, "~/pr")).toEqual(ready);
  expect(sent()).toEqual({
    op: "tryPullRequest",
    path: root,
    pull,
    head,
    folder: "~/pr",
  });
  invoke.mockResolvedValueOnce({ op: "updatePullRequest", data: ready });
  expect(await updatePullRequest(root, pull, head, oid, true)).toEqual(ready);
  expect(sent()).toEqual({
    op: "updatePullRequest",
    path: root,
    pull,
    head,
    seen: oid,
    replace: true,
  });
  invoke.mockResolvedValueOnce({ op: "removePullRequest", data: absent });
  expect(await removePullRequest(root, pull, head, oid)).toEqual(absent);
  expect(sent()).toEqual({
    op: "removePullRequest",
    path: root,
    pull,
    head,
    seen: oid,
  });
  await expect(
    pullCheckout(root, { ...pull, number: 0 }, head),
  ).rejects.toHaveProperty("issues");
  invoke.mockResolvedValueOnce({
    op: "pullCheckout",
    data: { ...ready, relation: { kind: "rewritten" } },
  });
  await expect(pullCheckout(root, pull, head)).rejects.toHaveProperty("issues");
});
