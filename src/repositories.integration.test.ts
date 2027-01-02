import { execFileSync, spawn, spawnSync } from "node:child_process";
import type { ChildProcess } from "node:child_process";
import { once } from "node:events";
import {
  chmodSync,
  copyFileSync,
  existsSync,
  mkdirSync,
  readdirSync,
  readFileSync,
  realpathSync,
  rmSync,
  statSync,
  symlinkSync,
  writeFileSync,
} from "node:fs";
import { createServer as createHttpServer } from "node:http";
import type { Server } from "node:http";
import { createServer } from "node:net";
import { join, resolve } from "node:path";
import { text } from "node:stream/consumers";
import { setTimeout } from "node:timers/promises";
import { afterAll, beforeAll, describe, expect, it, vi } from "vitest";
import { z } from "zod";
import {
  fastForwardReportSchema,
  overviewSchema,
  readyAdvances,
} from "./domain/overview";
import type { RepositoryOverview } from "./domain/overview";
import { pullRepository } from "./domain/openPull";
import {
  appliedSchema,
  conflictFileSchema,
  CONFLICT_TEXT_LIMIT,
  branchMergedSchema,
  blameSchema,
  detailSchema,
  fileHistorySchema,
  filePatchSchema,
  lineStatsSchema,
  newWorktreeSchema,
  refsSchema,
  repositoryErrorSchema,
  snapshotSchema,
  undoHistorySchema,
  worktreePatchSchema,
  worktreeReviewSchema,
  worktreeStatusSchema,
} from "./domain/repository";
import type { Oid, WorktreeStatus } from "./domain/repository";
import {
  commitsFetchSchema,
  rangeFilesSchema,
  rangePatchesSchema,
  sinceReviewSchema,
} from "./domain/range";
import {
  addRemoteReportSchema,
  publishOptionsSchema,
  pushAvailabilitySchema,
  pushReportSchema,
} from "./domain/push";
import {
  directoryListingSchema,
  newRepositorySchema,
} from "./domain/addRepository";
import {
  hostErrorSchema,
  hostRequestOps,
  hostResponseSchema,
} from "./domain/host";
import { pullCheckoutSchema } from "./domain/pullRequestCheckout";
import { createDrafts } from "./drafts";
import { buildGraph } from "./domain/graph";
import { historyRows } from "./domain/worktree";
import { HISTORY_PAGE } from "./domain/historyPaging";
import { createHostClient } from "./host";
import { requestOps } from "./repositoryWire";

const fixtureSchema = z.object({
  root: z.string(),
  repository: z.string(),
  remote: z.string(),
  unborn: z.string(),
  detached: z.string(),
  sync: z.object({
    repository: z.string(),
    remote: z.string(),
    colleague: z.string(),
    dirty: z.string(),
  }),
});
let fixture: z.infer<typeof fixtureSchema>;
let bridge: ChildProcess;
let endpoint: string;
const origin = "http://127.0.0.1:1422";
const answer = <T extends z.ZodType>(op: string, data: T) =>
  z.object({ ok: z.literal(true), op: z.literal(op), data });
const rejected = async (body: unknown) => {
  const response = await post(body);
  return {
    status: response.status,
    error: z.object({ error: z.string() }).parse(await response.json()).error,
  };
};
const single = (oid: string) => ({
  base: { kind: "firstParent" },
  target: { kind: "commit", oid },
});
const between = (base: string, target: string) => ({
  base: { kind: "commit", oid: base },
  target: { kind: "commit", oid: target },
});
const indexAt = (repository: string, path: string, stage = "0") => {
  const entry = execFileSync(
    "git",
    ["-C", repository, "ls-files", "--stage", "--", path],
    { encoding: "utf8" },
  )
    .split("\n")
    .map((line) => line.split(/\s/))
    .find((fields) => fields[2] === stage);
  return entry ? { mode: entry[0], oid: entry[1] } : null;
};
const snapshotEnvelope = answer("snapshot", snapshotSchema);
const refsEnvelope = answer("refs", refsSchema.strict());
const overviewEnvelope = answer("overview", overviewSchema);
const fastForwardEnvelope = answer("fastForward", fastForwardReportSchema);
const worktreeStatusEnvelope = answer(
  "worktreeStatus",
  worktreeStatusSchema,
).strict();
const worktreePatchEnvelope = answer(
  "worktreePatch",
  worktreePatchSchema,
).strict();

async function post(
  body: unknown,
  requestOrigin: string | null = origin,
  route = "/api/run",
) {
  return fetch(`${endpoint}${route}`, {
    method: "POST",
    headers: {
      "Content-Type": "application/json",
      ...(requestOrigin === null ? {} : { Origin: requestOrigin }),
    },
    body: JSON.stringify(body),
  });
}

async function startBridge(env: Record<string, string>) {
  const server = createServer();
  server.listen(0, "127.0.0.1");
  await once(server, "listening");
  const address = server.address();
  if (address === null || typeof address === "string")
    throw new Error("No bridge port available");
  const port = address.port;
  await new Promise<void>((resolve, reject) =>
    server.close((error) => (error ? reject(error) : resolve())),
  );
  const started = {
    endpoint: `http://127.0.0.1:${port}`,
    bridge: spawn("./target/debug/l1-git-dev-bridge", [], {
      env: {
        ...process.env,
        L1GIT_UNDO_DIR: join(fixture.root, "undo"),
        ...env,
        L1GIT_BRIDGE_PORT: String(port),
        L1GIT_DEV_PORT: "1422",
      },
      stdio: "ignore",
    }),
  };
  for (let attempt = 0; attempt < 50; attempt++) {
    try {
      await fetch(`${started.endpoint}/api/run`, { method: "POST" });
      return started;
    } catch {
      await setTimeout(50);
    }
  }
  throw new Error("The real development bridge did not start");
}

beforeAll(async () => {
  fixture = fixtureSchema.parse(
    JSON.parse(
      execFileSync(process.execPath, ["scripts/create-fixture.mjs"], {
        encoding: "utf8",
      }),
    ),
  );
  ({ bridge, endpoint } = await startBridge({}));
}, 20_000);

afterAll(async () => {
  if (bridge && bridge.exitCode === null) {
    bridge.kill();
    await once(bridge, "exit");
  }
  if (fixture) rmSync(fixture.root, { recursive: true, force: true });
});

