// @vitest-environment happy-dom
import { expect, it } from "vitest";
import {
  get,
  historyRow,
  installHarness,
  mountApp,
  paletteTitles,
  query,
  refRow,
  repositoryRow,
  type Harness,
} from "./test/appHarness";
import {
  C4,
  C5,
  featureStatus,
  OTHER,
  PIN,
  PIN_FEATURE,
  pinStatus,
  rebaseInProgress,
  unstaged,
} from "./test/fixtures";
import { oidSchema, snapshotSchema } from "./domain/repository";
import type { RepositoryRoot, RepositorySnapshot } from "./domain/repository";

installHarness();

// No test here focuses the window: L1 Git sits visible beside a terminal or
// an editor, and only the watcher reports what changed on disk.

const requests = (app: Harness) =>
  app.bridge.lines().filter((line) => !line.startsWith("lineStats "));

const summaryOf = (label: string) =>
  historyRow(label).querySelector(".commit-cell")?.getAttribute("aria-label");

const TERMINAL = oidSchema.parse("b".repeat(40));
const TERMINAL_STASH = oidSchema.parse("c".repeat(40));

const onBranch = (name: string, oid = TERMINAL) => ({
  kind: "attached" as const,
  reference: `refs/heads/${name}`,
  oid,
});

/** `git commit` on main, then `git branch from-terminal`. */
const committed = (snapshot: RepositorySnapshot) => ({
  ...snapshot,
  head: onBranch("main"),
  branches: [
    ...snapshot.branches.map((branch) =>
      branch.reference === "refs/heads/main"
        ? { ...branch, oid: TERMINAL }
        : branch,
    ),
    {
      kind: "local",
      reference: "refs/heads/from-terminal",
      name: "from-terminal",
      oid: TERMINAL,
      upstream: null,
    },
  ],
  worktrees: snapshot.worktrees.map((worktree) =>
    worktree.root === PIN ? { ...worktree, head: onBranch("main") } : worktree,
  ),
  commits: [
    {
      oid: TERMINAL,
      parents: [C4],
      subject: "Made in a terminal",
      author: "Pin Author",
      email: "pin@example.com",
      timestamp: 1_700_000_010,
    },
    ...snapshot.commits,
  ],
});

/** `git stash`. */
const stashed = (snapshot: RepositorySnapshot) => ({
  ...snapshot,
  stashes: [
    {
      name: "stash@{0}",
      oid: TERMINAL_STASH,
      message: "On main: stashed in a terminal",
      timestamp: 1_700_000_020,
    },
    ...snapshot.stashes.map((stash, index) => ({
      ...stash,
      name: `stash@{${index + 1}}`,
    })),
  ],
});

/** `git switch from-terminal`. */
const switched = (snapshot: RepositorySnapshot) => ({
  ...snapshot,
  head: onBranch("from-terminal"),
  worktrees: snapshot.worktrees.map((worktree) =>
    worktree.root === PIN
      ? { ...worktree, head: onBranch("from-terminal") }
      : worktree,
  ),
});

function change(
  app: Harness,
  root: RepositoryRoot,
  next: (snapshot: RepositorySnapshot) => unknown,
) {
  const { snapshots } = app.bridge.world;
  snapshots.set(root, snapshotSchema.parse(next(snapshots.get(root)!)));
}

async function palette(app: Harness) {
  await app.press("p", { ctrlKey: true });
  const titles = paletteTitles();
  await app.press("Escape");
  return titles;
}