describe("real Rust transport contract", () => {
  it("parses a real repository with every branch's history and reads first-parent merge details", async () => {
    const response = await post({
      op: "snapshot",
      history: HISTORY_PAGE,
      path: fixture.repository,
    });
    const snapshot = snapshotEnvelope.parse(await response.json()).data;
    expect(snapshot.name).toBe("l1-demo");
    expect(snapshot.head.kind).toBe("attached");
    expect(
      snapshot.branches.filter((branch) => branch.kind === "local"),
    ).toHaveLength(3);
    expect(
      snapshot.branches.filter((branch) => branch.kind === "remote"),
    ).toHaveLength(3);
    expect(
      snapshot.branches.some((branch) => branch.name === "origin/HEAD"),
    ).toBe(false);
    const theme = snapshot.commits.find(
      (commit) => commit.subject === "feat(theme): add the L1 dark canvas",
    );
    expect(snapshot.tags).toEqual([
      {
        reference: "refs/tags/v0.1.0",
        name: "v0.1.0",
        oid: theme?.oid,
        object: expect.any(String),
        annotated: true,
      },
    ]);
    const squashed = snapshot.branches.find(
      (branch) => branch.reference === "refs/heads/feat/squashed",
    );
    const squash = snapshot.commits.find(
      (commit) => commit.subject === "feat(search): search loaded history (#2)",
    );
    expect(snapshot.squashes).toEqual([
      { tip: squashed?.oid, commit: squash?.oid },
    ]);
    expect(
      snapshot.worktrees.map(({ name, head, current }) => [
        name,
        head.kind,
        current,
      ]),
    ).toEqual([
      ["l1-demo", "attached", true],
      ["detached-worktree", "detached", false],
    ]);
    expect(
      snapshot.remotes.find((remote) => remote.name === "github")?.github,
    ).toEqual({ host: "github.com", owner: "l1-family", repo: "l1-git" });
    const remoteTip = snapshot.branches.find(
      (branch) =>
        branch.reference === "refs/remotes/origin/feat/remote-inspector",
    );
    const inspector = snapshot.commits.find(
      (commit) => commit.oid === remoteTip?.oid,
    );
    expect(inspector?.subject).toBe(
      "feat(inspector): show commit message and changed paths",
    );
    if (!inspector) throw new Error("Fixture remote commit is missing");
    const inspectorDetail = answer("commitDetail", detailSchema).parse(
      await (
        await post({
          op: "commitDetail",
          path: fixture.repository,
          comparison: single(inspector.oid),
        })
      ).json(),
    ).data;
    expect(inspectorDetail.files).toEqual([
      { path: "assets/icon.png", status: "A" },
      { path: "graph.ts", status: "D" },
      { path: "history.ts", status: "M" },
      { path: "inspector.ts", status: "A" },
      { path: "src/inspector/files/tree.ts", status: "A" },
      { path: "src/inspector/panel.ts", status: "A" },
    ]);
    const merge = snapshot.commits.find(
      (commit) => commit.parents.length === 2,
    );
    expect(merge?.subject).toBe("Merge branch feat/history");
    if (!merge) throw new Error("Fixture merge is missing");
    const detail = answer("commitDetail", detailSchema).parse(
      await (
        await post({
          op: "commitDetail",
          path: fixture.repository,
          comparison: single(merge.oid),
        })
      ).json(),
    ).data;
    expect(detail.base).toEqual({ kind: "firstParent" });
    expect(detail.files.map((file) => file.path)).toEqual([
      "graph.ts",
      "history.ts",
    ]);
  });

  it("compares two commits and a commit with a dirty worktree", async () => {
    const { commits } = snapshotEnvelope.parse(
      await (
        await post({
          op: "snapshot",
          history: HISTORY_PAGE,
          path: fixture.repository,
        })
      ).json(),
    ).data;
    const root = commits.find((commit) => commit.parents.length === 0);
    const merge = commits.find((commit) => commit.parents.length === 2);
    if (!root || !merge) throw new Error("Fixture commits are missing");
    const detail = async (comparison: unknown, path = fixture.repository) =>
      answer("commitDetail", detailSchema).parse(
        await (await post({ op: "commitDetail", path, comparison })).json(),
      ).data;
    const forward = await detail(between(root.oid, merge.oid));
    expect(forward.base).toMatchObject({
      kind: "commit",
      commit: { oid: root.oid },
    });
    expect(forward.target).toMatchObject({
      kind: "commit",
      commit: { oid: merge.oid },
    });
    expect(forward.files).toEqual([
      { path: "graph.ts", status: "A" },
      { path: "history.ts", status: "A" },
      { path: "theme.css", status: "A" },
    ]);
    expect((await detail(between(merge.oid, root.oid))).files).toEqual([
      { path: "graph.ts", status: "D" },
      { path: "history.ts", status: "D" },
      { path: "theme.css", status: "D" },
    ]);
    expect((await detail(between(merge.oid, merge.oid))).files).toEqual([]);
    const patch = answer("filePatch", filePatchSchema).parse(
      await (
        await post({
          op: "filePatch",
          path: fixture.repository,
          comparison: between(merge.oid, root.oid),
          file: "graph.ts",
        })
      ).json(),
    ).data;
    expect(patch.kind === "text" && patch.patch).toContain("deleted file mode");

    const sync = snapshotEnvelope.parse(
      await (
        await post({
          op: "snapshot",
          history: HISTORY_PAGE,
          path: fixture.sync.repository,
        })
      ).json(),
    ).data;
    const dirty = realpathSync(fixture.sync.dirty);
    const head = sync.worktrees.find(
      (worktree) => worktree.root === dirty,
    )?.head;
    if (head?.kind !== "attached") throw new Error("sync.dirty is missing");
    const working = await detail(
      {
        base: { kind: "commit", oid: head.oid },
        target: { kind: "worktree", root: dirty },
      },
      fixture.sync.repository,
    );
    expect(working.target).toMatchObject({ kind: "worktree", root: dirty });
    expect(working.files).toEqual([{ path: "README.md", status: "M" }]);
    expect(
      await rejected({
        op: "commitDetail",
        path: fixture.repository,
        comparison: { ...single(merge.oid), extra: 1 },
      }),
    ).toEqual({
      status: 400,
      error: expect.stringContaining("unknown field `extra`") as string,
    });
    expect(
      await rejected({
        op: "commitDetail",
        path: fixture.repository,
        comparison: {
          base: { kind: "firstParent", oid: root.oid },
          target: { kind: "commit", oid: merge.oid },
        },
      }),
    ).toEqual({
      status: 400,
      error: expect.stringContaining("unknown field `oid`") as string,
    });
  });

  it("reads text, binary, and root file patches and rejects unchanged paths", async () => {
    const { branches, commits } = snapshotEnvelope.parse(
      await (
        await post({
          op: "snapshot",
          history: HISTORY_PAGE,
          path: fixture.repository,
        })
      ).json(),
    ).data;
    const remoteTip = branches.find(
      (branch) =>
        branch.reference === "refs/remotes/origin/feat/remote-inspector",
    );
    const inspector = commits.find((commit) => commit.oid === remoteTip?.oid);
    const root = commits.find((commit) => commit.parents.length === 0);
    if (!inspector || !root) throw new Error("Fixture commits are missing");
    const patch = async (oid: string, file: string) =>
      (
        await post({
          op: "filePatch",
          path: fixture.repository,
          comparison: single(oid),
          file,
        })
      ).json();
    const success = answer("filePatch", filePatchSchema);
    expect(
      success.parse(await patch(inspector.oid, "history.ts")).data,
    ).toEqual({
      kind: "text",
      lossy: false,
      patch: [
        "diff --git a/history.ts b/history.ts",
        "index 86fb985..ee9ebd3 100644",
        "--- a/history.ts",
        "+++ b/history.ts",
        "@@ -1,3 +1,3 @@",
        " export const historyLimit = 200;",
        '-export const historyOrder = "topological";',
        '+export const historyOrder = "first parent";',
        " export const historyIncludesRemotes = true;",
        "",
      ].join("\n"),
    });
    expect(
      success.parse(await patch(inspector.oid, "assets/icon.png")).data,
    ).toEqual({ kind: "binary" });
    expect(success.parse(await patch(root.oid, "README.md")).data).toEqual({
      kind: "text",
      lossy: false,
      patch: [
        "diff --git a/README.md b/README.md",
        "new file mode 100644",
        "index 0000000..a82fc92",
        "--- /dev/null",
        "+++ b/README.md",
        "@@ -0,0 +1 @@",
        "+# L1 demo",
        "",
      ].join("\n"),
    });
    const failure = z.object({
      ok: z.literal(false),
      error: repositoryErrorSchema,
    });
    for (const file of ["README.md", "src", ":(glob)*"])
      expect(failure.parse(await patch(inspector.oid, file)).error.kind).toBe(
        "unchangedPath",
      );
  });

  it("reads a file's history and blame, and notices for binary and deleted files", async () => {
    const { branches, commits } = snapshotEnvelope.parse(
      await (
        await post({
          op: "snapshot",
          history: HISTORY_PAGE,
          path: fixture.repository,
        })
      ).json(),
    ).data;
    const inspector = commits.find(
      (commit) =>
        commit.oid ===
        branches.find(
          (branch) =>
            branch.reference === "refs/remotes/origin/feat/remote-inspector",
        )?.oid,
    );
    const added = commits.find(
      (commit) =>
        commit.subject === "feat(history): add bounded repository history",
    );
    if (!inspector || !added) throw new Error("Fixture commits are missing");
    const read = async (op: "fileHistory" | "blame", file: string) =>
      (
        await post({
          op,
          path: fixture.repository,
          oid: inspector.oid,
          file,
          ...(op === "fileHistory" ? { read: "history of a file" } : {}),
        })
      ).json();
    expect(
      answer("fileHistory", fileHistorySchema)
        .parse(await read("fileHistory", "history.ts"))
        .data.map(({ commit, path }) => [commit.oid, path]),
    ).toEqual([
      [inspector.oid, "history.ts"],
      [added.oid, "history.ts"],
    ]);
    const blame = answer("blame", blameSchema).parse(
      await read("blame", "history.ts"),
    ).data;
    if (blame.kind !== "text") throw new Error("Expected text blame");
    expect(blame.contents).toBe(
      [
        "export const historyLimit = 200;",
        'export const historyOrder = "first parent";',
        "export const historyIncludesRemotes = true;",
        "",
      ].join("\n"),
    );
    expect(
      blame.ranges.map(({ oid, start, lines, author, summary }) => [
        oid,
        start,
        lines,
        author,
        summary,
      ]),
    ).toEqual([
      [added.oid, 1, 1, "N Allen", added.subject],
      [inspector.oid, 2, 1, "N Allen", inspector.subject],
      [added.oid, 3, 1, "N Allen", added.subject],
    ]);
    expect(
      answer("blame", blameSchema).parse(await read("blame", "assets/icon.png"))
        .data,
    ).toEqual({ kind: "binary" });
    const failure = z.object({
      ok: z.literal(false),
      error: repositoryErrorSchema,
    });
    expect(failure.parse(await read("blame", "graph.ts")).error.kind).toBe(
      "unsupportedPath",
    );
    expect(
      (
        await rejected({
          op: "blame",
          path: fixture.repository,
          oid: inspector.oid,
          file: "history.ts",
          comparison: single(inspector.oid),
        })
      ).status,
    ).toBe(400);
  });

  it("counts root, merge, and binary changes against the inspector's diff base", async () => {
    const { commits } = snapshotEnvelope.parse(
      await (
        await post({
          op: "snapshot",
          history: HISTORY_PAGE,
          path: fixture.repository,
        })
      ).json(),
    ).data;
    const oid = (subject: string) =>
      commits.find((commit) => commit.subject === subject)?.oid;
    const requested = [
      oid("docs: start the local Git fixture"),
      oid("Merge branch feat/history"),
      oid("feat(inspector): show commit message and changed paths"),
    ];
    const response = await post({
      op: "lineStats",
      path: fixture.repository,
      oids: requested,
    });
    expect(
      answer("lineStats", lineStatsSchema).parse(await response.json()).data,
    ).toEqual([
      { oid: requested[0], added: 1, deleted: 0 },
      { oid: requested[1], added: 4, deleted: 0 },
      { oid: requested[2], added: 4, deleted: 2 },
    ]);
  });

  it("pages 2,500 commits with branches and merges 1,000 at a time into one continuous graph", async () => {
    const repository = join(fixture.root, "long-history");
    execFileSync("git", [
      "init",
      "--quiet",
      "--initial-branch=main",
      repository,
    ]);
    const stream: string[] = [];
    let mark = 0;
    const commit = (branch: string, parents: number[]) => {
      mark += 1;
      const message = `${branch} ${mark}`;
      stream.push(
        `commit refs/heads/${branch}`,
        `mark :${mark}`,
        `committer Ada <ada@example.test> ${1_700_000_000 + mark} +0000`,
        `data ${message.length}`,
        message,
        ...parents.map((parent, index) =>
          index === 0 ? `from :${parent}` : `merge :${parent}`,
        ),
        `M 644 inline file`,
        `data ${String(mark).length}`,
        String(mark),
      );
      return mark;
    };
    let main = commit("main", []);
    for (let round = 0; mark < 2_500; round += 1) {
      if (round % 40 === 39 && 2_500 - mark >= 5) {
        let side = main;
        for (let step = 0; step < 4; step += 1)
          side = commit(`topic-${round}`, [side]);
        main = commit("main", [main, side]);
      } else if (round % 150 === 149 && 2_500 - mark >= 2) {
        commit(`stale-${round}`, [commit(`stale-${round}`, [main])]);
      } else main = commit("main", [main]);
      if (round % 500 === 0)
        stream.push(`reset refs/tags/v${round}`, `from :${main}`);
    }
    execFileSync("git", ["-C", repository, "fast-import", "--quiet"], {
      input: `${stream.join("\n")}\n`,
    });
    const everything = execFileSync(
      "git",
      [
        "-C",
        repository,
        "rev-list",
        "--topo-order",
        "--branches",
        "--remotes",
        "--tags",
        "HEAD",
        "--",
      ],
      { encoding: "utf8" },
    )
      .trim()
      .split("\n");
    expect(everything).toHaveLength(2_500);

    const pages = [];
    for (const history of [1_000, 2_000, 3_000])
      pages.push(
        snapshotEnvelope.parse(
          await (
            await post({ op: "snapshot", history, path: repository })
          ).json(),
        ).data,
      );
    expect(pages.map((page) => page.historyTruncated)).toEqual([
      true,
      true,
      false,
    ]);
    const loaded = pages.map((page) =>
      page.commits.map((commit) => commit.oid),
    );
    expect(loaded.map((oids) => oids.length)).toEqual([1_000, 2_000, 2_500]);
    for (const [index, oids] of loaded.entries())
      expect(oids, `page ${index + 1}`).toEqual(
        everything.slice(0, oids.length),
      );
    expect(new Set(loaded[2]).size).toBe(2_500);
    expect(
      pages[2]!.commits.filter((commit) => commit.parents.length > 1).length,
    ).toBeGreaterThan(50);
    expect(pages[2]!.branches.length).toBeGreaterThan(50);

    const graphs = pages.map((page) =>
      buildGraph(
        historyRows(page.commits, page.worktrees, new Map()),
        page.squashes,
      ),
    );
    for (const [index, boundary] of [1_000, 2_000].entries()) {
      const before = loaded[index]!;
      expect(
        before.map((oid) => graphs[index]!.rows.get(oid)),
        `rows above ${boundary}`,
      ).toEqual(before.map((oid) => graphs[2]!.rows.get(oid)));
      const wanted = new Set(
        pages[index]!.commits.flatMap((commit) => commit.parents),
      );
      const continued = loaded[2]!
        .slice(boundary)
        .find((oid) => wanted.has(oid));
      expect(continued, `a parent below ${boundary}`).toBeDefined();
      expect(graphs[2]!.rows.get(continued!)?.incoming).toBe(true);
    }
  });

  it("reads the same refs as the snapshot without history", async () => {
    for (const path of [fixture.repository, fixture.unborn, fixture.detached]) {
      const snapshot = snapshotEnvelope.parse(
        await (
          await post({ op: "snapshot", history: HISTORY_PAGE, path })
        ).json(),
      ).data;
      const refs = refsEnvelope.parse(
        await (await post({ op: "refs", path })).json(),
      ).data;
      expect(refs).toEqual({
        root: snapshot.root,
        name: snapshot.name,
        head: snapshot.head,
        branches: snapshot.branches,
        tags: snapshot.tags,
        stashes: snapshot.stashes,
        submodules: snapshot.submodules,
      });
    }
    const refs = refsEnvelope.parse(
      await (await post({ op: "refs", path: fixture.repository })).json(),
    ).data;
    expect(refs.name).toBe("l1-demo");
    const tagged = (revision: string) =>
      execFileSync("git", ["-C", fixture.repository, "rev-parse", revision], {
        encoding: "utf8",
      }).trim();
    expect(refs.tags).toEqual([
      {
        reference: "refs/tags/v0.1.0",
        name: "v0.1.0",
        oid: tagged("v0.1.0^{commit}"),
        object: tagged("refs/tags/v0.1.0"),
        annotated: true,
      },
    ]);
    expect(refs.tags[0]?.object).not.toBe(refs.tags[0]?.oid);
    expect(refs.stashes).toEqual([]);
    expect(refs.submodules).toEqual([]);
    expect(refs.branches.map((branch) => branch.reference)).toEqual([
      "refs/heads/feat/history",
      "refs/heads/feat/squashed",
      "refs/heads/main",
      "refs/remotes/origin/feat/history",
      "refs/remotes/origin/feat/remote-inspector",
      "refs/remotes/origin/main",
    ]);
    expect(
      z
        .object({ ok: z.literal(false), error: repositoryErrorSchema })
        .parse(await (await post({ op: "refs", path: fixture.remote })).json())
        .error.kind,
    ).toBe("bareRepository");
  });

  it("lists, creates, clones, and cancels through the bridge", async () => {
    const scratch = join(fixture.root, "add repository");
    const run = async (body: unknown) => (await post(body)).json();
    const created = answer("createRepository", newRepositorySchema).parse(
      await run({ op: "createRepository", path: join(scratch, "created") }),
    ).data;
    expect(created.path).toBe(join(scratch, "created"));
    const opened = answer("snapshot", snapshotSchema).parse(
      await run({ op: "snapshot", history: HISTORY_PAGE, path: created.path }),
    ).data;
    expect(opened.head.kind).toBe("unborn");

    const cloned = answer("cloneRepository", newRepositorySchema).parse(
      await run({
        op: "cloneRepository",
        url: fixture.remote,
        path: join(scratch, "cloned"),
      }),
    ).data;
    expect(cloned.path).toBe(join(scratch, "cloned"));
    expect(existsSync(join(cloned.path, ".git"))).toBe(true);

    expect(
      await run({ op: "cancelClone", path: join(scratch, "cloned") }),
    ).toEqual({ ok: true, op: "cancelClone" });

    const listed = answer("listDirectories", directoryListingSchema).parse(
      await run({ op: "listDirectories", path: scratch }),
    ).data;
    expect(listed.entries).toEqual([
      { name: "cloned", path: cloned.path, kind: "repository" },
      { name: "created", path: created.path, kind: "repository" },
    ]);
    expect(
      z
        .object({ ok: z.literal(false), error: repositoryErrorSchema })
        .parse(await run({ op: "listDirectories", path: "relative" })).error
        .kind,
    ).toBe("unsupportedPath");

    expect(await run({ op: "home" })).toEqual({
      ok: true,
      op: "home",
      data: process.env.HOME,
    });
  });

  it("lists a stash and a submodule, and details the stash against its first parent", async () => {
    const scratch = join(fixture.root, "stash and submodule");
    const env = {
      ...Object.fromEntries(
        Object.entries(process.env).filter(([key]) => !key.startsWith("GIT_")),
      ),
      GIT_AUTHOR_NAME: "Ada",
      GIT_AUTHOR_EMAIL: "ada@example.test",
      GIT_COMMITTER_NAME: "Ada",
      GIT_COMMITTER_EMAIL: "ada@example.test",
    };
    const git = (cwd: string, ...args: string[]) =>
      execFileSync("git", ["-C", cwd, ...args], {
        encoding: "utf8",
        env,
        stdio: ["ignore", "pipe", "ignore"],
      }).trim();
    git(fixture.root, "clone", "--quiet", fixture.repository, scratch);
    git(scratch, "config", "core.hooksPath", "/dev/null");
    git(
      scratch,
      "-c",
      "protocol.file.allow=always",
      "submodule",
      "add",
      "--quiet",
      fixture.repository,
      "vendor/demo",
    );
    git(scratch, "commit", "-m", "Add the demo submodule");
    const head = git(scratch, "rev-parse", "HEAD");
    writeFileSync(join(scratch, "README.md"), "Stashed\n");
    git(scratch, "stash", "push", "-m", "Try a README");
    const stash = git(scratch, "rev-parse", "stash@{0}");

    const refs = refsEnvelope.parse(
      await (await post({ op: "refs", path: scratch })).json(),
    ).data;
    expect(refs.stashes).toEqual([
      {
        name: "stash@{0}",
        oid: stash,
        message: "On main: Try a README",
        timestamp: Number(git(scratch, "log", "-1", "--format=%at", stash)),
      },
    ]);
    expect(refs.submodules).toEqual([
      {
        path: "vendor/demo",
        oid: git(scratch, "rev-parse", "HEAD:vendor/demo"),
      },
    ]);
    const snapshot = snapshotEnvelope.parse(
      await (
        await post({ op: "snapshot", history: HISTORY_PAGE, path: scratch })
      ).json(),
    ).data;
    expect(snapshot.commits.map((commit) => commit.oid)).not.toContain(stash);
    const detail = answer("commitDetail", detailSchema).parse(
      await (
        await post({
          op: "commitDetail",
          path: scratch,
          comparison: single(stash),
        })
      ).json(),
    ).data;
    expect(detail.files.map((file) => [file.path, file.status])).toEqual([
      ["README.md", "M"],
    ]);
    expect(
      detail.target.kind === "commit" && detail.target.commit.parents[0],
    ).toBe(head);
  });

  it("reports empty, detached, bare, and missing states through the same contract", async () => {
    const unborn = snapshotEnvelope.parse(
      await (
        await post({
          op: "snapshot",
          history: HISTORY_PAGE,
          path: fixture.unborn,
        })
      ).json(),
    ).data;
    expect(unborn.head).toEqual({
      kind: "unborn",
      reference: "refs/heads/main",
    });
    expect(unborn.commits).toEqual([]);
    const detached = snapshotEnvelope.parse(
      await (
        await post({
          op: "snapshot",
          history: HISTORY_PAGE,
          path: fixture.detached,
        })
      ).json(),
    ).data;
    expect(detached.head.kind).toBe("detached");
    expect(detached.root).not.toBe(unborn.root);
    const failure = z.object({
      ok: z.literal(false),
      error: repositoryErrorSchema,
    });
    expect(
      failure.parse(
        await (
          await post({
            op: "snapshot",
            history: HISTORY_PAGE,
            path: fixture.remote,
          })
        ).json(),
      ).error.kind,
    ).toBe("bareRepository");
    expect(
      failure.parse(
        await (
          await post({
            op: "snapshot",
            history: HISTORY_PAGE,
            path: `${fixture.root}/missing`,
          })
        ).json(),
      ).error.kind,
    ).toBe("missingPath");
  });

  it("reads worktree entries and each side of their patches", async () => {
    const dirty = realpathSync(fixture.sync.dirty);
    expect(
      worktreeStatusEnvelope.parse(
        await (await post({ op: "worktreeStatus", path: dirty })).json(),
      ).data.entries,
    ).toEqual([
      {
        kind: "ordinary",
        path: "README.md",
        submodule: null,
        sides: { kind: "unstaged", unstaged: "M" },
        index: indexAt(dirty, "README.md"),
      },
    ]);

    const states = join(fixture.root, "worktree states");
    mkdirSync(states);
    const env = {
      ...Object.fromEntries(
        Object.entries(process.env).filter(([key]) => !key.startsWith("GIT_")),
      ),
      GIT_AUTHOR_NAME: "Ada",
      GIT_AUTHOR_EMAIL: "ada@example.test",
      GIT_AUTHOR_DATE: "1700000000 +0000",
      GIT_COMMITTER_NAME: "Ada",
      GIT_COMMITTER_EMAIL: "ada@example.test",
      GIT_COMMITTER_DATE: "1700000000 +0000",
    };
    const git = (...args: string[]) =>
      execFileSync("git", ["-C", states, ...args], {
        encoding: "utf8",
        env,
        stdio: ["ignore", "pipe", "ignore"],
      }).trim();
    git("init", "--initial-branch=main");
    git("config", "core.hooksPath", "/dev/null");
    writeFileSync(join(states, "notes.txt"), "one\ntwo\n");
    writeFileSync(join(states, "old.txt"), "a\nb\nc\nd\n");
    writeFileSync(join(states, "shared.txt"), "base\n");
    writeFileSync(join(states, "source.txt"), "1\n2\n3\n4\n5\n");
    writeFileSync(join(states, ".gitattributes"), "*.up filter=upper\n");
    git("add", ".");
    git("commit", "-m", "initial");
    git("config", "diff.renames", "copies");
    git("config", "filter.upper.clean", "tr a-z A-Z");
    writeFileSync(join(states, "draft.up"), "lower\n");
    git("switch", "-c", "theirs");
    writeFileSync(join(states, "shared.txt"), "theirs\n");
    git("commit", "-am", "theirs");
    git("switch", "main");
    writeFileSync(join(states, "shared.txt"), "ours\n");
    git("commit", "-am", "ours");
    expect(() => git("merge", "theirs")).toThrow();
    git("mv", "old.txt", "new.txt");
    writeFileSync(join(states, "notes.txt"), "one\n2\n");
    git("add", "notes.txt");
    writeFileSync(join(states, "notes.txt"), "one\n2\nthree\n");
    writeFileSync(join(states, "draft notes.txt"), "first draft\n");
    writeFileSync(join(states, "copy.txt"), "1\n2\n3\n4\n5\n");
    writeFileSync(join(states, "source.txt"), "1\n2\n3\n4\n5\n6\n");
    git("add", "copy.txt", "source.txt");
    const root = realpathSync(states);

    expect(
      worktreeStatusEnvelope.parse(
        await (await post({ op: "worktreeStatus", path: root })).json(),
      ).data,
    ).toEqual({
      root,
      stagedStamp: expect.stringMatching(/^[0-9a-f]{40}$/),
      head: {
        kind: "attached",
        reference: "refs/heads/main",
        oid: git("rev-parse", "HEAD"),
      },
      entries: [
        {
          kind: "renamed",
          path: "copy.txt",
          original: "source.txt",
          how: "copied",
          submodule: null,
          side: {
            kind: "staged",
            unstaged: null,
            index: indexAt(root, "copy.txt"),
          },
        },
        {
          kind: "renamed",
          path: "new.txt",
          original: "old.txt",
          how: "renamed",
          submodule: null,
          side: {
            kind: "staged",
            unstaged: null,
            index: indexAt(root, "new.txt"),
          },
        },
        {
          kind: "ordinary",
          path: "notes.txt",
          submodule: null,
          sides: { kind: "both", staged: "M", unstaged: "M" },
          index: indexAt(root, "notes.txt"),
        },
        {
          kind: "ordinary",
          path: "source.txt",
          submodule: null,
          sides: { kind: "staged", staged: "M" },
          index: indexAt(root, "source.txt"),
        },
        {
          kind: "unmerged",
          path: "shared.txt",
          conflict: "bothModified",
          submodule: null,
          stages: {
            base: indexAt(root, "shared.txt", "1"),
            ours: indexAt(root, "shared.txt", "2"),
            theirs: indexAt(root, "shared.txt", "3"),
          },
        },
        { kind: "untracked", path: "draft notes.txt" },
        { kind: "untracked", path: "draft.up" },
      ],
    });

    const patch = async (file: string, side: string) =>
      worktreePatchEnvelope.parse(
        await (
          await post({ op: "worktreePatch", path: root, file, side })
        ).json(),
      ).data;
    const text = (lines: string[]) => ({
      kind: "diff",
      diff: { kind: "text", lossy: false, patch: lines.join("\n") },
    });
    expect(await patch("notes.txt", "staged")).toEqual(
      text([
        "diff --git a/notes.txt b/notes.txt",
        "index 814f4a422927b82f5f8a43f8fab6d3839e3983f2..99b356dcd03dde0755c749bcd4cae4b2b73a8fa8 100644",
        "--- a/notes.txt",
        "+++ b/notes.txt",
        "@@ -1,2 +1,2 @@",
        " one",
        "-two",
        "+2",
        "",
      ]),
    );
    expect(await patch("notes.txt", "unstaged")).toEqual(
      text([
        "diff --git a/notes.txt b/notes.txt",
        "index 99b356dcd03dde0755c749bcd4cae4b2b73a8fa8..f04eb265ebd74fba2cddf0a6adf2a6a7f81c87aa 100644",
        "--- a/notes.txt",
        "+++ b/notes.txt",
        "@@ -1,2 +1,3 @@",
        " one",
        " 2",
        "+three",
        "",
      ]),
    );
    expect(await patch("copy.txt", "staged")).toEqual(
      text([
        "diff --git a/source.txt b/copy.txt",
        "similarity index 100%",
        "copy from source.txt",
        "copy to copy.txt",
        "",
      ]),
    );
    expect(await patch("new.txt", "staged")).toEqual(
      text([
        "diff --git a/old.txt b/new.txt",
        "similarity index 100%",
        "rename from old.txt",
        "rename to new.txt",
        "",
      ]),
    );
    expect(await patch("draft notes.txt", "unstaged")).toEqual(
      text([
        "diff --git a/draft notes.txt b/draft notes.txt",
        "new file mode 100644",
        "index 0000000000000000000000000000000000000000..42293fde779e36a65af4896dd9fa13f00a042c3c",
        "--- /dev/null",
        "+++ b/draft notes.txt\t",
        "@@ -0,0 +1 @@",
        "+first draft",
        "",
      ]),
    );
    expect(await patch("draft.up", "unstaged")).toEqual(
      text([
        "diff --git a/draft.up b/draft.up",
        "new file mode 100644",
        "index 0000000000000000000000000000000000000000..bd531ae71de0d872de62ebbbffc968bb4f4c8c47",
        "--- /dev/null",
        "+++ b/draft.up",
        "@@ -0,0 +1 @@",
        "+LOWER",
        "",
      ]),
    );
    const conflicted = {
      kind: "conflicted",
      conflict: "bothModified",
      diff: {
        kind: "text",
        lossy: false,
        patch: [
          "diff --git a/shared.txt b/shared.txt",
          "index b19a1e93bec1317dc6097229e12afaffbfa74dc2..5eb9640fc3f80dac61e1d3494746a7cd2aa5e64e 100644",
          "--- a/shared.txt",
          "+++ b/shared.txt",
          "@@ -1 +1,5 @@",
          "+<<<<<<< HEAD",
          " ours",
          "+=======",
          "+theirs",
          "+>>>>>>> theirs",
          "",
        ].join("\n"),
      },
    };
    expect(await patch("shared.txt", "staged")).toEqual(conflicted);
    expect(await patch("shared.txt", "unstaged")).toEqual(conflicted);
    expect(
      z
        .strictObject({ ok: z.literal(false), error: repositoryErrorSchema })
        .parse(
          await (
            await post({
              op: "worktreePatch",
              path: root,
              file: "draft notes.txt",
              side: "staged",
            })
          ).json(),
        ).error,
    ).toEqual({
      kind: "unchangedPath",
      message: "This file has no staged changes. Refresh the worktree status.",
    });
  });

  it("sends submodule, binary, and too-large patches and unreadable files across the bridge", async () => {
    const kinds = join(fixture.root, "worktree kinds");
    const sub = join(kinds, "sub");
    mkdirSync(sub, { recursive: true });
    const env = {
      ...Object.fromEntries(
        Object.entries(process.env).filter(([key]) => !key.startsWith("GIT_")),
      ),
      GIT_AUTHOR_NAME: "Ada",
      GIT_AUTHOR_EMAIL: "ada@example.test",
      GIT_COMMITTER_NAME: "Ada",
      GIT_COMMITTER_EMAIL: "ada@example.test",
    };
    const git = (cwd: string, ...args: string[]) =>
      execFileSync("git", ["-C", cwd, ...args], {
        encoding: "utf8",
        env,
        stdio: ["ignore", "pipe", "ignore"],
      }).trim();
    for (const repository of [kinds, sub]) {
      git(repository, "init", "--initial-branch=main");
      git(repository, "commit", "--allow-empty", "-m", "initial");
    }
    git(kinds, "add", "sub");
    git(kinds, "commit", "-m", "submodule");
    git(sub, "commit", "--allow-empty", "-m", "moved");
    writeFileSync(join(kinds, "image.bin"), "a\0b\n");
    writeFileSync(join(kinds, "large.txt"), "x".repeat(1_500_000));
    writeFileSync(join(kinds, "locked.txt"), "x\n");
    chmodSync(join(kinds, "locked.txt"), 0o000);
    const root = realpathSync(kinds);
    const request = async (file: string) =>
      (
        await post({ op: "worktreePatch", path: root, file, side: "unstaged" })
      ).json();

    expect(worktreePatchEnvelope.parse(await request("sub")).data).toEqual({
      kind: "submodule",
      submodule: { commitChanged: true, modified: false, untracked: false },
    });
    expect(
      worktreePatchEnvelope.parse(await request("image.bin")).data,
    ).toEqual({ kind: "diff", diff: { kind: "binary" } });
    expect(
      worktreePatchEnvelope.parse(await request("large.txt")).data,
    ).toEqual({ kind: "diff", diff: { kind: "tooLarge", bytes: 1_500_000 } });
    const unreadable = z
      .strictObject({
        ok: z.literal(false),
        error: z.strictObject({
          kind: z.literal("unreadablePath"),
          message: z.string(),
        }),
      })
      .parse(await request("locked.txt")).error;
    chmodSync(join(kinds, "locked.txt"), 0o644);
    expect(unreadable).toEqual({
      kind: "unreadablePath",
      message:
        "L1 Git could not read this file (Permission denied (os error 13)). Check its permissions, then refresh.",
    });
  });

  it("fetches a range's commits by id, then reads its files and patches", async () => {
    const work = join(fixture.root, "range");
    const other = join(fixture.root, "range-other");
    const url = "https://github.com/octo/app.git";
    const git = (path: string, ...args: string[]) =>
      execFileSync("git", ["-C", path, ...args], { encoding: "utf8" }).trim();
    for (const clone of [work, other])
      git(fixture.root, "clone", "--quiet", fixture.remote, clone);
    git(work, "config", "remote.origin.url", url);
    git(work, "config", `url.${fixture.remote}.insteadOf`, url);
    git(other, "config", "user.name", "Ada");
    git(other, "config", "user.email", "ada@example.test");
    const base = git(other, "rev-parse", "HEAD");
    git(other, "mv", "graph.ts", "lanes.ts");
    writeFileSync(join(other, "new.txt"), "one\n");
    git(other, "add", "new.txt");
    git(other, "commit", "--quiet", "-m", "range");
    const head = git(other, "rev-parse", "HEAD");
    git(other, "push", "--quiet", "origin", "HEAD:refs/pull/1/head");
    const refs = git(work, "for-each-ref");
    const files = async () =>
      answer("rangeFiles", rangeFilesSchema).parse(
        await (await post({ op: "rangeFiles", path: work, base, head })).json(),
      ).data;
    const fetched = async (repo: string, oid: string) =>
      answer("fetchCommits", commitsFetchSchema).parse(
        await (
          await post({
            op: "fetchCommits",
            path: work,
            github: { host: "github.com", owner: "Octo", repo },
            oids: [oid],
          })
        ).json(),
      ).data;
    expect(await files()).toEqual({ kind: "missing", oids: [head] });
    expect(await fetched("docs", head)).toEqual({ kind: "noRemote" });
    expect(await fetched("app", "3".repeat(40))).toMatchObject({
      kind: "failed",
      failure: "other",
    });
    expect(await fetched("app", head)).toEqual({ kind: "done" });
    expect(git(work, "for-each-ref")).toBe(refs);
    expect(existsSync(join(work, ".git", "FETCH_HEAD"))).toBe(false);
    const range = await files();
    expect(range).toMatchObject({
      kind: "ready",
      mergeBase: base,
      contentMissing: false,
      shallow: false,
      files: [
        {
          path: "lanes.ts",
          status: "R",
          from: "graph.ts",
          similarity: 100,
          added: 0,
          deleted: 0,
          submodule: false,
        },
        {
          path: "new.txt",
          status: "A",
          from: null,
          added: 1,
          oldBlob: null,
          oldMode: null,
          newMode: "100644",
        },
      ],
    });
    const since = answer("sinceReview", sinceReviewSchema).parse(
      await (
        await post({
          op: "sinceReview",
          path: work,
          base,
          reviewed: base,
          head,
        })
      ).json(),
    ).data;
    expect(since).toMatchObject({
      kind: "ready",
      since: base,
      fromBase: { kind: "none" },
      reviewed: [],
      files: range.kind === "ready" ? range.files : [],
      contentMissing: false,
    });
    const patches = answer("rangePatches", rangePatchesSchema).parse(
      await (
        await post({ op: "rangePatches", path: work, mergeBase: base, head })
      ).json(),
    ).data;
    expect(patches.map(({ path }) => path)).toEqual(["lanes.ts", "new.txt"]);
    const renamed = answer("filePatch", filePatchSchema).parse(
      await (
        await post({
          op: "filePatch",
          path: work,
          comparison: between(base, head),
          file: "lanes.ts",
          from: "graph.ts",
        })
      ).json(),
    ).data;
    expect(renamed).toEqual(patches[0]?.patch);
    expect(renamed).toMatchObject({
      patch:
        "diff --git a/graph.ts b/lanes.ts\nsimilarity index 100%\nrename from graph.ts\nrename to lanes.ts\n",
    });
    for (const oids of [[], [base, head, base], ["main"]])
      expect(
        (
          await rejected({
            op: "fetchCommits",
            path: work,
            github: { host: "github.com", owner: "octo", repo: "app" },
            oids,
          })
        ).status,
      ).toBe(400);
  });

  it("rejects other origins, absent origins, unknown operations, and malformed requests", async () => {
    for (const operation of ["snapshot", "refs"])
      for (const requestOrigin of [
        null,
        "https://example.test",
        "http://127.0.0.1:9999",
      ]) {
        const response = await post(
          { op: operation, path: fixture.repository },
          requestOrigin,
        );
        expect(response.status).toBe(403);
        expect(response.headers.get("access-control-allow-origin")).toBeNull();
      }
    expect(
      await rejected({ op: "notAnOperation", path: fixture.repository }),
    ).toEqual({
      status: 400,
      error: `unknown variant \`notAnOperation\`, expected one of ${requestOps.map((op) => `\`${op}\``).join(", ")} at line 1 column 22`,
    });
    expect(
      await rejected({ op: "commitDetail", path: fixture.repository }),
    ).toEqual({ status: 400, error: "missing field `comparison`" });
    expect(
      (await post({ path: fixture.repository }, origin, "/api/snapshot"))
        .status,
    ).toBe(404);
    expect(
      await rejected({
        op: "snapshot",
        history: HISTORY_PAGE,
        path: fixture.repository,
        extra: 1,
      }),
    ).toEqual({
      status: 400,
      error: "unknown field `extra`, expected `path` or `history`",
    });
    expect(
      await rejected({ op: "snapshot", path: fixture.repository }),
    ).toEqual({ status: 400, error: "missing field `history`" });
    expect(
      await rejected({
        op: "refs",
        path: fixture.repository,
        unexpected: true,
      }),
    ).toEqual({
      status: 400,
      error: "unknown field `unexpected`, expected `path`",
    });
  });
});

describe("real Rust writes, undo, and redo", () => {
  const env = Object.fromEntries(
    Object.entries(process.env).filter(([key]) => !key.startsWith("GIT_")),
  );
  const git = (path: string, ...args: string[]) =>
    execFileSync("git", ["-C", path, ...args], { encoding: "utf8", env });
  const writeEnvelope = answer("write", appliedSchema).strict();
  const undoEnvelope = answer("undo", appliedSchema).strict();
  const redoEnvelope = answer("redo", appliedSchema).strict();
  const historyEnvelope = answer("undoHistory", undoHistorySchema).strict();
  const failure = z
    .object({ ok: z.literal(false), error: repositoryErrorSchema })
    .strict();
  let repositories = 0;
  const scratch = () => join(fixture.root, `writes ${repositories++}`);
  const configure = (path: string) => {
    for (const [key, value] of Object.entries({
      "user.name": "Ada",
      "user.email": "ada@example.test",
      "commit.gpgSign": "false",
      "core.hooksPath": "/dev/null",
    }))
      git(path, "config", key, value);
    return realpathSync(path);
  };
  const clone = () => {
    const path = scratch();
    git(fixture.root, "clone", "--quiet", fixture.repository, path);
    writeFileSync(join(path, "README.md"), "# L1 demo\n\nEdited.\n");
    return configure(path);
  };
  const init = (path = scratch()) => {
    mkdirSync(path, { recursive: true });
    git(path, "init", "--quiet", "--initial-branch=main");
    return configure(path);
  };
  const committed = (files: Record<string, string>) => {
    const path = init();
    for (const [file, contents] of Object.entries(files))
      writeFileSync(join(path, file), contents);
    git(path, "add", "--all");
    git(path, "commit", "--quiet", "-m", "initial");
    return path;
  };
  const view = async (path: string) =>
    worktreeStatusEnvelope.parse(
      await (await post({ op: "worktreeStatus", path })).json(),
    ).data;
  const write = (
    path: string,
    kind: "stageFiles" | "unstageFiles",
    status: WorktreeStatus,
  ) => ({
    op: "write",
    path,
    operation: { kind, entries: status.entries },
    expect: { head: status.head },
  });
  const stage = async (path: string) =>
    write(path, "stageFiles", await view(path));
  const porcelain = (path: string) => git(path, "status", "--porcelain");
  const index = (path: string) =>
    git(path, "ls-files", "--stage", "--debug")
      .split("\n")
      .filter((line) => !line.startsWith("  ") || line.includes("flags:"))
      .map((line) => line.split("flags:").pop()?.trim())
      .join("\n");
  const roundTrip = async (
    request: { path: string; operation: unknown },
    written: () => void,
  ) => {
    const before = index(request.path);
    const applied = writeEnvelope.parse(
      await (await post(request)).json(),
    ).data;
    expect(applied).toEqual({
      id: expect.any(String),
      root: request.path,
      operation: request.operation,
    });
    written();
    expect(
      undoEnvelope.parse(
        await (
          await post({ op: "undo", path: request.path, id: applied.id })
        ).json(),
      ).data,
    ).toEqual(applied);
    expect(
      index(request.path),
      "the undo puts back every index entry and flag the write replaced",
    ).toBe(before);
  };

  it("stages a file, undoes it, and redoes it", async () => {
    const path = clone();
    expect(porcelain(path)).toBe(" M README.md\n");
    const applied = writeEnvelope.parse(
      await (await post(await stage(path))).json(),
    ).data;
    expect(applied.root).toBe(path);
    expect(porcelain(path)).toBe("M  README.md\n");
    expect(
      historyEnvelope.parse(
        await (await post({ op: "undoHistory", path })).json(),
      ).data,
    ).toEqual({ undo: applied, redo: null });
    expect(
      undoEnvelope.parse(
        await (await post({ op: "undo", path, id: applied.id })).json(),
      ).data,
    ).toEqual(applied);
    expect(porcelain(path)).toBe(" M README.md\n");
    expect(
      redoEnvelope.parse(
        await (await post({ op: "redo", path, id: applied.id })).json(),
      ).data,
    ).toEqual(applied);
    expect(porcelain(path)).toBe("M  README.md\n");
    expect(
      readdirSync(join(path, ".git")).filter(
        (name) => name === "index.lock" || name.startsWith("l1git-"),
      ),
    ).toEqual([]);
  });

  it("refuses a stale view, repeats an undo harmlessly, and refuses an unknown entry", async () => {
    const path = clone();
    const request = await stage(path);
    git(path, "add", "README.md");
    const staged = git(path, "ls-files", "--stage");
    expect(failure.parse(await (await post(request)).json()).error).toEqual({
      kind: "staleView",
      reason: "pathChanged",
      message: expect.any(String),
    });
    expect(git(path, "ls-files", "--stage")).toBe(staged);
    git(path, "reset", "--quiet", "README.md");
    const applied = writeEnvelope.parse(
      await (await post(await stage(path))).json(),
    ).data;
    for (let attempt = 0; attempt < 2; attempt++)
      expect(
        undoEnvelope.parse(
          await (await post({ op: "undo", path, id: applied.id })).json(),
        ).data,
      ).toEqual(applied);
    expect(porcelain(path)).toBe(" M README.md\n");
    expect(
      failure.parse(
        await (await post({ op: "redo", path, id: "0000000000000001" })).json(),
      ).error,
    ).toEqual({
      kind: "staleView",
      reason: "historyChanged",
      message: expect.any(String),
    });
  });

  it("rejects unknown fields in a write, an entry, and an undo", async () => {
    const path = clone();
    const request = await stage(path);
    expect(await rejected({ ...request, extra: 1 })).toEqual({
      status: 400,
      error:
        "unknown field `extra`, expected one of `path`, `operation`, `expect`",
    });
    const [entry] = request.operation.entries;
    expect(
      (
        await rejected({
          ...request,
          operation: { kind: "stageFiles", entries: [{ ...entry, extra: 1 }] },
        })
      ).status,
    ).toBe(400);
    expect(
      await rejected({ op: "undo", path, id: "0000000000000001", extra: 1 }),
    ).toEqual({
      status: 400,
      error: "unknown field `extra`, expected `path` or `id`",
    });
    expect(porcelain(path)).toBe(" M README.md\n");
  });

  it("unstages a staged rename and stages one held with intent-to-add, and undoes each", async () => {
    const path = committed({ "old.txt": "one\ntwo\nthree\n" });
    git(path, "mv", "old.txt", "new.txt");
    expect(porcelain(path)).toBe("R  old.txt -> new.txt\n");
    const staged = await view(path);
    expect(staged.entries).toMatchObject([
      {
        kind: "renamed",
        path: "new.txt",
        original: "old.txt",
        how: "renamed",
        side: {
          kind: "staged",
          unstaged: null,
          index: indexAt(path, "new.txt"),
        },
      },
    ]);
    await roundTrip(write(path, "unstageFiles", staged), () =>
      expect(porcelain(path)).toBe(" D old.txt\n?? new.txt\n"),
    );

    git(path, "reset", "--quiet");
    git(path, "add", "--intent-to-add", "new.txt");
    expect(porcelain(path)).toBe(" R old.txt -> new.txt\n");
    const held = await view(path);
    expect(held.entries).toMatchObject([
      {
        kind: "renamed",
        path: "new.txt",
        original: "old.txt",
        side: { kind: "unstaged", original: indexAt(path, "old.txt") },
      },
    ]);
    await roundTrip(write(path, "stageFiles", held), () =>
      expect(porcelain(path)).toBe("R  old.txt -> new.txt\n"),
    );
  });

  it("stages a conflict that both sides added without a base, and undoes it", async () => {
    const path = committed({ "kept.txt": "kept\n" });
    git(path, "switch", "--quiet", "-c", "theirs");
    writeFileSync(join(path, "both.txt"), "theirs\n");
    git(path, "add", "both.txt");
    git(path, "commit", "--quiet", "-m", "theirs");
    git(path, "switch", "--quiet", "main");
    writeFileSync(join(path, "both.txt"), "ours\n");
    git(path, "add", "both.txt");
    git(path, "commit", "--quiet", "-m", "ours");
    expect(() => git(path, "merge", "--quiet", "theirs")).toThrow();
    expect(porcelain(path)).toBe("AA both.txt\n");
    const status = await view(path);
    expect(status.entries).toEqual([
      {
        kind: "unmerged",
        path: "both.txt",
        conflict: "bothAdded",
        submodule: null,
        stages: {
          base: null,
          ours: indexAt(path, "both.txt", "2"),
          theirs: indexAt(path, "both.txt", "3"),
        },
      },
    ]);
    await roundTrip(write(path, "stageFiles", status), () => {
      expect(porcelain(path)).toBe("M  both.txt\n");
      expect(git(path, "ls-files", "--stage", "both.txt")).toMatch(
        /^100644 [0-9a-f]{40} 0\tboth.txt\n$/,
      );
    });
    expect(porcelain(path)).toBe("AA both.txt\n");
  });

  it("stages an untracked file and an intent-to-add file, and undoes both", async () => {
    const path = committed({ "kept.txt": "kept\n" });
    writeFileSync(join(path, "new.txt"), "new\n");
    writeFileSync(join(path, "planned.txt"), "planned\n");
    git(path, "add", "--intent-to-add", "planned.txt");
    expect(porcelain(path)).toBe(" A planned.txt\n?? new.txt\n");
    const status = await view(path);
    expect(status.entries).toEqual([
      {
        kind: "ordinary",
        path: "planned.txt",
        submodule: null,
        sides: { kind: "unstaged", unstaged: "A" },
        index: null,
      },
      { kind: "untracked", path: "new.txt" },
    ]);
    await roundTrip(write(path, "stageFiles", status), () =>
      expect(porcelain(path)).toBe("A  new.txt\nA  planned.txt\n"),
    );
    expect(porcelain(path)).toBe(" A planned.txt\n?? new.txt\n");
  });

  it("stages a submodule whose commit moved, and undoes it", async () => {
    const path = committed({ "kept.txt": "kept\n" });
    const sub = init(join(path, "sub"));
    git(sub, "commit", "--quiet", "--allow-empty", "-m", "first");
    git(path, "add", "--no-warn-embedded-repo", "sub");
    git(path, "commit", "--quiet", "-m", "add sub");
    git(sub, "commit", "--quiet", "--allow-empty", "-m", "second");
    expect(porcelain(path)).toBe(" M sub\n");
    const status = await view(path);
    expect(status.entries).toEqual([
      {
        kind: "ordinary",
        path: "sub",
        submodule: { commitChanged: true, modified: false, untracked: false },
        sides: { kind: "unstaged", unstaged: "M" },
        index: indexAt(path, "sub"),
      },
    ]);
    await roundTrip(write(path, "stageFiles", status), () => {
      expect(porcelain(path)).toBe("M  sub\n");
      expect(indexAt(path, "sub")).toEqual({
        mode: "160000",
        oid: git(sub, "rev-parse", "HEAD").trim(),
      });
    });
  });

  it("stages and unstages on an unborn HEAD and stages on a detached one, and undoes each", async () => {
    const unborn = init();
    writeFileSync(join(unborn, "first.txt"), "first\n");
    const untracked = await view(unborn);
    expect(untracked.head).toEqual({
      kind: "unborn",
      reference: "refs/heads/main",
    });
    await roundTrip(write(unborn, "stageFiles", untracked), () =>
      expect(porcelain(unborn)).toBe("A  first.txt\n"),
    );
    git(unborn, "add", "first.txt");
    const added = await view(unborn);
    expect(added.head).toEqual(untracked.head);
    await roundTrip(write(unborn, "unstageFiles", added), () =>
      expect(porcelain(unborn)).toBe("?? first.txt\n"),
    );

    const detached = clone();
    git(detached, "switch", "--quiet", "--detach");
    const status = await view(detached);
    expect(status.head).toEqual({
      kind: "detached",
      oid: git(detached, "rev-parse", "HEAD").trim(),
    });
    await roundTrip(write(detached, "stageFiles", status), () =>
      expect(porcelain(detached)).toBe("M  README.md\n"),
    );
  });

  it("answers lockHeld and unchangedPath and leaves the lock and the index alone", async () => {
    const path = clone();
    const request = await stage(path);
    const unstaged = index(path);
    const lock = join(path, ".git", "index.lock");
    writeFileSync(lock, "held");
    expect(failure.parse(await (await post(request)).json()).error.kind).toBe(
      "lockHeld",
    );
    expect(
      readFileSync(lock, "utf8"),
      "another process's lock stays as it was",
    ).toBe("held");
    expect(index(path)).toBe(unstaged);
    rmSync(lock);
    const applied = writeEnvelope.parse(
      await (await post(request)).json(),
    ).data;
    expect(porcelain(path)).toBe("M  README.md\n");

    const staged = index(path);
    const again = await stage(path);
    for (const unchanged of [
      again,
      { ...again, operation: { kind: "stageFiles", entries: [] } },
    ])
      expect(
        failure.parse(await (await post(unchanged)).json()).error.kind,
      ).toBe("unchangedPath");
    expect(index(path)).toBe(staged);
    expect(
      historyEnvelope.parse(
        await (await post({ op: "undoHistory", path })).json(),
      ).data,
      "a write that changes nothing records nothing",
    ).toEqual({ undo: applied, redo: null });
  });

  it("sends every staleView reason under its wire name", async () => {
    const path = committed({ "README.md": "one\n", z: "file\n" });
    writeFileSync(join(path, "README.md"), "two\n");
    const seen = await stage(path);
    const refusal = async (request: object) =>
      failure.parse(await (await post(request)).json()).error;
    git(path, "add", "README.md");
    const pathChanged = await refusal(seen);
    const commit = await commitRequest(path, "commit", "Mine\n");
    git(path, "reset", "--quiet", "README.md");
    const stagedChanged = await refusal(commit);
    git(path, "commit", "--quiet", "--allow-empty", "-m", "moves HEAD");
    const headMoved = await refusal(seen);
    rmSync(join(path, "z"));
    mkdirSync(join(path, "z"));
    writeFileSync(join(path, "z", "x"), "inside\n");
    const status = await view(path);
    const deletion = status.entries.filter((entry) => entry.path === "z");
    const untouched = index(path);
    const pathNotChosen = await refusal(
      write(path, "stageFiles", { ...status, entries: deletion }),
    );
    const historyChanged = await refusal({
      op: "redo",
      path,
      id: "0000000000000001",
    });
    const stale = { kind: "staleView", message: expect.any(String) };
    expect([
      headMoved,
      pathChanged,
      stagedChanged,
      pathNotChosen,
      historyChanged,
    ]).toEqual([
      { ...stale, reason: "headMoved" },
      { ...stale, reason: "pathChanged" },
      { ...stale, reason: "stagedChanged" },
      { ...stale, reason: "pathNotChosen", paths: ["z/x"] },
      { ...stale, reason: "historyChanged" },
    ]);
    expect(index(path), "no refusal changes the index").toBe(untouched);
  });

  it("rejects a write entry that omits its index or its submodule", async () => {
    const path = clone();
    const request = await stage(path);
    expect(request.operation.entries).toMatchObject([
      {
        kind: "ordinary",
        submodule: null,
        index: indexAt(path, "README.md"),
      },
    ]);
    const before = index(path);
    for (const field of ["index", "submodule"]) {
      const response = await post({
        ...request,
        operation: {
          kind: "stageFiles",
          entries: request.operation.entries.map((entry) =>
            Object.fromEntries(
              Object.entries(entry).filter(([key]) => key !== field),
            ),
          ),
        },
      });
      expect(
        { status: response.status, body: await response.json() },
        `a write entry without \`${field}\` is malformed`,
      ).toEqual({
        status: 400,
        body: {
          error: expect.stringMatching(
            new RegExp(`missing field \`${field}\``),
          ),
        },
      });
      expect(index(path)).toBe(before);
    }
    expect(porcelain(path)).toBe(" M README.md\n");
  });

  const statusOf = async (path: string) =>
    worktreeStatusEnvelope.parse(
      await (await post({ op: "worktreeStatus", path })).json(),
    ).data;
  const commitRequest = async (
    path: string,
    kind: "commit" | "amend" | "editMessage",
    message: string,
  ) => {
    const status = await statusOf(path);
    return {
      op: "write",
      path,
      operation:
        kind === "editMessage"
          ? { kind, message }
          : { kind, message, staged: status.stagedStamp },
      expect: { head: status.head },
    };
  };
  const head = (path: string) => git(path, "rev-parse", "HEAD").trim();
  const commitFailure = async (request: unknown) =>
    failure.parse(await (await post(request)).json()).error;

  it("commits the staged files, undoes to the parent with them staged, and redoes to the same commit", async () => {
    const path = clone();
    git(path, "add", "README.md");
    const parent = head(path);
    const applied = writeEnvelope.parse(
      await (
        await post(await commitRequest(path, "commit", "Update readme\n"))
      ).json(),
    ).data;
    const made = head(path);
    expect(git(path, "log", "-1", "--format=%s%n%P")).toBe(
      `Update readme\n${parent}\n`,
    );
    expect(porcelain(path)).toBe("");
    undoEnvelope.parse(
      await (await post({ op: "undo", path, id: applied.id })).json(),
    );
    expect(head(path)).toBe(parent);
    expect(porcelain(path)).toBe("M  README.md\n");
    redoEnvelope.parse(
      await (await post({ op: "redo", path, id: applied.id })).json(),
    );
    expect(head(path)).toBe(made);
    expect(porcelain(path)).toBe("");
  });

  it("amends with the staged files, keeping parents and author, and edits a message alone", async () => {
    const path = clone();
    const before = git(path, "log", "-1", "--format=%H%n%P%n%an <%ae> %ad");
    const [old, parents, author] = before.trim().split("\n");
    git(path, "add", "README.md");
    const amended = writeEnvelope.parse(
      await (
        await post(await commitRequest(path, "amend", "Amended\n"))
      ).json(),
    ).data;
    expect(git(path, "log", "-1", "--format=%s%n%P%n%an <%ae> %ad")).toBe(
      `Amended\n${parents}\n${author}\n`,
    );
    expect(porcelain(path)).toBe("");
    undoEnvelope.parse(
      await (await post({ op: "undo", path, id: amended.id })).json(),
    );
    expect(head(path)).toBe(old);
    expect(porcelain(path)).toBe("M  README.md\n");
    const tree = git(path, "rev-parse", "HEAD^{tree}");
    writeEnvelope.parse(
      await (
        await post(await commitRequest(path, "editMessage", "Reworded\n"))
      ).json(),
    );
    expect(git(path, "log", "-1", "--format=%s%n%P")).toBe(
      `Reworded\n${parents}\n`,
    );
    expect(git(path, "rev-parse", "HEAD^{tree}")).toBe(tree);
    expect(porcelain(path)).toBe("M  README.md\n");
  });

  it("makes a first commit and undoes it back to an unborn HEAD", async () => {
    const path = init();
    writeFileSync(join(path, "f"), "first\n");
    git(path, "add", "f");
    const applied = writeEnvelope.parse(
      await (await post(await commitRequest(path, "commit", "First\n"))).json(),
    ).data;
    expect(git(path, "log", "--format=%s %P")).toBe("First \n");
    undoEnvelope.parse(
      await (await post({ op: "undo", path, id: applied.id })).json(),
    );
    expect(() => git(path, "rev-parse", "-q", "--verify", "HEAD")).toThrow();
    expect(porcelain(path)).toBe("A  f\n");
  });

  it("refuses a stale staged list, nothing staged, a merge in progress, a failing hook, and a missing identity", async () => {
    const path = clone();
    const start = head(path);
    expect(
      (await commitFailure(await commitRequest(path, "commit", "A\n"))).kind,
    ).toBe("unchangedPath");
    git(path, "add", "README.md");
    const stale = await commitRequest(path, "commit", "A\n");
    writeFileSync(join(path, "other.txt"), "other\n");
    git(path, "add", "other.txt");
    expect((await commitFailure(stale)).kind).toBe("staleView");

    writeFileSync(join(path, ".git", "MERGE_HEAD"), `${start}\n`);
    const merging = await commitFailure(
      await commitRequest(path, "commit", "A\n"),
    );
    expect(merging.kind).toBe("conflict");
    expect(merging.message).toContain("merge");
    rmSync(join(path, ".git", "MERGE_HEAD"));

    const hooks = scratch();
    mkdirSync(hooks);
    writeFileSync(
      join(hooks, "pre-commit"),
      "#!/bin/sh\necho 'lint failed: TODO'\nexit 1\n",
      { mode: 0o755 },
    );
    git(path, "config", "core.hooksPath", hooks);
    const hook = await commitFailure(
      await commitRequest(path, "commit", "A\n"),
    );
    expect(hook.kind).toBe("hookFailed");
    expect("output" in hook && hook.output).toContain("lint failed: TODO");
    git(path, "config", "--unset", "core.hooksPath");

    git(path, "config", "user.name", "");
    expect(
      (await commitFailure(await commitRequest(path, "commit", "A\n"))).kind,
    ).toBe("missingIdentity");
    expect(head(path)).toBe(start);
  });

  it("rejects an unknown field in a commit", async () => {
    const path = clone();
    const request = await commitRequest(path, "commit", "A\n");
    expect(
      (
        await rejected({
          ...request,
          operation: { ...request.operation, extra: 1 },
        })
      ).status,
    ).toBe(400);
  });

  const discardRequest = async (path: string, paths: string[]) => {
    const status = await view(path);
    return {
      op: "write",
      path,
      operation: {
        kind: "discard",
        entries: status.entries.filter((entry) => paths.includes(entry.path)),
      },
      expect: { head: status.head },
    };
  };

  it("creates, renames, and deletes a branch, undoes each, and says what a branch is not merged into", async () => {
    const path = clone();
    const refs = () =>
      git(
        path,
        "for-each-ref",
        "--format=%(refname) %(objectname)",
        "refs/heads/",
      );
    const head = git(path, "rev-parse", "HEAD").trim();
    const theme = git(path, "rev-parse", "HEAD~1").trim();
    const expect_ = {
      head: {
        kind: "attached",
        reference: git(path, "symbolic-ref", "HEAD").trim(),
        oid: head,
      },
    };
    const branchWrite = (operation: unknown) => ({
      op: "write",
      path,
      operation,
      expect: expect_,
    });
    const step = async (op: "undo" | "redo", id: string) =>
      (op === "undo" ? undoEnvelope : redoEnvelope).parse(
        await (await post({ op, path, id })).json(),
      ).data;
    const before = refs();
    const create = {
      kind: "createBranch",
      name: "topic",
      at: { kind: "commit", oid: theme },
    };
    const created = writeEnvelope.parse(
      await (await post(branchWrite(create))).json(),
    ).data;
    expect(created.operation).toEqual(create);
    expect(git(path, "rev-parse", "topic").trim()).toBe(theme);
    const rename = {
      kind: "renameBranch",
      branch: { reference: "refs/heads/topic", oid: theme },
      to: "feat/topic",
    };
    const renamed = writeEnvelope.parse(
      await (await post(branchWrite(rename))).json(),
    ).data;
    expect(git(path, "rev-parse", "feat/topic").trim()).toBe(theme);
    const merged = answer("branchMerged", branchMergedSchema).strict();
    expect(
      merged.parse(
        await (
          await post({
            op: "branchMerged",
            path,
            branch: { reference: "refs/heads/feat/topic", oid: theme },
          })
        ).json(),
      ).data,
    ).toEqual({ head: true, upstream: null });
    const deleted = writeEnvelope.parse(
      await (
        await post(
          branchWrite({
            kind: "deleteBranch",
            branch: { reference: "refs/heads/feat/topic", oid: theme },
          }),
        )
      ).json(),
    ).data;
    expect(refs()).toBe(before);
    for (const applied of [deleted, renamed, created])
      expect(await step("undo", applied.id)).toEqual(applied);
    expect(refs()).toBe(before);
    for (const applied of [created, renamed])
      expect(await step("redo", applied.id)).toEqual(applied);
    expect(git(path, "rev-parse", "feat/topic").trim()).toBe(theme);

    const stale = failure.parse(
      await (
        await post(
          branchWrite({
            kind: "deleteBranch",
            branch: { reference: "refs/heads/feat/topic", oid: head },
          }),
        )
      ).json(),
    );
    expect(stale.error).toMatchObject({
      kind: "staleView",
      reason: "branchChanged",
    });
    const invalid = failure.parse(
      await (await post(branchWrite({ ...create, name: "bad..name" }))).json(),
    );
    expect(invalid.error).toEqual({
      kind: "invalidRef",
      message: "'bad..name' is not a valid branch name.",
    });
  });

  it("creates a lightweight and an annotated tag, deletes an annotated one, and undoes and redoes each", async () => {
    const path = clone();
    const head = git(path, "rev-parse", "HEAD").trim();
    const tags = () =>
      git(
        path,
        "for-each-ref",
        "--format=%(refname) %(objectname)",
        "refs/tags/",
      );
    const tagWrite = (operation: object) => ({
      op: "write",
      path,
      operation,
      expect: {
        head: {
          kind: "attached",
          reference: git(path, "symbolic-ref", "HEAD").trim(),
          oid: head,
        },
      },
    });
    const written = async (operation: object) => {
      const applied = writeEnvelope.parse(
        await (await post(tagWrite(operation))).json(),
      ).data;
      expect(applied).toEqual({
        id: expect.any(String),
        root: path,
        operation,
      });
      return applied;
    };
    const step = async (op: "undo" | "redo", id: string) =>
      (op === "undo" ? undoEnvelope : redoEnvelope).parse(
        await (await post({ op, path, id })).json(),
      ).data;
    const refusal = async (operation: object) =>
      failure.parse(await (await post(tagWrite(operation))).json()).error;
    const kind = (tag: string) => git(path, "cat-file", "-t", tag).trim();
    const before = tags();

    const light = await written({
      kind: "createTag",
      name: "v0.2.0",
      at: head,
      message: null,
    });
    expect(kind("v0.2.0")).toBe("commit");
    expect(git(path, "rev-parse", "v0.2.0").trim()).toBe(head);
    const annotated = await written({
      kind: "createTag",
      name: "v0.3.0",
      at: head,
      message: "Third release\n",
    });
    expect(kind("v0.3.0")).toBe("tag");
    const body = git(path, "cat-file", "-p", "v0.3.0");
    expect(body).toContain(`object ${head}\n`);
    expect(body).toContain("tagger Ada <ada@example.test>");
    expect(body.endsWith("\n\nThird release\n")).toBe(true);
    const made = tags();
    for (const applied of [annotated, light])
      expect(await step("undo", applied.id)).toEqual(applied);
    expect(tags()).toBe(before);
    for (const applied of [light, annotated])
      expect(await step("redo", applied.id)).toEqual(applied);
    expect(tags()).toBe(made);

    const object = git(path, "rev-parse", "refs/tags/v0.1.0").trim();
    expect(kind(object)).toBe("tag");
    const deleted = await written({
      kind: "deleteTag",
      tag: { reference: "refs/tags/v0.1.0", oid: object },
    });
    expect(git(path, "for-each-ref", "refs/tags/v0.1.0")).toBe("");
    expect(await step("undo", deleted.id)).toEqual(deleted);
    expect(git(path, "rev-parse", "refs/tags/v0.1.0").trim()).toBe(object);
    expect(tags()).toBe(made);

    expect(
      await refusal({
        kind: "createTag",
        name: "v0..1",
        at: head,
        message: null,
      }),
    ).toEqual({
      kind: "invalidRef",
      message: "'v0..1' is not a valid tag name.",
    });
    git(path, "tag", "-f", "v0.1.0", "HEAD");
    const moved = tags();
    expect(
      await refusal({
        kind: "deleteTag",
        tag: { reference: "refs/tags/v0.1.0", oid: object },
      }),
    ).toEqual({
      kind: "staleView",
      reason: "tagChanged",
      message:
        "v0.1.0 no longer points where L1 Git showed, so nothing changed. Refresh and try again.",
    });
    expect(
      (
        await rejected(
          tagWrite({
            kind: "createTag",
            name: "v0.4.0",
            at: head,
            message: null,
            extra: 1,
          }),
        )
      ).status,
    ).toBe(400);
    expect(tags(), "no refusal changes a tag").toBe(moved);
  });

  it("checks out a local branch, a commit, and a remote branch it creates, and undoes each", async () => {
    const path = clone();
    const main = git(path, "rev-parse", "HEAD").trim();
    const merge = git(path, "rev-parse", "HEAD~1").trim();
    const history = git(path, "rev-parse", "origin/feat/history").trim();
    git(path, "branch", "topic", merge);
    const onMain = {
      kind: "attached",
      reference: "refs/heads/main",
      oid: main,
    };
    const checkout = (target: unknown) => ({
      op: "write",
      path,
      operation: { kind: "checkout", target },
      expect: { head: onMain },
    });
    const written = async (request: ReturnType<typeof checkout>) => {
      const applied = writeEnvelope.parse(
        await (await post(request)).json(),
      ).data;
      expect(applied).toEqual({
        id: expect.any(String),
        root: path,
        operation: request.operation,
      });
      return applied;
    };
    const step = async (op: "undo" | "redo", id: string) =>
      (op === "undo" ? undoEnvelope : redoEnvelope).parse(
        await (await post({ op, path, id })).json(),
      ).data;
    const headName = () =>
      git(path, "rev-parse", "--symbolic-full-name", "HEAD").trim();
    const tracking = () =>
      git(path, "config", "--local", "--list")
        .split("\n")
        .filter((line) => line.startsWith("branch.feat/history."))
        .sort();
    const tracksOrigin = [
      "branch.feat/history.merge=refs/heads/feat/history",
      "branch.feat/history.remote=origin",
    ];

    const local = await written(
      checkout({ kind: "local", reference: "refs/heads/topic", oid: merge }),
    );
    expect(headName()).toBe("refs/heads/topic");
    expect(porcelain(path)).toBe(" M README.md\n");
    expect(await step("undo", local.id)).toEqual(local);
    expect(headName()).toBe("refs/heads/main");

    const detached = await written(checkout({ kind: "commit", oid: merge }));
    expect(headName()).toBe("HEAD");
    expect(git(path, "rev-parse", "HEAD").trim()).toBe(merge);
    expect(await step("undo", detached.id)).toEqual(detached);
    expect(headName()).toBe("refs/heads/main");

    expect(git(path, "for-each-ref", "refs/heads/feat/history")).toBe("");
    const remote = await written(
      checkout({
        kind: "remote",
        reference: "refs/remotes/origin/feat/history",
        oid: history,
      }),
    );
    expect(headName()).toBe("refs/heads/feat/history");
    expect(git(path, "rev-parse", "refs/heads/feat/history").trim()).toBe(
      history,
    );
    expect(tracking()).toEqual(tracksOrigin);
    expect(await step("undo", remote.id)).toEqual(remote);
    expect(headName()).toBe("refs/heads/main");
    expect(git(path, "for-each-ref", "refs/heads/feat/history")).toBe("");
    expect(tracking()).toEqual([]);
    expect(git(path, "rev-parse", "HEAD").trim()).toBe(main);
    expect(porcelain(path)).toBe(" M README.md\n");
    expect(await step("redo", remote.id)).toEqual(remote);
    expect(headName()).toBe("refs/heads/feat/history");
    expect(tracking()).toEqual(tracksOrigin);

    expect(
      (await rejected(checkout({ kind: "commit", oid: merge, extra: 1 })))
        .status,
    ).toBe(400);
    expect(headName()).toBe("refs/heads/feat/history");
  });

  it("reviews, creates, and removes a worktree for a remote branch, keeping the branch it made", async () => {
    const path = clone();
    const history = git(path, "rev-parse", "origin/feat/history").trim();
    const source = {
      kind: "remote",
      reference: "refs/remotes/origin/feat/history",
      oid: history,
    };
    const review = answer("worktreeReview", worktreeReviewSchema)
      .strict()
      .parse(
        await (await post({ op: "worktreeReview", path, source })).json(),
      ).data;
    const folder = join(
      path,
      "..",
      ".worktrees",
      `${path.split("/").at(-1)}-feat-history`,
    );
    expect(review).toEqual({
      folder,
      branch: {
        kind: "new",
        reference: "refs/heads/feat/history",
        upstream: "refs/remotes/origin/feat/history",
      },
    });

    const created = answer("createWorktree", newWorktreeSchema)
      .strict()
      .parse(
        await (
          await post({ op: "createWorktree", path, source, folder })
        ).json(),
      ).data;
    expect(created).toEqual({
      root: folder,
      name: folder.split("/").at(-1),
      trouble: null,
    });
    expect(git(folder, "symbolic-ref", "HEAD").trim()).toBe(
      "refs/heads/feat/history",
    );
    const listed = snapshotEnvelope.parse(
      await (
        await post({ op: "snapshot", history: HISTORY_PAGE, path })
      ).json(),
    ).data.worktrees;
    expect(
      listed.map(({ root, current, main }) => ({ root, current, main })),
    ).toEqual([
      { root: path, current: true, main: true },
      { root: folder, current: false, main: false },
    ]);
    expect(
      await historyEnvelope.parse(
        await (await post({ op: "undoHistory", path })).json(),
      ).data.undo,
    ).toBeNull();

    const busy = join(fixture.root, `${path.split("/").at(-1)} busy`);
    mkdirSync(busy);
    writeFileSync(join(busy, "notes.txt"), "mine\n");
    expect(
      failure.parse(
        await (
          await post({ op: "createWorktree", path, source, folder: busy })
        ).json(),
      ).error.kind,
    ).toBe("unsupportedPath");

    expect(
      await (
        await post({ op: "removeWorktree", path, worktree: folder })
      ).json(),
    ).toEqual({ ok: true, op: "removeWorktree" });
    expect(existsSync(folder)).toBe(false);
    expect(git(path, "rev-parse", "refs/heads/feat/history").trim()).toBe(
      history,
    );
  });

  it("tries a pull request on pr/<number> in a worktree of its own, then removes both", async () => {
    const path = clone();
    const url = "https://github.com/octo/app.git";
    git(path, "config", "remote.origin.url", url);
    git(path, "config", `url.${fixture.repository}.insteadOf`, url);
    const oid = git(path, "rev-parse", "origin/feat/history").trim();
    const pull = {
      github: { host: "github.com", owner: "octo", repo: "app" },
      number: 7,
    };
    const head = {
      reference: "refs/heads/feat/history",
      oid,
      from: { kind: "same", edits: true },
    };
    const copy = async (op: string, fields: Record<string, unknown> = {}) =>
      answer(op, pullCheckoutSchema)
        .strict()
        .parse(await (await post({ op, path, pull, head, ...fields })).json())
        .data;
    const folder = join(
      path,
      "..",
      ".worktrees",
      `${path.split("/").at(-1)}-pr-7`,
    );
    const absent = await copy("pullCheckout");
    expect(absent).toEqual({
      kind: "absent",
      branch: "refs/heads/pr/7",
      plan: {
        folder,
        pushes: {
          kind: "toPullRequest",
          remote: "origin",
          destination: "refs/heads/feat/history",
          addsRemote: false,
        },
      },
    });

    expect(await copy("tryPullRequest", { folder })).toEqual({
      kind: "ready",
      branch: "refs/heads/pr/7",
      tip: oid,
      relation: { kind: "upToDate" },
      worktree: {
        root: folder,
        name: folder.split("/").at(-1),
        main: false,
        changes: { kind: "clean" },
      },
    });
    expect(git(folder, "rev-parse", "--abbrev-ref", "@{upstream}").trim()).toBe(
      "origin/feat/history",
    );
    expect(git(path, "symbolic-ref", "HEAD").trim()).toBe("refs/heads/main");
    expect(readFileSync(join(path, "README.md"), "utf8")).toBe(
      "# L1 demo\n\nEdited.\n",
    );

    expect(await copy("removePullRequest", { seen: oid })).toEqual(absent);
    expect(existsSync(folder)).toBe(false);
    expect(
      spawnSync(
        "git",
        ["-C", path, "rev-parse", "--verify", "--quiet", "refs/heads/pr/7"],
        { env },
      ).status,
    ).not.toBe(0);
  });

  it("discards a tracked and an untracked file, undoes them byte for byte, and redoes them", async () => {
    const path = clone();
    writeFileSync(join(path, "notes.txt"), "untracked\n");
    chmodSync(join(path, "README.md"), 0o600);
    const request = await discardRequest(path, ["README.md", "notes.txt"]);
    const applied = writeEnvelope.parse(
      await (await post(request)).json(),
    ).data;
    expect(applied).toEqual({
      id: expect.any(String),
      root: path,
      operation: request.operation,
    });
    expect(porcelain(path)).toBe("");
    expect(readdirSync(path)).not.toContain("notes.txt");

    undoEnvelope.parse(
      await (await post({ op: "undo", path, id: applied.id })).json(),
    );
    expect(readFileSync(join(path, "README.md"), "utf8")).toBe(
      "# L1 demo\n\nEdited.\n",
    );
    expect(readFileSync(join(path, "notes.txt"), "utf8")).toBe("untracked\n");
    expect(statSync(join(path, "README.md")).mode & 0o777).toBe(0o600);
    expect(porcelain(path)).toBe(" M README.md\n?? notes.txt\n");

    redoEnvelope.parse(
      await (await post({ op: "redo", path, id: applied.id })).json(),
    );
    expect(porcelain(path)).toBe("");
  });

  it("refuses a stale view, a nested repository, and an unknown field in a discard", async () => {
    const path = clone();
    const request = await discardRequest(path, ["README.md"]);
    git(path, "add", "README.md");
    expect(failure.parse(await (await post(request)).json()).error).toEqual({
      kind: "staleView",
      reason: "pathChanged",
      message: expect.any(String),
    });
    expect(porcelain(path)).toBe("M  README.md\n");

    init(join(path, "nested"));
    const nested = await discardRequest(path, ["nested/"]);
    expect(nested.operation.entries).toHaveLength(1);
    expect(failure.parse(await (await post(nested)).json()).error).toEqual({
      kind: "unsupportedPath",
      message: expect.stringContaining("nested repository"),
    });
    expect(
      (
        await rejected({
          ...nested,
          operation: { ...nested.operation, extra: 1 },
        })
      ).status,
    ).toBe(400);
  });

  const numbered = (count: number) =>
    Array.from({ length: count }, (_, at) => `line ${at + 1}\n`).join("");
  const edited = (text: string, lines: Record<number, string>) =>
    text
      .split(/(?<=\n)/)
      .map((line, at) => lines[at + 1] ?? line)
      .join("");
  const threeHunks = edited(numbered(30), {
    3: "line 3 changed\n",
    15: "line 15 changed\n",
    27: "line 27 changed\n",
  });
  const shownPatch = async (
    path: string,
    file: string,
    side: "staged" | "unstaged",
  ) => {
    const patch = worktreePatchEnvelope.parse(
      await (await post({ op: "worktreePatch", path, file, side })).json(),
    ).data;
    if (patch.kind !== "diff" || patch.diff.kind !== "text")
      throw new Error(`${file} has no text patch on its ${side} side`);
    return patch.diff.patch;
  };
  const partWrite = async (
    path: string,
    operation: Record<string, unknown> & { kind: string; path: string },
  ) => {
    const side = operation.kind.startsWith("unstage") ? "staged" : "unstaged";
    return {
      op: "write",
      path,
      operation: {
        ...operation,
        shown: await shownPatch(path, operation.path, side),
      },
      expect: { head: (await view(path)).head },
    };
  };
  const staged = (path: string, file: string) => git(path, "show", `:${file}`);

  it("stages, unstages, and discards a hunk and chosen lines, and undoes each", async () => {
    const path = committed({ "f.txt": numbered(30) });
    writeFileSync(join(path, "f.txt"), threeHunks);
    await roundTrip(
      await partWrite(path, { kind: "stageHunk", path: "f.txt", hunk: 1 }),
      () =>
        expect(staged(path, "f.txt")).toBe(
          edited(numbered(30), { 15: "line 15 changed\n" }),
        ),
    );
    await roundTrip(
      await partWrite(path, {
        kind: "stageLines",
        path: "f.txt",
        lines: [
          { side: "deletions", line: 27 },
          { side: "additions", line: 27 },
        ],
      }),
      () =>
        expect(staged(path, "f.txt")).toBe(
          edited(numbered(30), { 27: "line 27 changed\n" }),
        ),
    );

    git(path, "add", "f.txt");
    await roundTrip(
      await partWrite(path, { kind: "unstageHunk", path: "f.txt", hunk: 2 }),
      () =>
        expect(staged(path, "f.txt")).toBe(
          edited(threeHunks, { 27: "line 27\n" }),
        ),
    );
    await roundTrip(
      await partWrite(path, {
        kind: "unstageLines",
        path: "f.txt",
        lines: [
          { side: "deletions", line: 3 },
          { side: "additions", line: 3 },
        ],
      }),
      () =>
        expect(staged(path, "f.txt")).toBe(
          edited(threeHunks, { 3: "line 3\n" }),
        ),
    );
    git(path, "reset", "--quiet");

    const discard = await partWrite(path, {
      kind: "discardHunk",
      path: "f.txt",
      hunk: 0,
    });
    const applied = writeEnvelope.parse(
      await (await post(discard)).json(),
    ).data;
    expect(applied.operation).toEqual(discard.operation);
    expect(readFileSync(join(path, "f.txt"), "utf8")).toBe(
      edited(threeHunks, { 3: "line 3\n" }),
    );
    undoEnvelope.parse(
      await (await post({ op: "undo", path, id: applied.id })).json(),
    );
    expect(readFileSync(join(path, "f.txt"), "utf8")).toBe(threeHunks);

    writeFileSync(join(path, "new.txt"), "one\ntwo\nthree\n");
    const lines = await partWrite(path, {
      kind: "discardLines",
      path: "new.txt",
      lines: [{ side: "additions", line: 2 }],
    });
    const removed = writeEnvelope.parse(await (await post(lines)).json()).data;
    expect(readFileSync(join(path, "new.txt"), "utf8")).toBe("one\nthree\n");
    expect(porcelain(path)).toBe(" M f.txt\n?? new.txt\n");
    undoEnvelope.parse(
      await (await post({ op: "undo", path, id: removed.id })).json(),
    );
    expect(readFileSync(join(path, "new.txt"), "utf8")).toBe(
      "one\ntwo\nthree\n",
    );
    expect(
      historyEnvelope.parse(
        await (await post({ op: "undoHistory", path })).json(),
      ).data.redo,
    ).toEqual(removed);
  });

  it("refuses a hunk write whose shown patch is stale, and an unknown field", async () => {
    const path = committed({ "f.txt": numbered(30) });
    writeFileSync(join(path, "f.txt"), threeHunks);
    const request = await partWrite(path, {
      kind: "stageHunk",
      path: "f.txt",
      hunk: 1,
    });
    writeFileSync(join(path, "f.txt"), `inserted\n${threeHunks}`);
    const before = index(path);
    expect(failure.parse(await (await post(request)).json()).error).toEqual({
      kind: "staleView",
      reason: "pathChanged",
      message: "This file changed. Refresh to see its current diff.",
    });
    expect(index(path)).toBe(before);
    expect(
      (
        await rejected({
          ...request,
          operation: { ...request.operation, side: "unstaged" },
        })
      ).status,
    ).toBe(400);
  });

  it("stages a hunk of a 900 KiB patch and answers 400 naming the size of a 5 MiB body", async () => {
    const wide = `start\n${Array.from(
      { length: 15_000 },
      (_, at) => `line ${String(at).padStart(6, "0")} ${"x".repeat(50)}\n`,
    ).join("")}`;
    const path = committed({ "big.txt": "start\n" });
    writeFileSync(join(path, "big.txt"), wide);
    const request = await partWrite(path, {
      kind: "stageHunk",
      path: "big.txt",
      hunk: 0,
    });
    expect(request.operation.shown.length).toBeGreaterThan(900 * 1024);
    writeEnvelope.parse(await (await post(request)).json());
    expect(staged(path, "big.txt")).toBe(wide);

    const tooLarge = await rejected({
      ...request,
      operation: { ...request.operation, shown: "x".repeat(5 * 1024 * 1024) },
    });
    expect(tooLarge.status).toBe(400);
    expect(tooLarge.error).toMatch(
      /^The request body is \d+ bytes, over the 4194304-byte limit\.$/,
    );
  });
});

describe("real Rust fetch and fast-forward contract", () => {
  const env = Object.fromEntries(
    Object.entries(process.env).filter(([key]) => !key.startsWith("GIT_")),
  );
  const git = (path: string, ...args: string[]) =>
    execFileSync("git", ["-C", path, ...args], {
      encoding: "utf8",
      env,
    }).trim();
  const state = (overview: RepositoryOverview, name: string) =>
    overview.branches.find((branch) => branch.name === name)?.state;

  it("reads local refs, fetches, fast-forwards only the ready branch, and skips the rest", async () => {
    const { sync } = fixture;
    const repository = realpathSync(sync.repository);
    const dirty = realpathSync(sync.dirty);
    const main = git(repository, "rev-parse", "main");
    const develop = git(repository, "rev-parse", "develop");
    const diverged = git(repository, "rev-parse", "feat/diverged");
    const theirs = (branch: string) =>
      git(sync.colleague, "rev-parse", `origin/${branch}`);

    const local = overviewEnvelope.parse(
      await (
        await post({ op: "overview", path: sync.repository, mode: "local" })
      ).json(),
    ).data;
    expect(local.root).toBe(repository);
    expect(local.commonDir).toBe(join(repository, ".git"));
    expect(local.name).toBe("sync-demo");
    expect(local.fetch).toBeNull();
    expect(
      local.branches.map(({ name, role, checkedOutAt, state }) => ({
        name,
        role,
        checkedOutAt,
        state,
      })),
    ).toEqual([
      {
        name: "develop",
        role: "mainline",
        checkedOutAt: dirty,
        state: { kind: "upToDate", upstream: "refs/remotes/origin/develop" },
      },
      {
        name: "feat/diverged",
        role: "other",
        checkedOutAt: null,
        state: {
          kind: "ahead",
          upstream: "refs/remotes/origin/feat/diverged",
          ahead: 1,
        },
      },
      {
        name: "main",
        role: "default",
        checkedOutAt: repository,
        state: { kind: "upToDate", upstream: "refs/remotes/origin/main" },
      },
    ]);

    const fetched = overviewEnvelope.parse(
      await (
        await post({ op: "overview", path: sync.repository, mode: "remote" })
      ).json(),
    ).data;
    expect(fetched.fetch?.changed).toBe(true);
    expect(fetched.fetch?.coalesced).toBe(false);
    expect(fetched.fetch?.remotes).toEqual([
      { remote: "github", outcome: { kind: "skipped" } },
      { remote: "origin", outcome: { kind: "fetched" } },
    ]);
    expect(state(fetched, "main")).toEqual({
      kind: "behind",
      upstream: "refs/remotes/origin/main",
      target: theirs("main"),
      behind: 1,
      blocker: null,
    });
    expect(state(fetched, "develop")).toEqual({
      kind: "behind",
      upstream: "refs/remotes/origin/develop",
      target: theirs("develop"),
      behind: 1,
      blocker: { kind: "dirty", worktree: dirty },
    });
    expect(state(fetched, "feat/diverged")).toEqual({
      kind: "diverged",
      upstream: "refs/remotes/origin/feat/diverged",
      ahead: 1,
      behind: 1,
    });
    expect(readyAdvances(fetched)).toEqual([
      { reference: "refs/heads/main", from: main, to: theirs("main") },
    ]);

    const updated = fastForwardEnvelope.parse(
      await (
        await post({
          op: "fastForward",
          path: sync.repository,
          advances: [
            ...readyAdvances(fetched),
            {
              reference: "refs/heads/develop",
              from: develop,
              to: theirs("develop"),
            },
            {
              reference: "refs/heads/feat/diverged",
              from: diverged,
              to: theirs("feat/diverged"),
            },
          ],
        })
      ).json(),
    ).data;
    expect(updated.outcomes).toEqual([
      {
        kind: "advanced",
        reference: "refs/heads/main",
        from: main,
        to: theirs("main"),
      },
      {
        kind: "skipped",
        reference: "refs/heads/develop",
        reason: { kind: "dirty", worktree: dirty },
      },
      {
        kind: "skipped",
        reference: "refs/heads/feat/diverged",
        reason: { kind: "notBehind" },
      },
    ]);
    expect(state(updated.overview, "main")).toEqual({
      kind: "upToDate",
      upstream: "refs/remotes/origin/main",
    });
    expect(git(repository, "rev-parse", "HEAD")).toBe(theirs("main"));
    expect(git(repository, "status", "--porcelain")).toBe("");
    expect(git(repository, "rev-parse", "develop")).toBe(develop);
    expect(git(repository, "rev-parse", "feat/diverged")).toBe(diverged);
    expect(git(dirty, "status", "--porcelain")).toBe("M README.md");
  });

  it("fetches the reader fixture without contacting GitHub", async () => {
    const fetched = overviewEnvelope.parse(
      await (
        await post({ op: "overview", path: fixture.repository, mode: "remote" })
      ).json(),
    ).data;
    expect(fetched.fetch?.remotes).toEqual([
      { remote: "github", outcome: { kind: "skipped" } },
      { remote: "origin", outcome: { kind: "fetched" } },
    ]);
    expect(pullRepository(fetched.remotes, ["github.com"])).toEqual({
      host: "github.com",
      owner: "l1-family",
      repo: "l1-git",
    });
  });

  it("rejects other origins and unexpected fields on fetch and fast-forward", async () => {
    const cases = [
      {
        body: { op: "overview", path: fixture.sync.repository, mode: "local" },
        error: "unknown field `unexpected`, expected `path` or `mode`",
      },
      {
        body: {
          op: "fastForward",
          path: fixture.sync.repository,
          advances: [],
        },
        error: "unknown field `unexpected`, expected `path` or `advances`",
      },
    ];
    for (const { body, error } of cases) {
      const foreign = await post(body, "https://example.test");
      expect(foreign.status).toBe(403);
      expect(foreign.headers.get("access-control-allow-origin")).toBeNull();
      expect(await rejected({ ...body, unexpected: true })).toEqual({
        status: 400,
        error,
      });
    }
    expect(
      (
        await post({
          op: "fastForward",
          path: fixture.sync.repository,
          advances: [
            {
              reference: "refs/remotes/origin/main",
              from: "a".repeat(40),
              to: "b".repeat(40),
            },
          ],
        })
      ).status,
    ).toBe(400);
  });

  it("answers reads while another request waits on a slow fetch", async () => {
    const slow = join(fixture.root, "sync-slow");
    git(fixture.root, "clone", "--quiet", fixture.sync.remote, slow);
    const uploadPack = join(fixture.root, "slow-upload-pack");
    writeFileSync(
      uploadPack,
      '#!/bin/sh\nsleep 2\nexec git upload-pack "$@"\n',
    );
    chmodSync(uploadPack, 0o755);
    git(slow, "config", "remote.origin.uploadpack", uploadPack);

    const started = performance.now();
    const fetching = post({ op: "overview", path: slow, mode: "remote" }).then(
      async (response) => ({
        overview: overviewEnvelope.parse(await response.json()).data,
        finishedAt: performance.now(),
      }),
    );
    await setTimeout(200);
    const read = snapshotEnvelope.parse(
      await (
        await post({
          op: "snapshot",
          history: HISTORY_PAGE,
          path: fixture.repository,
        })
      ).json(),
    ).data;
    const readFinishedAt = performance.now();
    const fetched = await fetching;
    expect(read.name).toBe("l1-demo");
    expect(fetched.overview.fetch?.remotes).toEqual([
      { remote: "origin", outcome: { kind: "fetched" } },
    ]);
    expect(fetched.finishedAt - started).toBeGreaterThanOrEqual(2000);
    expect(fetched.finishedAt - readFinishedAt).toBeGreaterThan(500);
  });
});