it("an outside file write rereads only that worktree's status, and its uncommitted changes follow", async () => {
  const app = await mountApp();
  expect(summaryOf("Uncommitted changes in pin-feature,")).toBe(
    "Uncommitted changes in pin-feature, 1 modified",
  );
  app.bridge.world.statuses.set(PIN_FEATURE, {
    ...featureStatus(),
    entries: [...featureStatus().entries, unstaged("saved-in-editor.txt")],
  });
  app.bridge.reset();
  await app.outsideChange(PIN_FEATURE, ["files"]);
  expect(requests(app)).toMatchInlineSnapshot(`
    [
      "worktreeStatus /fixture/pin-feature",
    ]
  `);
  expect(summaryOf("Uncommitted changes in pin-feature,")).toBe(
    "Uncommitted changes in pin-feature, 2 modified",
  );

  app.bridge.world.statuses.set(PIN, {
    ...pinStatus(),
    entries: [...pinStatus().entries, unstaged("saved-in-editor.txt")],
  });
  app.bridge.reset();
  await app.outsideChange(PIN, ["files", "index"]);
  expect(
    requests(app),
    "the active worktree's merge state follows its changes, as it does today",
  ).toMatchInlineSnapshot(`
    [
      "worktreeStatus /fixture/pin",
      "mergeState /fixture/pin",
    ]
  `);
  expect(summaryOf("Uncommitted changes in pin,")).toBe(
    "Uncommitted changes in pin, 3 modified",
  );
});

it("an outside commit, branch, stash, and checkout reread history and refs the way an outside write does", async () => {
  const app = await mountApp();
  change(app, PIN, committed);
  app.bridge.reset();
  await app.outsideChange(PIN, ["refs"]);
  expect(requests(app)).toMatchInlineSnapshot(`
    [
      "overview /fixture/pin local",
      "snapshot /fixture/pin",
      "undoHistory /fixture/pin",
      "mergeState /fixture/pin",
      "snapshot /fixture/pin",
      "preparePush /fixture/pin",
      "worktreeStatus /fixture/pin",
      "worktreeStatus /fixture/pin-feature",
    ]
  `);
  expect(historyRow("Made in a terminal,")).toBeTruthy();
  expect(refRow("refs/heads/from-terminal")).toBeTruthy();

  change(app, PIN, stashed);
  await app.outsideChange(PIN, ["refs"]);
  expect(await palette(app)).toContain(
    "On main: stashed in a terminal (Stash)",
  );

  change(app, PIN, switched);
  await app.outsideChange(PIN, ["index", "refs"]);
  expect(refRow("refs/heads/from-terminal")?.classList).toContain("head");
  expect(refRow("refs/heads/main")?.classList).not.toContain("head");
});

it("a commit in a linked worktree, reported for every worktree that shares its refs, rereads the repository once", async () => {
  const app = await mountApp();
  app.bridge.reset();
  await app.act(() => {
    app.bridge.outsideChange(PIN_FEATURE, ["index", "refs"]);
    app.bridge.outsideChange(PIN, ["refs"]);
  });
  expect(requests(app)).toMatchInlineSnapshot(`
    [
      "overview /fixture/pin local",
      "snapshot /fixture/pin",
      "undoHistory /fixture/pin",
      "mergeState /fixture/pin",
      "snapshot /fixture/pin",
      "preparePush /fixture/pin",
      "worktreeStatus /fixture/pin",
      "worktreeStatus /fixture/pin-feature",
    ]
  `);
});

it("a rebase started in a terminal opens its panel without a refocus", async () => {
  const app = await mountApp();
  const title = "Rebasing main onto origin/main · commit 2 of 3";
  expect(query("region", title)).toBeNull();
  app.bridge.world.merges.set(PIN, rebaseInProgress(PIN, ["notes.txt"]));
  app.bridge.reset();
  await app.outsideChange(PIN, ["operation"]);
  expect(requests(app)).toMatchInlineSnapshot(`
    [
      "mergeState /fixture/pin",
      "operationProbe /fixture/pin",
    ]
  `);
  expect(get("region", title).textContent).toContain("666666 Rebased commit");
  expect(query("region", "Branch merge")).toBeNull();
});

it("a change in another listed repository refreshes that repository and never reads the open snapshot", async () => {
  const app = await mountApp();
  app.bridge.reset();
  await app.outsideChange(OTHER, ["files", "index"]);
  expect(requests(app), "its statuses are not on screen").toEqual([]);
  await app.outsideChange(OTHER, ["operation", "refs"]);
  expect(requests(app)).toMatchInlineSnapshot(`
    [
      "overview /fixture/other local",
      "operationProbe /fixture/other",
      "preparePush /fixture/other",
    ]
  `);
  expect(app.bridge.count("snapshot")).toBe(0);
});