describe("real Rust read deadlines", () => {
  it("returns timedOut for a commit read that hangs and still reads other commits", async () => {
    const snapshot = snapshotEnvelope.parse(
      await (
        await post({
          op: "snapshot",
          history: HISTORY_PAGE,
          path: fixture.repository,
        })
      ).json(),
    ).data;
    const [slow, other] = snapshot.commits;
    if (!slow || !other) throw new Error("The fixture needs two commits");
    const real = execFileSync("which", ["git"], { encoding: "utf8" }).trim();
    const bin = join(fixture.root, "slow-git-bin");
    const masks = join(fixture.root, "slow-git-masks");
    mkdirSync(bin);
    writeFileSync(
      join(bin, "git"),
      `#!/bin/sh\nfor arg in "$@"; do [ "$arg" = ${slow.oid} ] && { perl -MPOSIX -e 'my $s = POSIX::SigSet->new; sigprocmask(SIG_BLOCK, POSIX::SigSet->new, $s); print join(",", grep { $s->ismember($_) } 1, 2, 15), "\\n"' >> '${masks}'; exec sleep 30; }; done\nexec '${real}' "$@"\n`,
    );
    chmodSync(join(bin, "git"), 0o755);
    const slowBridge = await startBridge({
      PATH: `${bin}:${process.env.PATH ?? ""}`,
      L1GIT_READ_DEADLINE_MS: "1000",
    });
    const read = async (oid: string) =>
      (
        await fetch(`${slowBridge.endpoint}/api/run`, {
          method: "POST",
          headers: { "Content-Type": "application/json", Origin: origin },
          body: JSON.stringify({
            op: "commitDetail",
            path: fixture.repository,
            comparison: single(oid),
          }),
        })
      ).json();
    try {
      const started = performance.now();
      const failed = z
        .object({ ok: z.literal(false), error: repositoryErrorSchema })
        .strict()
        .parse(await read(slow.oid));
      const elapsed = performance.now() - started;
      expect(failed.error).toEqual({
        kind: "timedOut",
        message:
          "Reading this commit took longer than 1 s, so L1 Git stopped Git. Retry. If it happens again, check for a slow disk or a Git filter that does not finish.",
      });
      expect(readFileSync(masks, "utf8")).toBe("\n");
      expect(elapsed).toBeGreaterThanOrEqual(1000);
      expect(elapsed).toBeLessThan(2000);
      const detail = answer("commitDetail", detailSchema).parse(
        await read(other.oid),
      ).data;
      expect(detail.target).toMatchObject({
        kind: "commit",
        commit: { oid: other.oid },
      });
    } finally {
      slowBridge.bridge.kill();
      await once(slowBridge.bridge, "exit");
    }
  }, 20_000);

  it("stops a hung read's Git when the bridge gets Ctrl-C", async () => {
    const snapshot = snapshotEnvelope.parse(
      await (
        await post({
          op: "snapshot",
          history: HISTORY_PAGE,
          path: fixture.repository,
        })
      ).json(),
    ).data;
    const slow = snapshot.commits[2];
    if (!slow) throw new Error("The fixture needs three commits");
    const real = execFileSync("which", ["git"], { encoding: "utf8" }).trim();
    const bin = join(fixture.root, "hung-git-bin");
    const pids = join(fixture.root, "hung-git-pids");
    mkdirSync(bin);
    writeFileSync(
      join(bin, "git"),
      `#!/bin/sh\nfor arg in "$@"; do [ "$arg" = ${slow.oid} ] && { echo $$ >> '${pids}'; exec sleep 60; }; done\nexec '${real}' "$@"\n`,
    );
    chmodSync(join(bin, "git"), 0o755);
    const alive = (pid: number) => {
      try {
        process.kill(pid, 0);
        return true;
      } catch {
        return false;
      }
    };
    const hungBridge = await startBridge({
      PATH: `${bin}:${process.env.PATH ?? ""}`,
    });
    let pid = Number.NaN;
    try {
      void fetch(`${hungBridge.endpoint}/api/run`, {
        method: "POST",
        headers: { "Content-Type": "application/json", Origin: origin },
        body: JSON.stringify({
          op: "commitDetail",
          path: fixture.repository,
          comparison: single(slow.oid),
        }),
      }).catch(() => undefined);
      for (let attempt = 0; attempt < 100 && Number.isNaN(pid); attempt++) {
        await setTimeout(50);
        try {
          pid = Number.parseInt(readFileSync(pids, "utf8"), 10);
        } catch {
          pid = Number.NaN;
        }
      }
      expect(pid).toBeGreaterThan(1);
      expect(alive(pid)).toBe(true);
      const exited = once(hungBridge.bridge, "exit");
      const interrupted = performance.now();
      hungBridge.bridge.kill("SIGINT");
      expect(await exited).toEqual([null, "SIGINT"]);
      expect(performance.now() - interrupted).toBeLessThan(1000);
      for (let attempt = 0; attempt < 20 && alive(pid); attempt++)
        await setTimeout(25);
      expect(alive(pid)).toBe(false);
    } finally {
      if (
        hungBridge.bridge.exitCode === null &&
        hungBridge.bridge.signalCode === null
      ) {
        hungBridge.bridge.kill("SIGKILL");
        await once(hungBridge.bridge, "exit");
      }
      const ownSleep =
        Number.isInteger(pid) &&
        pid > 1 &&
        alive(pid) &&
        execFileSync("ps", ["-o", "command=", "-p", String(pid)], {
          encoding: "utf8",
        }).trim() === "sleep 60";
      if (ownSleep) process.kill(pid, "SIGKILL");
    }
  }, 20_000);
});

describe("real Rust prepared current-branch push contract", () => {
  const env = Object.fromEntries(
    Object.entries(process.env).filter(([key]) => !key.startsWith("GIT_")),
  );
  const git = (path: string, ...args: string[]) =>
    execFileSync("git", ["-C", path, ...args], {
      encoding: "utf8",
      env,
    }).trim();
  const prepare = async (path: string) =>
    answer("preparePush", pushAvailabilitySchema).parse(
      await (await post({ op: "preparePush", path })).json(),
    ).data;
  const push = async (path: string, intent: unknown) =>
    answer("push", pushReportSchema).parse(
      await (await post({ op: "push", path, intent })).json(),
    ).data;
  const refs = (path: string) =>
    git(path, "for-each-ref", "--format=%(refname) %(objectname)");
  const local = (path: string) => ({
    head: git(path, "rev-parse", "HEAD"),
    index: git(path, "ls-files", "-s"),
    file: readFileSync(join(path, "f"), "utf8"),
  });

  it("publishes only the reviewed upstream and refreshes outgoing counts without a fetch", async () => {
    const path = join(fixture.root, "push-contract");
    const remote = join(fixture.root, "push-contract.git");
    git(fixture.root, "init", "--initial-branch=main", path);
    git(fixture.root, "init", "--bare", remote);
    git(path, "config", "core.hooksPath", "/dev/null");
    writeFileSync(join(path, "f"), "one\n");
    git(path, "add", "f");
    git(
      path,
      "-c",
      "user.name=Ada",
      "-c",
      "user.email=ada@example.test",
      "commit",
      "-m",
      "one",
    );
    git(path, "remote", "add", "origin", remote);
    git(path, "push", "origin", "HEAD:refs/heads/reviewed");
    git(path, "config", "branch.main.remote", "origin");
    git(path, "config", "branch.main.merge", "refs/heads/reviewed");
    const beforeRemote = refs(remote);
    const initial = git(path, "rev-parse", "HEAD");
    git(
      path,
      "-c",
      "user.name=Ada",
      "-c",
      "user.email=ada@example.test",
      "commit",
      "--allow-empty",
      "-m",
      "two",
    );
    const expected = git(path, "rev-parse", "HEAD");
    writeFileSync(join(path, "f"), "dirty\n");
    const before = local(path);
    const history = await (await post({ op: "undoHistory", path })).json();
    const prepared = await prepare(path);
    expect(prepared.kind).toBe("ready");
    if (prepared.kind !== "ready")
      throw new Error("Expected configured upstream");
    expect(prepared.intent).toMatchObject({
      branch: "refs/heads/main",
      source: expected,
      remote: "origin",
      destination: "refs/heads/reviewed",
    });
    const report = await push(path, prepared.intent);
    expect(report.outcome.kind).toBe("pushed");
    expect(report.refresh.kind).toBe("refreshed");
    if (report.refresh.kind === "refreshed")
      expect(
        report.refresh.overview.branches.find(({ name }) => name === "main")
          ?.state.kind,
      ).toBe("upToDate");
    expect(refs(remote)).toBe(beforeRemote.replace(initial, expected));
    expect(local(path)).toEqual(before);
    expect(await (await post({ op: "undoHistory", path })).json()).toEqual(
      history,
    );
    expect((await push(path, prepared.intent)).outcome.kind).toBe("upToDate");
    expect(
      (
        await push(path, {
          ...prepared.intent,
          destination: "refs/heads/unreviewed",
        })
      ).outcome.kind,
    ).toBe("stale");
    expect(refs(remote)).toBe(beforeRemote.replace(initial, expected));
    expect(
      (
        await rejected({
          op: "push",
          path,
          intent: { ...prepared.intent, force: true },
        })
      ).status,
    ).toBe(400);
    expect(
      (
        await rejected({
          op: "push",
          path,
          intent: { ...prepared.intent, source: "HEAD" },
        })
      ).status,
    ).toBe(400);

    const hooks = join(fixture.root, "push-hooks");
    mkdirSync(hooks);
    const hook = join(hooks, "pre-push");
    writeFileSync(
      hook,
      "#!/bin/sh\ngit config remote.origin.fetch 'invalid:ref:spec'\n",
    );
    chmodSync(hook, 0o755);
    git(path, "config", "core.hooksPath", hooks);
    git(
      path,
      "-c",
      "user.name=Ada",
      "-c",
      "user.email=ada@example.test",
      "commit",
      "--allow-empty",
      "-m",
      "three",
    );
    const current = await prepare(path);
    if (current.kind !== "ready")
      throw new Error("Expected configured upstream");
    const accepted = await push(path, current.intent);
    expect(accepted.outcome.kind).toBe("pushed");
    expect(accepted.refresh.kind).toBe("failed");
    expect(refs(remote)).toBe(
      beforeRemote.replace(initial, current.intent.source),
    );
  });

  it("returns explicit unavailable states and never leaks endpoint credentials", async () => {
    expect(await prepare(fixture.unborn)).toEqual({
      kind: "unavailable",
      reason: "unborn",
    });
    expect(await prepare(fixture.detached)).toEqual({
      kind: "unavailable",
      reason: "detached",
    });
    const path = join(fixture.root, "push-redaction");
    git(fixture.root, "init", "--initial-branch=main", path);
    git(
      path,
      "-c",
      "user.name=Ada",
      "-c",
      "user.email=ada@example.test",
      "commit",
      "--allow-empty",
      "-m",
      "one",
    );
    expect(await prepare(path)).toEqual({
      kind: "unavailable",
      reason: "noUpstream",
    });
    git(
      path,
      "remote",
      "add",
      "origin",
      "https://user:secret@example.invalid/repo?token=hidden",
    );
    git(path, "config", "branch.main.remote", "origin");
    git(path, "config", "branch.main.merge", "refs/heads/main");
    const prepared = await prepare(path);
    expect(prepared.kind).toBe("ready");
    expect(JSON.stringify(prepared)).not.toMatch(/secret|hidden|user:|token=/);
  });

  it("reviews an untracked branch through the real bridge and confirms tracking separately", async () => {
    const path = join(fixture.root, "publication-contract");
    const remote = join(fixture.root, "publication-contract.git");
    git(fixture.root, "init", "--bare", remote);
    git(fixture.root, "init", "--initial-branch=topic", path);
    git(path, "config", "core.hooksPath", "/dev/null");
    writeFileSync(join(path, "f"), "original\n");
    git(path, "add", "f");
    git(
      path,
      "-c",
      "user.name=Ada",
      "-c",
      "user.email=ada@example.test",
      "commit",
      "-m",
      "one",
    );
    const options = async () =>
      answer("publishOptions", publishOptionsSchema).parse(
        await (await post({ op: "publishOptions", path })).json(),
      ).data;
    expect(await options()).toMatchObject({ kind: "available", remotes: [] });
    git(path, "remote", "add", "origin", remote);
    expect(await options()).toMatchObject({
      kind: "available",
      branch: "refs/heads/topic",
      remotes: [
        {
          name: "origin",
          availability: { kind: "eligible", endpoint: remote },
        },
      ],
    });
    const prepared = answer("preparePublish", pushAvailabilitySchema).parse(
      await (
        await post({
          op: "preparePublish",
          path,
          choice: { remote: "origin", destination: "refs/heads/reviewed" },
        })
      ).json(),
    ).data;
    if (prepared.kind !== "ready")
      throw new Error("Expected a publication review");
    expect(prepared.intent.purpose).toBe("publish");
    expect(prepared.intent.source).toBe(git(path, "rev-parse", "HEAD"));
    const before = local(path);
    const report = await push(path, prepared.intent);
    expect(report.outcome).toEqual({
      kind: "published",
      tracking: { kind: "set" },
    });
    expect(local(path)).toEqual(before);
    expect(refs(remote)).toBe(`refs/heads/reviewed ${prepared.intent.source}`);
    expect(git(path, "config", "--get-all", "branch.topic.remote")).toBe(
      "origin",
    );
    expect(git(path, "config", "--get-all", "branch.topic.merge")).toBe(
      "refs/heads/reviewed",
    );
    expect(await prepare(path)).toMatchObject({
      kind: "ready",
      intent: { purpose: "upstream", destination: "refs/heads/reviewed" },
    });
    expect((await push(path, prepared.intent)).outcome.kind).toBe("stale");
    expect(
      (
        await rejected({
          op: "preparePublish",
          path,
          choice: { remote: "origin", destination: "refs/tags/forbidden" },
        })
      ).status,
    ).toBe(400);
  });
});