it("a change while the document is hidden rereads nothing", async () => {
  const app = await mountApp();
  app.bridge.reset();
  app.dom.setHidden(true);
  await app.outsideChange(PIN, ["files", "index", "operation", "refs"]);
  await app.outsideChange(OTHER, ["operation", "refs"]);
  expect(requests(app)).toEqual([]);
});

async function stageAll(during: string[] | null) {
  const app = await mountApp();
  await app.click(historyRow("Uncommitted changes in pin,"));
  const write = app.bridge.hold("write", PIN);
  app.bridge.reset();
  await app.click(get("button", "Stage all"));
  await write.arrived;
  if (during) await app.outsideChange(PIN, during);
  write.release();
  await app.settle();
  return requests(app);
}

async function commit(during: string[] | null) {
  const app = await mountApp();
  await app.click(historyRow("Uncommitted changes in pin,"));
  await app.type(get("textbox", "Summary"), "Ship it");
  const write = app.bridge.hold("write", PIN);
  app.bridge.reset();
  await app.click(get("button", "Commit to main"));
  await write.arrived;
  if (during) await app.outsideChange(PIN, during);
  write.release();
  await app.settle();
  return requests(app);
}

it("a change while L1 Git stages adds nothing to the write's own reread", async () => {
  const alone = await stageAll(null);
  expect(await stageAll(["files", "index"])).toEqual(alone);
  expect(alone, "the staging pin in App.refresh.pin.test.tsx")
    .toMatchInlineSnapshot(`
    [
      "write /fixture/pin stageFiles",
      "undoHistory /fixture/pin",
      "worktreeStatus /fixture/pin",
      "overview /fixture/pin local",
      "undoHistory /fixture/pin",
      "mergeState /fixture/pin",
      "snapshot /fixture/pin",
      "preparePush /fixture/pin",
      "worktreeStatus /fixture/pin",
      "worktreeStatus /fixture/pin-feature",
    ]
  `);
});

it("a change while L1 Git commits adds nothing to the write's own reread", async () => {
  const alone = await commit(null);
  expect(await commit(["index", "refs"])).toEqual(alone);
  expect(alone.filter((line) => line === "snapshot /fixture/pin")).toEqual(
    Array(3).fill("snapshot /fixture/pin"),
  );
});

it("the watch set is the catalog plus the open repository's worktrees, and follows a removed repository", async () => {
  const app = await mountApp();
  expect(app.bridge.watched()).toEqual([PIN, OTHER, PIN_FEATURE]);
  await app.contextMenu(repositoryRow(OTHER));
  await app.click(get("menuitem", "Remove"));
  expect(app.bridge.watched()).toEqual([PIN, PIN_FEATURE]);
  await app.contextMenu(repositoryRow(PIN));
  await app.click(get("menuitem", "Remove"));
  expect(app.bridge.watched(), "nothing is open or listed").toEqual([]);
  expect(app.bridge.log.some(({ op }) => op === "watch")).toBe(false);
});

it("a worktree added in a terminal joins the watch set once the repository is reread", async () => {
  const app = await mountApp();
  const added = "/fixture/pin-hotfix" as RepositoryRoot;
  change(app, PIN, (snapshot) => ({
    ...snapshot,
    worktrees: [
      ...snapshot.worktrees,
      {
        root: added,
        name: "pin-hotfix",
        head: onBranch("feature", C5),
        current: false,
        main: false,
      },
    ],
  }));
  app.bridge.world.statuses.set(added, {
    ...featureStatus(),
    root: added,
    entries: [unstaged("hotfix.txt")],
  });
  await app.outsideChange(PIN, ["worktrees"]);
  expect(app.bridge.watched()).toEqual([PIN, OTHER, PIN_FEATURE, added]);
  expect(historyRow("Uncommitted changes in pin-hotfix,")).toBeTruthy();
});