it("adds a real remote through the shared bridge before explicit review and publication", async () => {
  const endpoint = join(fixture.root, "add-remote-endpoint.git");
  execFileSync("git", ["init", "--quiet", "--bare", endpoint]);
  const endpointRefs = () =>
    execFileSync(
      "git",
      ["-C", endpoint, "for-each-ref", "--format=%(refname) %(objectname)"],
      { encoding: "utf8" },
    ).trim();
  const path = join(fixture.root, "add-remote-bridge");
  mkdirSync(path);
  const git = (...args: string[]) =>
    execFileSync("git", ["-C", path, ...args], { encoding: "utf8" });
  git("init", "--quiet", "--initial-branch=main");
  git(
    "-c",
    "user.name=Ada",
    "-c",
    "user.email=ada@example.test",
    "-c",
    "commit.gpgsign=false",
    "-c",
    "core.hooksPath=/dev/null",
    "commit",
    "--allow-empty",
    "--quiet",
    "-m",
    "initial",
  );
  const refs = git("show-ref");
  const request = {
    op: "addRemote",
    path,
    remote: { name: "origin", url: endpoint },
  };
  const report = answer("addRemote", addRemoteReportSchema).parse(
    await (await post(request)).json(),
  ).data;
  expect(report).toMatchObject({
    name: "origin",
    refresh: {
      kind: "refreshed",
      options: {
        kind: "available",
        remotes: [{ name: "origin", availability: { kind: "eligible" } }],
      },
    },
  });
  expect(git("config", "--get", "remote.origin.url").trim()).toBe(endpoint);
  expect(git("config", "--get", "remote.origin.fetch").trim()).toBe(
    "+refs/heads/*:refs/remotes/origin/*",
  );
  expect(git("show-ref")).toBe(refs);
  expect(git("config", "--list")).not.toContain("branch.main.");
  expect(endpointRefs()).toBe("");
  const duplicate = await (await post(request)).json();
  expect(duplicate).toMatchObject({ ok: false, error: { kind: "gitFailed" } });
  const prepared = answer("preparePublish", pushAvailabilitySchema).parse(
    await (
      await post({
        op: "preparePublish",
        path,
        choice: {
          remote: "origin",
          destination: "refs/heads/reviewed-addition",
        },
      })
    ).json(),
  ).data;
  expect(prepared.kind).toBe("ready");
  if (prepared.kind !== "ready") throw new Error("Expected explicit review");
  expect(endpointRefs()).toBe("");
  const published = answer("push", pushReportSchema).parse(
    await (await post({ op: "push", path, intent: prepared.intent })).json(),
  ).data;
  expect(published.outcome).toEqual({
    kind: "published",
    tracking: { kind: "set" },
  });
  expect(endpointRefs()).toBe(
    `refs/heads/reviewed-addition ${prepared.intent.source}`,
  );
});

it("roundtrips bounded conflict text through the real bridge without storing result text in history", async () => {
  const root = join(fixture.root, "resolution-transport");
  mkdirSync(root);
  const git = (...args: string[]) =>
    execFileSync("git", ["-C", root, ...args], {
      encoding: "utf8",
      stdio: ["ignore", "pipe", "pipe"],
    });
  git("init", "-q", "-b", "main");
  git("config", "user.name", "Ada");
  git("config", "user.email", "ada@example.test");
  git("config", "core.hooksPath", "/dev/null");
  writeFileSync(join(root, "f"), "base\n");
  git("add", "f");
  git("commit", "-qm", "base");
  writeFileSync(join(root, "f"), "incoming\n");
  git("stash", "push", "-qm", "incoming");
  writeFileSync(join(root, "f"), "current\n");
  git("add", "f");
  git("commit", "-qm", "current");
  expect(spawnSync("git", ["-C", root, "stash", "pop"]).status).toBe(1);
  const source = answer("conflictFile", conflictFileSchema).parse(
    await (await post({ op: "conflictFile", path: root, file: "f" })).json(),
  ).data;
  if (source.kind !== "editable")
    throw new Error("Expected an editable stash conflict");
  const { snapshot } = source;
  const text = "\u0001".repeat(CONFLICT_TEXT_LIMIT);
  const request = {
    op: "write",
    path: root,
    expect: { head: snapshot.head },
    operation: {
      kind: "saveConflict",
      path: "f",
      version: snapshot.version,
      text,
    },
  };
  expect(Buffer.byteLength(JSON.stringify(request))).toBeLessThan(
    4 * 1024 * 1024,
  );
  const response = await (await post(request)).json();
  const saved = answer("write", appliedSchema).parse(response).data;
  expect(JSON.stringify(response)).not.toContain('"text"');
  expect(readFileSync(join(root, "f"), "utf8")).toBe(text);
  const history = await (await post({ op: "undoHistory", path: root })).text();
  expect(history.length).toBeLessThan(1024);
  expect(history).not.toContain('"text"');
  expect(git("ls-files", "-u").split("\n").filter(Boolean)).toHaveLength(3);
  answer("undo", appliedSchema).parse(
    await (await post({ op: "undo", path: root, id: saved.id })).json(),
  );
  expect(readFileSync(join(root, "f"), "utf8")).toBe(snapshot.working);
  answer("redo", appliedSchema).parse(
    await (await post({ op: "redo", path: root, id: saved.id })).json(),
  );
  expect(readFileSync(join(root, "f"), "utf8")).toBe(text);
  const fresh = answer("conflictFile", conflictFileSchema).parse(
    await (await post({ op: "conflictFile", path: root, file: "f" })).json(),
  ).data;
  if (fresh.kind !== "editable")
    throw new Error("Expected the saved conflict to remain editable");
  const missing = await (
    await post({
      ...request,
      operation: {
        kind: "saveConflict",
        path: "f",
        version: fresh.snapshot.version,
      },
    })
  ).json();
  expect(missing.ok).toBe(false);
  const oversized = await (
    await post({
      ...request,
      operation: {
        ...request.operation,
        version: fresh.snapshot.version,
        text: "x".repeat(CONFLICT_TEXT_LIMIT + 1),
      },
    })
  ).json();
  expect(oversized.ok).toBe(false);
  expect(readFileSync(join(root, "f"), "utf8")).toBe(text);
});

describe("managed upstream merge", () => {
  it("recovers Active in a fresh bridge process, resolves, and finishes the exact parents", async () => {
    const { mergeReviewSchema, mergeStateSchema, mergeReportSchema } =
      await import("./domain/merge");
    const path = join(fixture.root, "managed merge");
    mkdirSync(path);
    const git = (...args: string[]) =>
      execFileSync("git", ["-C", path, ...args], {
        encoding: "utf8",
        env: Object.fromEntries(
          Object.entries(process.env).filter(
            ([key]) => !key.startsWith("GIT_"),
          ),
        ),
        stdio: ["ignore", "pipe", "pipe"],
      }).trim();
    git("init", "-b", "main");
    for (const [key, value] of [
      ["user.name", "Merge bridge"],
      ["user.email", "merge@example.test"],
      ["commit.gpgSign", "false"],
      ["core.hooksPath", "/dev/null"],
      ["gc.auto", "0"],
    ] as const)
      git("config", key, value);
    writeFileSync(join(path, "file.txt"), "base\n");
    git("add", ".");
    git("commit", "-m", "base");
    git("switch", "-c", "source");
    writeFileSync(join(path, "file.txt"), "incoming\n");
    git("commit", "-am", "source");
    git("switch", "main");
    writeFileSync(join(path, "file.txt"), "current\n");
    git("commit", "-am", "destination");
    git("branch", "--set-upstream-to=source");
    const review = answer("mergeReview", mergeReviewSchema).parse(
      await (
        await post({ op: "mergeReview", path, selection: { kind: "upstream" } })
      ).json(),
    ).data;
    expect(
      (
        await rejected({
          op: "merge",
          path,
          action: { kind: "start", review, force: true },
        })
      ).status,
    ).toBe(400);
    const started = answer("merge", mergeReportSchema).parse(
      await (
        await post({ op: "merge", path, action: { kind: "start", review } })
      ).json(),
    ).data;
    expect(started.state.kind).toBe("active");
    expect(git("rev-parse", "HEAD")).toBe(review.destination.oid);
    const fresh = await startBridge({});
    async function request(op: string, fields: object = {}) {
      return (
        await fetch(`${fresh.endpoint}/api/run`, {
          method: "POST",
          headers: { Origin: origin, "Content-Type": "application/json" },
          body: JSON.stringify({ op, path, ...fields }),
        })
      ).json();
    }
    try {
      const recovered = answer("mergeState", mergeStateSchema).parse(
        await request("mergeState"),
      ).data;
      expect(recovered).toEqual(started.state);
      const conflict = answer("conflictFile", conflictFileSchema).parse(
        await request("conflictFile", { file: "file.txt" }),
      ).data;
      if (conflict.kind !== "editable")
        throw new Error("Expected editable merge conflict");
      const saved = answer("write", appliedSchema).parse(
        await request("write", {
          operation: {
            kind: "saveConflict",
            path: "file.txt",
            version: conflict.snapshot.version,
            text: "resolved\n",
          },
          expect: { head: conflict.snapshot.head },
        }),
      ).data;
      const status = answer("worktreeStatus", worktreeStatusSchema).parse(
        await request("worktreeStatus"),
      ).data;
      const marked = answer("write", appliedSchema).parse(
        await request("write", {
          operation: { kind: "stageFiles", entries: status.entries },
          expect: { head: status.head },
        }),
      ).data;
      answer("undo", appliedSchema).parse(
        await request("undo", { id: marked.id }),
      );
      answer("undo", appliedSchema).parse(
        await request("undo", { id: saved.id }),
      );
      answer("redo", appliedSchema).parse(
        await request("redo", { id: saved.id }),
      );
      answer("redo", appliedSchema).parse(
        await request("redo", { id: marked.id }),
      );
      const ready = answer("mergeState", mergeStateSchema).parse(
        await request("mergeState"),
      ).data;
      if (ready.kind !== "active" || !ready.tree)
        throw new Error("Expected resolved merge");
      const action = {
        kind: "finish",
        session: ready.session.id,
        staged: ready.staged,
        tree: ready.tree,
        message: "Merge reviewed source",
      };
      const finished = answer("merge", mergeReportSchema).parse(
        await request("merge", { action }),
      ).data;
      expect(finished.outcome.kind).toBe("finished");
      expect(git("show", "-s", "--format=%P", "HEAD")).toBe(
        `${review.destination.oid} ${review.source.oid}`,
      );
      expect(git("show", "HEAD:file.txt")).toBe("resolved");
      expect(
        answer("merge", mergeReportSchema).parse(
          await request("merge", { action }),
        ).data,
      ).toEqual(finished);
      expect(await request("undo", { id: marked.id })).toMatchObject({
        ok: false,
        error: { kind: "staleView" },
      });
      git("branch", "--unset-upstream");
      const contained = answer("mergeReview", mergeReviewSchema).parse(
        await request("mergeReview", {
          selection: { kind: "branch", reference: "refs/heads/source" },
        }),
      ).data;
      expect(contained.context).toEqual({ kind: "branch" });
      expect(contained.plan).toBe("upToDate");
      const unchanged = answer("merge", mergeReportSchema).parse(
        await request("merge", {
          action: { kind: "start", review: contained },
        }),
      ).data;
      expect(unchanged).toEqual({
        state: { kind: "idle" },
        outcome: { kind: "upToDate" },
      });
      const next = git(
        "commit-tree",
        git("rev-parse", "HEAD^{tree}"),
        "-p",
        "HEAD",
        "-m",
        "Next source",
      );
      git("update-ref", "refs/remotes/origin/next", next);
      const forward = answer("mergeReview", mergeReviewSchema).parse(
        await request("mergeReview", {
          selection: { kind: "branch", reference: "refs/remotes/origin/next" },
        }),
      ).data;
      expect(forward.plan).toBe("fastForward");
      const advanced = answer("merge", mergeReportSchema).parse(
        await request("merge", {
          action: { kind: "start", review: forward },
        }),
      ).data;
      expect(advanced).toEqual({
        state: { kind: "idle" },
        outcome: { kind: "fastForwarded", commit: next, problem: null },
      });
      expect(git("rev-parse", "HEAD")).toBe(next);
      expect(git("status", "--porcelain")).toBe("");
    } finally {
      fresh.bridge.kill();
      await once(fresh.bridge, "exit");
    }
  }, 30_000);
});

describe("a cherry-pick or revert", () => {
  const env = () =>
    Object.fromEntries(
      Object.entries(process.env).filter(([key]) => !key.startsWith("GIT_")),
    );
  const stopped = (name: string) => {
    const path = join(fixture.root, name);
    mkdirSync(path);
    const git = (...args: string[]) =>
      execFileSync("git", ["-C", path, ...args], {
        encoding: "utf8",
        env: env(),
        stdio: ["ignore", "pipe", "pipe"],
      }).trim();
    git("init", "-b", "main");
    for (const [key, value] of [
      ["user.name", "Pick bridge"],
      ["user.email", "pick@example.test"],
      ["commit.gpgSign", "false"],
      ["core.hooksPath", "/dev/null"],
      ["gc.auto", "0"],
    ] as const)
      git("config", key, value);
    writeFileSync(join(path, "file.txt"), "base\n");
    git("add", ".");
    git("commit", "-m", "base");
    git("switch", "-c", "source");
    writeFileSync(join(path, "file.txt"), "incoming\n");
    git("commit", "-am", "incoming");
    const picked = git("rev-parse", "HEAD");
    git("switch", "main");
    writeFileSync(join(path, "file.txt"), "current\n");
    git("commit", "-am", "current");
    return { path, git, picked };
  };
  const state = async (path: string) => {
    const { mergeStateSchema } = await import("./domain/merge");
    return answer("mergeState", mergeStateSchema).parse(
      await (await post({ op: "mergeState", path })).json(),
    ).data;
  };

  it("started in a terminal reads as a replay, finishes through a write, joins the undo history, and undoes and redoes with its files", async () => {
    const { appliedSchema, operationSchema, undoHistorySchema } =
      await import("./domain/repository");
    const { path, git, picked } = stopped("terminal pick");
    const current = git("rev-parse", "HEAD");
    expect(
      spawnSync("git", ["-C", path, "cherry-pick", picked], { env: env() })
        .status,
    ).toBe(1);

    const conflicted = await state(path);
    if (conflicted.kind !== "replay") throw new Error(conflicted.kind);
    expect(conflicted.progress).toMatchObject({
      kind: "cherryPick",
      commit: picked,
      subject: "incoming",
      footprint: ["file.txt"],
      conflicted: ["file.txt"],
      unresolved: ["file.txt"],
      tree: null,
      suggestedMessage: "incoming\n",
    });

    writeFileSync(join(path, "file.txt"), "resolved\n");
    git("add", "file.txt");
    const ready = await state(path);
    if (ready.kind !== "replay" || !ready.progress.tree)
      throw new Error(ready.kind);
    const applied = answer("write", appliedSchema).parse(
      await (
        await post({
          op: "write",
          path,
          operation: operationSchema.parse({
            kind: "finishReplay",
            of: { kind: "cherryPick", commit: picked },
            staged: ready.progress.staged,
            tree: ready.progress.tree,
            message: "Finished\n",
          }),
          expect: { head: ready.progress.destination },
        })
      ).json(),
    ).data;
    expect(git("log", "-1", "--format=%s")).toBe("Finished");
    const finished = git("rev-parse", "HEAD");
    const history = answer("undoHistory", undoHistorySchema).parse(
      await (await post({ op: "undoHistory", path })).json(),
    ).data;
    expect(history.undo?.id).toBe(applied.id);
    expect(history.undo?.operation.kind).toBe("finishReplay");
    expect(await state(path)).toEqual({ kind: "idle" });

    answer("undo", appliedSchema).parse(
      await (await post({ op: "undo", path, id: applied.id })).json(),
    );
    expect(git("rev-parse", "HEAD")).toBe(current);
    expect(readFileSync(join(path, "file.txt"), "utf8")).toBe("current\n");
    expect(git("status", "--porcelain")).toBe("");
    expect(
      await state(path),
      "Undo removes the commit and does not reopen the conflict",
    ).toEqual({ kind: "idle" });

    answer("redo", appliedSchema).parse(
      await (await post({ op: "redo", path, id: applied.id })).json(),
    );
    expect(git("rev-parse", "HEAD")).toBe(finished);
    expect(readFileSync(join(path, "file.txt"), "utf8")).toBe("resolved\n");
  }, 30_000);

  it("labels a deleted-by-them conflict and resolves it whole with Undo back to the conflict", async () => {
    const { appliedSchema, conflictSummarySchema, operationSchema } =
      await import("./domain/repository");
    const { operationProbeSchema } = await import("./domain/merge");
    const { path, git } = stopped("terminal whole-file pick");
    git("switch", "source");
    git("rm", "-q", "file.txt");
    git("commit", "-m", "removes file");
    const removes = git("rev-parse", "HEAD");
    git("switch", "main");
    expect(
      spawnSync("git", ["-C", path, "cherry-pick", removes], { env: env() })
        .status,
    ).toBe(1);
    expect(
      answer("operationProbe", operationProbeSchema).parse(
        await (await post({ op: "operationProbe", path })).json(),
      ).data,
    ).toEqual({ kind: "replay", replay: "cherryPick" });
    const [summary, ...rest] = answer(
      "conflictSummary",
      conflictSummarySchema,
    ).parse(await (await post({ op: "conflictSummary", path })).json()).data;
    expect(rest).toEqual([]);
    if (summary?.kind !== "wholeFile") throw new Error(summary?.kind);
    expect(summary).toMatchObject({
      path: "file.txt",
      shape: "deletedByThem",
      current: { mode: "100644", size: 8 },
      incoming: null,
      disk: "matchesCurrent",
    });
    const conflict = git("ls-files", "--stage", "--", "file.txt");
    const progress = await state(path);
    if (progress.kind !== "replay") throw new Error(progress.kind);
    const applied = answer("write", appliedSchema).parse(
      await (
        await post({
          op: "write",
          path,
          operation: operationSchema.parse({
            kind: "resolveWhole",
            path: "file.txt",
            version: summary.version,
            keep: "incoming",
          }),
          expect: { head: progress.progress.destination },
        })
      ).json(),
    ).data;
    expect(applied.operation).toEqual({
      kind: "resolveWhole",
      path: "file.txt",
      version: summary.version,
      keep: "incoming",
    });
    expect(existsSync(join(path, "file.txt"))).toBe(false);
    expect(git("ls-files", "--stage", "--", "file.txt")).toBe("");
    const resolved = await state(path);
    if (resolved.kind !== "replay") throw new Error(resolved.kind);
    expect(resolved.progress.conflicted).toEqual(["file.txt"]);
    expect(resolved.progress.unresolved).toEqual([]);

    answer("undo", appliedSchema).parse(
      await (await post({ op: "undo", path, id: applied.id })).json(),
    );
    expect(git("ls-files", "--stage", "--", "file.txt")).toBe(conflict);
    expect(readFileSync(join(path, "file.txt"), "utf8")).toBe("current\n");
  }, 30_000);

  it.each([
    ["cherryPick", ["cherry-pick"], "CHERRY_PICK_HEAD"],
    ["revert", ["revert", "--no-edit"], "REVERT_HEAD"],
  ] as const)(
    "started in a terminal aborts a %s and answers idle, and a repeat changes nothing",
    async (kind, start, marker) => {
      const { path, git, picked } = stopped(`terminal abort ${kind}`);
      if (kind === "revert") {
        git("switch", "source");
        writeFileSync(join(path, "file.txt"), "later\n");
        git("commit", "-am", "later");
      }
      const head = git("rev-parse", "HEAD");
      expect(
        spawnSync("git", ["-C", path, ...start, picked], { env: env() }).status,
      ).toBe(1);
      const conflicted = await state(path);
      if (conflicted.kind !== "replay") throw new Error(conflicted.kind);
      expect(conflicted.progress.kind).toBe(kind);
      const { mergeStateSchema } = await import("./domain/merge");
      const request = {
        op: "replayAbort",
        path,
        of: { kind, commit: picked },
        head: conflicted.progress.destination,
      };
      for (const repeat of [false, true]) {
        const answered = answer("replayAbort", mergeStateSchema).parse(
          await (await post(request)).json(),
        ).data;
        expect(answered, `repeat ${repeat}`).toEqual({ kind: "idle" });
        expect(git("rev-parse", "HEAD")).toBe(head);
        expect(git("status", "--porcelain")).toBe("");
        expect(
          spawnSync("git", ["-C", path, "show-ref", "--exists", marker], {
            env: env(),
          }).status,
        ).toBe(2);
      }
    },
    30_000,
  );

  const applying = (name: string, kind: "cherryPick" | "revert") => {
    const repository = stopped(name);
    const { path, git } = repository;
    const commit = (message: string) => {
      git("add", "-A");
      git("commit", "-m", message);
      return git("rev-parse", "HEAD");
    };
    if (kind === "cherryPick") {
      git("switch", "source");
      writeFileSync(join(path, "new.txt"), "new\n");
      const added = commit("adds new");
      git("switch", "main");
      return { ...repository, of: { kind, commit: added } };
    }
    writeFileSync(join(path, "new.txt"), "new\n");
    commit("adds new");
    rmSync(join(path, "new.txt"));
    const removed = commit("removes new");
    writeFileSync(join(path, "later.txt"), "later\n");
    commit("later");
    return { ...repository, of: { kind, commit: removed } };
  };
  const reviewed = async (path: string, of: object) => {
    const { replayReviewSchema } = await import("./domain/repository");
    return answer("replayReview", replayReviewSchema).parse(
      await (await post({ op: "replayReview", path, of })).json(),
    ).data;
  };
  const write = async (
    path: string,
    review: Awaited<ReturnType<typeof reviewed>>,
  ) => {
    const { operationSchema } = await import("./domain/repository");
    const { destination } = review;
    return post({
      op: "write",
      path,
      operation: operationSchema.parse({ kind: "replay", review }),
      expect: {
        head: {
          kind: "attached",
          reference: destination.reference,
          oid: destination.oid,
        },
      },
    });
  };
  const failure = async (response: Response) =>
    z
      .object({ ok: z.literal(false), error: repositoryErrorSchema })
      .parse(await response.json()).error;

  it.each([
    ["cherryPick", "Cherry-pick “adds new”"],
    ["revert", "Revert “removes new”"],
  ] as const)(
    "applies a reviewed %s, labels it, and undoes and redoes it with its files",
    async (kind, label) => {
      const { appliedSchema, undoHistorySchema } =
        await import("./domain/repository");
      const { describe: describeOperation } =
        await import("./domain/operations");
      const { path, git, of } = applying(`apply ${kind}`, kind);
      const before = git("rev-parse", "HEAD");

      const review = await reviewed(path, of);
      expect(review.prediction.kind).toBe("clean");
      expect(review.destination).toEqual({
        reference: "refs/heads/main",
        oid: before,
      });
      expect(git("rev-parse", "HEAD")).toBe(before);
      expect(git("status", "--porcelain")).toBe("");

      const applied = answer("write", appliedSchema).parse(
        await (await write(path, review)).json(),
      ).data;
      expect(git("rev-parse", "HEAD^")).toBe(before);
      const made = git("rev-parse", "HEAD");
      expect(readFileSync(join(path, "new.txt"), "utf8")).toBe("new\n");
      expect(await state(path)).toEqual({ kind: "idle" });

      const history = answer("undoHistory", undoHistorySchema).parse(
        await (await post({ op: "undoHistory", path })).json(),
      ).data;
      expect(history.undo?.id).toBe(applied.id);
      if (!history.undo) throw new Error("no undo entry");
      expect(describeOperation(history.undo.operation)).toBe(label);

      const again = answer("write", appliedSchema).parse(
        await (await write(path, review)).json(),
      ).data;
      expect(again.id, "a repeat answers the same entry").toBe(applied.id);
      expect(git("rev-parse", "HEAD")).toBe(made);

      answer("undo", appliedSchema).parse(
        await (await post({ op: "undo", path, id: applied.id })).json(),
      );
      expect(git("rev-parse", "HEAD")).toBe(before);
      expect(existsSync(join(path, "new.txt"))).toBe(false);
      answer("redo", appliedSchema).parse(
        await (await post({ op: "redo", path, id: applied.id })).json(),
      );
      expect(git("rev-parse", "HEAD")).toBe(made);
      expect(readFileSync(join(path, "new.txt"), "utf8")).toBe("new\n");
    },
    30_000,
  );

  it("answers replayStopped on a conflict, and the panel's state and Abort take over", async () => {
    const { path, git, picked } = stopped("start conflict");
    const before = git("rev-parse", "HEAD");
    const of = { kind: "cherryPick", commit: picked };

    const review = await reviewed(path, of);
    expect(review.prediction).toEqual({
      kind: "conflict",
      paths: ["file.txt"],
    });

    const stop = await failure(await write(path, review));
    expect(stop.kind).toBe("replayStopped");
    expect("output" in stop && stop.output).toBe("");
    expect(git("rev-parse", "HEAD")).toBe(before);

    const held = await state(path);
    if (held.kind !== "replay") throw new Error(held.kind);
    expect(held.progress.unresolved).toEqual(["file.txt"]);

    const { mergeStateSchema } = await import("./domain/merge");
    expect(
      answer("replayAbort", mergeStateSchema).parse(
        await (
          await post({
            op: "replayAbort",
            path,
            of,
            head: held.progress.destination,
          })
        ).json(),
      ).data,
    ).toEqual({ kind: "idle" });
    expect(git("rev-parse", "HEAD")).toBe(before);
    expect(git("status", "--porcelain")).toBe("");
  }, 30_000);

  it("answers replayStopped with the hook's output, and Finish keeps the pick's author", async () => {
    const { appliedSchema, operationSchema } =
      await import("./domain/repository");
    const { path, git, of } = applying("start stopped by a hook", "cherryPick");
    const before = git("rev-parse", "HEAD");
    const review = await reviewed(path, of);
    git("config", "user.name", "Someone else");
    git("config", "core.hooksPath", ".git/hooks");
    mkdirSync(join(path, ".git/hooks"), { recursive: true });
    writeFileSync(
      join(path, ".git/hooks/prepare-commit-msg"),
      "#!/bin/sh\necho 'no message for you' >&2\nexit 1\n",
      { mode: 0o755 },
    );

    const stop = await failure(await write(path, review));
    expect(stop.kind).toBe("replayStopped");
    expect("output" in stop && stop.output).toContain("no message for you");
    expect(git("rev-parse", "HEAD")).toBe(before);

    git("config", "core.hooksPath", "/dev/null");
    const held = await state(path);
    if (held.kind !== "replay" || !held.progress.tree)
      throw new Error(held.kind);
    expect(held.progress.unresolved).toEqual([]);
    answer("write", appliedSchema).parse(
      await (
        await post({
          op: "write",
          path,
          operation: operationSchema.parse({
            kind: "finishReplay",
            of,
            staged: held.progress.staged,
            tree: held.progress.tree,
            message: held.progress.suggestedMessage,
          }),
          expect: { head: held.progress.destination },
        })
      ).json(),
    );
    expect(git("rev-parse", "HEAD^")).toBe(before);
    expect(git("log", "-1", "--format=%an")).toBe("Pick bridge");
    expect(await state(path)).toEqual({ kind: "idle" });
  }, 30_000);

  it.each([
    ["cherryPick", "Cherry-pick “adds new”"],
    ["revert", "Revert “removes new”"],
  ] as const)(
    "takes a %s from the app's review through to a clean Undo",
    async (kind, label) => {
      const repositories = await import("./repositories");
      const { describe: describeOperation } =
        await import("./domain/operations");
      const { replayOfSchema, rootSchema } =
        await import("./domain/repository");
      const repository = applying(`client ${kind}`, kind);
      const { git } = repository;
      const path = rootSchema.parse(repository.path);
      const before = git("rev-parse", "HEAD");
      const bridge = globalThis.fetch;
      vi.stubGlobal("fetch", (input: unknown, init?: RequestInit) =>
        input === "/api/run"
          ? post(JSON.parse(String(init?.body)))
          : bridge(input as RequestInfo, init),
      );
      try {
        const review = await repositories.replayReview(
          path,
          replayOfSchema.parse(repository.of),
        );
        expect(review.prediction.kind).toBe("clean");
        const applied = await repositories.write(
          path,
          { kind: "replay", review },
          {
            head: {
              kind: "attached",
              reference: review.destination.reference,
              oid: review.destination.oid,
            },
          },
        );
        expect(git("rev-parse", "HEAD^")).toBe(before);
        const { undo } = await repositories.undoHistory(path);
        expect(undo?.id).toBe(applied.id);
        if (!undo) throw new Error("no undo entry");
        expect(describeOperation(undo.operation)).toBe(label);

        await repositories.undo(path, undo.id);
        expect(git("rev-parse", "HEAD")).toBe(before);
        expect(git("status", "--porcelain")).toBe("");
        expect(existsSync(join(repository.path, "new.txt"))).toBe(false);
      } finally {
        vi.unstubAllGlobals();
      }
    },
    30_000,
  );

  it("refuses a review with the reason and changes nothing", async () => {
    const { path, git, picked } = stopped("start refused");
    const before = git("rev-parse", "HEAD");
    const refused = await failure(
      await post({
        op: "replayReview",
        path,
        of: { kind: "revert", commit: picked },
      }),
    );
    expect(refused.kind).toBe("conflict");
    expect(refused.message).toContain("is not on main");
    expect(git("rev-parse", "HEAD")).toBe(before);
    expect(git("status", "--porcelain")).toBe("");
  }, 30_000);
});

describe("a rebase onto a branch", () => {
  it("takes the app's review through the real bridge to one clean Undo", async () => {
    const repositories = await import("./repositories");
    const { describe: describeOperation } = await import("./domain/operations");
    const { refSchema, rootSchema } = await import("./domain/repository");
    const directory = join(fixture.root, "rebase onto");
    mkdirSync(directory);
    const git = (...args: string[]) =>
      execFileSync("git", ["-C", directory, ...args], {
        encoding: "utf8",
        env: Object.fromEntries(
          Object.entries(process.env).filter(
            ([key]) => !key.startsWith("GIT_"),
          ),
        ),
        stdio: ["ignore", "pipe", "pipe"],
      }).trim();
    git("init", "-b", "main");
    for (const [key, value] of [
      ["user.name", "Rebase bridge"],
      ["user.email", "rebase@example.test"],
      ["commit.gpgSign", "false"],
      ["core.hooksPath", "/dev/null"],
      ["gc.auto", "0"],
    ] as const)
      git("config", key, value);
    const commit = (file: string, message: string) => {
      writeFileSync(join(directory, file), `${message}\n`);
      git("add", "-A");
      git("commit", "-m", message);
      return git("rev-parse", "HEAD");
    };
    commit("base.txt", "base");
    git("switch", "-c", "side");
    const side = commit("side.txt", "side");
    git("switch", "main");
    const before = commit("main.txt", "main");
    const path = rootSchema.parse(directory);
    const fetched = globalThis.fetch;
    vi.stubGlobal("fetch", (input: unknown, init?: RequestInit) =>
      input === "/api/run"
        ? post(JSON.parse(String(init?.body)))
        : fetched(input as RequestInfo, init),
    );
    try {
      const review = await repositories.rebaseReview(
        path,
        refSchema.parse("refs/heads/side"),
      );
      expect(review).toMatchObject({
        branch: { reference: "refs/heads/main", oid: before },
        onto: { reference: "refs/heads/side", oid: side },
        commits: 1,
        prediction: { kind: "clean" },
        published: false,
      });
      const applied = await repositories.write(
        path,
        {
          kind: "rebase",
          branch: review.branch.reference,
          onto: { kind: "branch", ...review.onto },
        },
        { head: { kind: "attached", ...review.branch } },
      );
      expect(git("rev-parse", "HEAD^")).toBe(side);
      const { undo } = await repositories.undoHistory(path);
      expect(undo?.id).toBe(applied.id);
      if (!undo) throw new Error("no undo entry");
      expect(describeOperation(undo.operation)).toBe("Rebase main onto side");

      await repositories.undo(path, undo.id);
      expect(git("rev-parse", "HEAD")).toBe(before);
      expect(git("status", "--porcelain")).toBe("");
    } finally {
      vi.unstubAllGlobals();
    }
  }, 30_000);
});

describe("real Rust host contract", () => {
  const token = "gho_integration";
  const questionSchema = z.object({
    variables: z.object({
      owner: z.string(),
      repo: z.string(),
      merged: z.string().optional(),
      number: z.number().optional(),
    }),
  });
  const mutations: unknown[] = [];
  function answerTo(question: string) {
    const asked = z.object({ query: z.string() }).parse(JSON.parse(question));
    if (asked.query.startsWith("mutation")) {
      mutations.push(JSON.parse(question));
      return JSON.stringify({
        data: { addComment: { commentEdge: { node: { id: "IC_1" } } } },
      });
    }
    if (asked.query.includes("comments(last: 100)"))
      return JSON.stringify({ data: { node: { comments: { nodes: [] } } } });
    const { variables } = questionSchema.parse(JSON.parse(question));
    const { owner, repo, merged, number } = variables;
    const list = merged ? "merged" : "open";
    const pull = number === 12 ? "pull-open" : "pull-merged";
    return readFileSync(
      `crates/host/tests/fixtures/github/${number ? pull : list}.json`,
      "utf8",
    ).replace("octo/app", `${owner}/${repo}`);
  }
  const seen: string[] = [];
  let github: Server;
  let hostBridge: Awaited<ReturnType<typeof startBridge>>;
  let gh: string;
  let api: string;

  beforeAll(async () => {
    const fake = join(fixture.root, "fake-gh");
    mkdirSync(fake);
    gh = join(fake, "gh");
    symlinkSync(resolve("crates/host/tests/fixtures/fake-gh"), gh);
    copyFileSync(
      "crates/host/tests/fixtures/gh/signed-in.stdout",
      join(fake, "status.stdout"),
    );
    writeFileSync(join(fake, "token-octo"), `${token}\n`);
    github = createHttpServer((request, response) => {
      seen.push(`${request.url} ${request.headers.authorization}`);
      const mine = request.headers.authorization === `Bearer ${token}`;
      if (mine && request.url === "/graphql") {
        void text(request).then((question) => {
          response.writeHead(200, { "Content-Type": "application/json" });
          response.end(answerTo(question));
        });
        return;
      }
      const known = mine && request.url === "/user";
      response.writeHead(known ? 200 : 401, {
        "Content-Type": "application/json",
        ...(known ? { "X-OAuth-Scopes": "gist, read:org, repo" } : {}),
      });
      response.end(
        JSON.stringify(
          known ? { login: "octo", id: 1 } : { message: "Bad credentials" },
        ),
      );
    });
    github.listen(0, "127.0.0.1");
    await once(github, "listening");
    const address = github.address();
    if (address === null || typeof address === "string")
      throw new Error("No GitHub fixture port");
    api = `http://127.0.0.1:${address.port}/`;
    hostBridge = await startBridge({
      L1GIT_HOST_DIR: join(fixture.root, "host"),
      L1GIT_HOST_VAULT: "memory",
      L1GIT_GH: gh,
      L1GIT_GITHUB_API: api,
    });
  });

  afterAll(async () => {
    if (hostBridge && hostBridge.bridge.exitCode === null) {
      hostBridge.bridge.kill();
      await once(hostBridge.bridge, "exit");
    }
    github?.close();
  });

  const hostPost = (body: unknown, requestOrigin = origin) =>
    fetch(`${hostBridge.endpoint}/api/host`, {
      method: "POST",
      headers: { "Content-Type": "application/json", Origin: requestOrigin },
      body: JSON.stringify(body),
    });

  it("connects through gh, checks, and disconnects without ever answering with the token", async () => {
    const replies: string[] = [];
    const send = async (body: unknown) => {
      const response = await hostPost(body);
      expect(response.status).toBe(200);
      const text = await response.text();
      replies.push(text);
      return JSON.parse(text) as unknown;
    };
    const ok = (body: unknown) =>
      hostResponseSchema.and(z.object({ ok: z.literal(true) })).parse(body);
    const failed = (body: unknown) =>
      z.object({ ok: z.literal(false), error: hostErrorSchema }).parse(body)
        .error;

    const fresh = ok(await send({ op: "status" }));
    expect(fresh.status.hosts[0]?.github).toEqual({
      kind: "notConnected",
      ended: null,
    });
    expect(ok(await send({ op: "probeGh", host: "github.com" }))).toMatchObject(
      {
        op: "probeGh",
        data: { kind: "ready", login: "octo", access: "private", path: gh },
      },
    );

    const refused = failed(
      await send({ op: "connectGh", host: "github.com", login: "hubot" }),
    );
    expect(refused).toMatchObject({
      kind: "ghSignedOut",
      status: { hosts: [{ github: { kind: "notConnected" } }] },
    });

    const connected = ok(
      await send({ op: "connectGh", host: "github.com", login: "octo" }),
    );
    expect(connected.status.hosts[0]?.github).toMatchObject({
      kind: "connected",
      login: "octo",
      api,
      method: "gh",
      access: "private",
    });
    expect(connected.status.revision).toBeGreaterThan(fresh.status.revision);
    expect(seen).toEqual([`/user Bearer ${token}`]);
    expect(ok(await send({ op: "status" })).status).toEqual(connected.status);
    expect(
      ok(await send({ op: "verify", host: "github.com" })).status.hosts[0]
        ?.github,
    ).toEqual(connected.status.hosts[0]?.github);
    expect(seen).toHaveLength(2);

    const disconnected = ok(
      await send({ op: "disconnect", host: "github.com" }),
    );
    expect(disconnected.status.hosts[0]?.github).toEqual({
      kind: "notConnected",
      ended: null,
    });
    expect(disconnected.status.revision).toBeGreaterThan(
      connected.status.revision,
    );
    expect(failed(await send({ op: "verify", host: "github.com" })).kind).toBe(
      "notConnected",
    );

    expect(replies.filter((reply) => reply.includes(token))).toEqual([]);
    expect(
      readFileSync(join(fixture.root, "host", "host.json"), "utf8"),
    ).not.toContain(token);
  });

  it("reads the pull requests of a snapshot's own remote", async () => {
    const snapshot = snapshotEnvelope.parse(
      await (
        await post({
          op: "snapshot",
          history: HISTORY_PAGE,
          path: fixture.repository,
        })
      ).json(),
    ).data;
    const repository = snapshot.remotes.find(
      (remote) => remote.name === "github",
    )?.github;
    const ask = async (body: unknown) =>
      hostResponseSchema
        .and(z.object({ ok: z.literal(true) }))
        .parse(await (await hostPost(body)).json());
    await ask({ op: "connectGh", host: "github.com", login: "octo" });
    seen.length = 0;

    const open = await ask({ op: "pullRequests", repository, list: "open" });
    if (open.op !== "pullRequests") throw new Error(open.op);
    expect(open.data.total).toBe(59);
    expect(open.data.items[0]).toEqual({
      number: 12,
      title: "Read the configuration file once",
      state: { kind: "open", draft: false },
      author: "hubot",
      viewerIsAuthor: false,
      head: "read-config-once",
      base: "main",
      labels: {
        total: 4,
        items: [
          { name: "bug", color: "d73a4a" },
          { name: "documentation", color: "0075ca" },
          { name: "good first issue", color: "7057ff" },
          { name: "help wanted", color: "008672" },
        ],
      },
      comments: 23,
      reviewRequested: true,
      review: "changesRequested",
      checks: { passed: 6, failed: 1, skipped: 0, running: 6 },
      mergeable: "mergeable",
      additions: 80,
      deletions: 8,
      createdAt: "2026-11-18T09:02:51Z",
      updatedAt: "2026-11-24T15:33:39Z",
    });
    const merged = await ask({
      op: "pullRequests",
      repository,
      list: "recentlyMerged",
    });
    if (merged.op !== "pullRequests") throw new Error(merged.op);
    expect(
      merged.data.items.map(({ number, state }) => [number, state]),
    ).toEqual([
      [10, { kind: "merged", at: "2026-11-17T19:18:14Z" }],
      [8, { kind: "merged", at: "2026-11-23T18:24:25Z" }],
    ]);

    const one = await ask({ op: "pullRequest", repository, number: 12 });
    if (one.op !== "pullRequest") throw new Error(one.op);
    expect(one.data).toMatchObject({
      number: 12,
      state: { kind: "open", draft: false },
      head: { branch: "read-config-once", crossRepository: true },
      reviewers: [
        { login: "monalisa", state: "requested" },
        { login: "review-bot", state: "commented" },
      ],
      mergeState: "blocked",
    });
    expect(one.data.checks?.items.map(({ state }) => state)).toEqual([
      "passed",
      "passed",
      "running",
    ]);
    expect(one.data.timeline.items.map(({ kind }) => kind)).toEqual([
      "commit",
      "forcePushed",
      "readyForReview",
      "review",
      "comment",
    ]);
    expect(one.data.threads?.items.map(({ line }) => line)).toEqual([null, 30]);
    expect(one.data).toMatchObject({
      id: "PR_kwDOAPP12",
      repositoryId: "R_kgDOAPP",
      decision: "required",
      head: {
        ref: { id: "REF_kwDOHUBOT", othersOpen: 1, viewerCanDelete: false },
      },
      merge: {
        allowed: { merge: false, squash: true, rebase: true },
        preferred: "squash",
        deletesBranch: true,
      },
      pending: { kind: "review", id: "PRR_2", comments: { total: 3 } },
    });
    expect(one.data.threads?.items.map(({ can }) => can)).toEqual([
      { reply: true, resolve: false, unresolve: true },
      { reply: true, resolve: true, unresolve: false },
    ]);
    const ended = await ask({ op: "pullRequest", repository, number: 10 });
    if (ended.op !== "pullRequest") throw new Error(ended.op);
    expect(ended.data.timeline.items.map(({ kind }) => kind)).toEqual([
      "merged",
      "closed",
      "branchDeleted",
    ]);
    expect(ended.data).toMatchObject({
      decision: "approved",
      head: { ref: null },
      merge: { preferred: "merge", deletesBranch: false },
      pending: { kind: "none" },
    });
    expect(seen).toEqual(Array(4).fill(`/graphql Bearer ${token}`));
    await ask({ op: "disconnect", host: "github.com" });
  });

  it("sends a write once as the account it names, keeps it in drafts.json until it ends, and reads how it ended", async () => {
    const client = createHostClient(async (request) => {
      const body: unknown = await (await hostPost(request)).json();
      return body;
    });
    const repository = { host: "github.com", owner: "octo", repo: "app" };
    const write = (asLogin: string, attempt: string) =>
      client.write({
        asLogin,
        repository,
        number: 12,
        attempt,
        write: { kind: "comment", pull: "PR_1" as never, body: "Thanks!" },
        drafts: [],
      });
    await hostPost({ op: "connectGh", host: "github.com", login: "octo" });
    mutations.length = 0;
    expect((await write("hubot", "a-1")).written).toMatchObject({
      kind: "notSent",
    });
    expect(mutations, "another account sends nothing").toEqual([]);
    expect(await write("octo", "a-2")).toMatchObject({
      written: { kind: "done", echo: { kind: "comment", id: "IC_1" } },
      drafts: { drafts: [], sent: [] },
    });
    expect(mutations).toMatchObject([
      { variables: { input: { subjectId: "PR_1", body: "Thanks!" } } },
    ]);
    await hostPost({ op: "disconnect", host: "github.com" });
  });

  it("keeps review drafts beside host.json, signed out and without GitHub", async () => {
    seen.length = 0;
    const window = () =>
      createDrafts(
        createHostClient(async (request) => {
          const body: unknown = await (await hostPost(request)).json();
          const { ok, error } = z
            .object({ ok: z.boolean(), error: z.unknown().optional() })
            .parse(body);
          if (!ok) throw error;
          return body;
        }),
      );
    const pull = {
      login: "octo",
      repository: { host: "github.com", owner: "octo", repo: "pin" },
      number: 7,
    };
    const head = "a".repeat(40) as Oid;
    const anchor = {
      kind: "line",
      path: "notes.txt",
      side: "right",
      line: 3,
      start: null,
    } as const;
    const one = window();
    one.type(pull, anchor, head, "Off by one?");
    one.type(pull, { kind: "conversation" }, head, "Looks good");
    expect(await one.flush()).toBe(true);
    const two = window();
    await two.load(pull);
    expect(two.read(pull).drafts.map(({ text }) => text)).toEqual([
      "Off by one?",
      "Looks good",
    ]);
    one.type(pull, anchor, head, "Off by two?");
    await one.flush();
    two.type(pull, anchor, head, "Off by three?");
    expect(await two.flush()).toBe(false);
    expect(two.read(pull).drafts[0]?.save).toMatchObject({
      kind: "changedElsewhere",
      theirs: { text: "Off by two?" },
    });
    const file = JSON.parse(
      readFileSync(join(fixture.root, "host", "drafts.json"), "utf8"),
    ) as { version: number; pulls: { drafts: { text: string }[] }[] };
    expect(file.version).toBe(1);
    expect(file.pulls[0]?.drafts.map(({ text }) => text)).toEqual([
      "Off by two?",
      "Looks good",
    ]);

    writeFileSync(join(fixture.root, "host", "drafts.json"), "");
    const three = window();
    await three.load(pull);
    const { setAside, drafts } = three.read(pull);
    expect(drafts).toEqual([]);
    expect(setAside).toMatch(/[/\\]drafts\.corrupt-\d+\.json$/);
    expect(readFileSync(setAside ?? "", "utf8")).toBe("");
    three.type(pull, anchor, head, "Typed again");
    expect(await three.flush()).toBe(true);
    await two.load(pull);
    expect(two.read(pull).setAside).toBeNull();
    expect(seen).toEqual([]);
  });

  it("checks host requests like repository requests and names every host operation", async () => {
    expect((await hostPost({ op: "status" }, "http://evil.test")).status).toBe(
      403,
    );
    const unknown = await hostPost({ op: "notAnOperation" });
    expect(unknown.status).toBe(400);
    expect(await unknown.json()).toEqual({
      error: `unknown variant \`notAnOperation\`, expected one of ${hostRequestOps.map((op) => `\`${op}\``).join(", ")} at line 1 column 22`,
    });
    const extra = await hostPost({ op: "status", token });
    expect(extra.status).toBe(400);
  });

  it.skipIf(Boolean(process.env.L1GIT_GITHUB_CLIENT_ID))(
    "hides browser sign-in in a bridge built without a client ID",
    async () => {
      const response = await hostPost({
        op: "deviceStart",
        host: "github.com",
      });
      const { error } = z
        .object({ ok: z.literal(false), error: hostErrorSchema })
        .parse(await response.json());
      expect(error.kind).toBe("deviceUnavailable");
      expect(error.status.hosts[0]).toMatchObject({
        host: "github.com",
        deviceSignIn: false,
        deviceCode: null,
      });
    },
  );
});
