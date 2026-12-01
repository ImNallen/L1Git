import { toolbarItem } from "./test/appHarness";
// @vitest-environment happy-dom
import { expect, it } from "vitest";
import {
  dialogs,
  get,
  historyRow,
  installHarness,
  mountApp,
  query,
  refRow,
} from "./test/appHarness";
import type { Harness } from "./test/appHarness";
import { Refusal } from "./test/fakeBridge";
import {
  C3,
  C4,
  C5,
  C6,
  history,
  PIN,
  rebaseInProgress,
  STAMP,
} from "./test/fixtures";
import type { Applied, RepositoryRoot } from "./domain/repository";

installHarness();

const TITLE = "Rebasing main onto origin/main · commit 2 of 3";

const panel = () => get("region", TITLE);

const writes = (app: Harness) =>
  app.bridge.log
    .filter((request) => request.op === "write")
    .map(({ operation, expect }) => ({ operation, expect }));

const of = {
  branch: "refs/heads/main",
  onto: C3,
  origHead: C4,
  step: C6,
};

it("a rebase started in a terminal opens its panel on the next refocus", async () => {
  const app = await mountApp();
  expect(query("region", TITLE)).toBeNull();
  app.bridge.world.merges.set(PIN, rebaseInProgress(PIN, ["notes.txt"]));
  await app.refocusWindow();
  expect(panel().textContent).toContain("666666 Rebased commit");
  expect(panel().textContent).toContain(
    "All conflicts are resolved. Review the result, then continue.",
  );
  expect(query("region", "Branch merge")).toBeNull();
  expect(query("button", /^Finish/)).toBeNull();
});

it("Continue is held until every conflict is resolved", async () => {
  const app = await mountApp({
    world: (world) =>
      world.merges.set(
        PIN,
        rebaseInProgress(PIN, ["notes.txt"], {
          unresolved: ["notes.txt"],
          tree: null,
        }),
      ),
  });
  expect(panel().textContent).toContain(
    "1 file still has a conflict. Resolve it, then continue the rebase.",
  );
  app.bridge.reset();
  const button = get("button", "Continue rebase");
  expect(button.getAttribute("aria-disabled")).toBe("true");
  expect(button.getAttribute("title")).toBe(
    "Resolve every conflicted file first.",
  );
  await app.click(button);
  expect(app.bridge.count("write")).toBe(0);
});

it("Continue that ends the rebase lands one Undo for the whole rebase", async () => {
  const app = await mountApp({
    world: (world) =>
      world.merges.set(PIN, rebaseInProgress(PIN, ["notes.txt"])),
  });
  app.bridge.respond("write", (request, world, fallback) => {
    const entry = fallback() as Applied;
    world.merges.delete(request.path as RepositoryRoot);
    world.histories.set(request.path as RepositoryRoot, history(entry));
    return entry;
  });
  app.bridge.reset();
  await app.click(get("button", "Continue rebase"));
  expect(writes(app)).toEqual([
    {
      operation: { kind: "continueRebase", of, staged: STAMP, tree: C3 },
      expect: { head: { kind: "detached", oid: C5 } },
    },
  ]);
  expect(query("region", TITLE)).toBeNull();
  expect(
    await toolbarItem(app, "More", "Undo Rebase main onto origin/main"),
  ).toBeTruthy();
});

it("Continue that stops on the next commit moves the panel there, with no failure notice", async () => {
  const app = await mountApp({
    world: (world) =>
      world.merges.set(PIN, rebaseInProgress(PIN, ["notes.txt"])),
  });
  app.bridge.respond("write", (_request, world) => {
    world.merges.set(
      PIN,
      rebaseInProgress(PIN, ["later.txt"], {
        step: C4,
        done: 3,
        unresolved: ["later.txt"],
        tree: null,
      }),
    );
    throw new Refusal({
      kind: "rebaseStopped",
      message:
        "The rebase stopped on a conflict in commit 3 of 3. Resolve it, then continue or abort the rebase.",
      output: "",
    });
  });
  await app.click(get("button", "Continue rebase"));
  expect(
    get("region", "Rebasing main onto origin/main · commit 3 of 3"),
  ).toBeTruthy();
  expect(query("alert", /Could not/)).toBeNull();
});

it("a hook that stops the commit shows what Git printed in the panel", async () => {
  const app = await mountApp({
    world: (world) =>
      world.merges.set(PIN, rebaseInProgress(PIN, ["notes.txt"])),
  });
  app.bridge.fail("write", {
    kind: "rebaseStopped",
    message:
      "Git did not commit this step, so the rebase is still on commit 2 of 3 and the result stays staged. Fix what Git reported, then continue or abort the rebase.",
    output: "prepare-commit-msg said no\n",
  });
  await app.click(get("button", "Continue rebase"));
  const alert = get("alert", /Git did not commit this step/);
  expect(alert.textContent).toContain("prepare-commit-msg said no");
  expect(panel()).toBeTruthy();
});

it("a step whose result matches HEAD offers Skip commit instead of Continue", async () => {
  const app = await mountApp({
    world: (world) =>
      world.merges.set(
        PIN,
        rebaseInProgress(PIN, ["notes.txt"], { empty: true }),
      ),
  });
  expect(query("button", "Continue rebase")).toBeNull();
  expect(panel().textContent).toContain(
    "The staged result matches HEAD, so this commit has nothing left to apply. Skip it to go on with the rebase.",
  );
  app.bridge.reset();
  await app.click(get("button", "Skip commit"));
  expect(writes(app)).toEqual([
    {
      operation: { kind: "skipRebase", of, staged: STAMP },
      expect: { head: { kind: "detached", oid: C5 } },
    },
  ]);
});

it("Abort asks first, names what it discards, and puts the branch back", async () => {
  const app = await mountApp({
    world: (world) =>
      world.merges.set(PIN, rebaseInProgress(PIN, ["notes.txt"])),
  });
  app.bridge.reset();
  await app.click(get("button", "Abort rebase…"));
  expect(dialogs()).toEqual(["Abort this rebase?"]);
  const dialog = get("dialog", "Abort this rebase?");
  expect(dialog.textContent).toContain(
    "main goes back to 4444444 exactly as before you started.",
  );
  expect(get("region", "Discarded").textContent).toContain(
    "The commit already rebased onto origin/main",
  );
  expect(dialog.textContent).toContain(
    "A staged change outside the commit's files, or an unstaged edit outside a conflicted file, blocks Abort.",
  );
  expect(app.bridge.count("rebaseAbort")).toBe(0);
  await app.click(get("button", "Abort rebase"));
  expect(app.bridge.log.filter(({ op }) => op === "rebaseAbort")).toEqual([
    {
      op: "rebaseAbort",
      path: PIN,
      of,
      head: { kind: "detached", oid: C5 },
    },
  ]);
  expect(query("region", TITLE)).toBeNull();
  expect(get("region", "Rebase").textContent).toContain("Rebase aborted.");
});

it("the inspector shows the rebase with no commit message fields", async () => {
  const app = await mountApp({
    world: (world) =>
      world.merges.set(PIN, rebaseInProgress(PIN, ["notes.txt"])),
  });
  await app.click(historyRow("Uncommitted changes in pin,"));
  await app.click(get("button", "1 of 1 resolved"));
  const inspector = get("complementary", "Commit inspector");
  expect(inspector.textContent).toContain(
    "Continue commits “Rebased commit” on HEAD with its own message, then goes on with the rest of the rebase. main moves only when the rebase ends.",
  );
  expect(inspector.textContent).toContain(
    "Once the rebase ends, Undo puts main back where it was.",
  );
  expect(query("region", "Commit message")).toBeNull();
  expect(query("group", "Commit")).toBeNull();
});

const REVIEW = "Rebase onto origin/main";

/** Each distinct review read. A remount reads the same one again. */
const reviews = (app: Harness) =>
  [
    ...new Set(
      app.bridge.log
        .filter((request) => request.op === "rebaseReview")
        .map((request) => JSON.stringify(request)),
    ),
  ].map((request) => JSON.parse(request) as unknown);

const recorded = (app: Harness) =>
  app.bridge.respond("write", (request, world, fallback) => {
    const entry = fallback() as Applied;
    world.histories.set(request.path as RepositoryRoot, history(entry));
    return entry;
  });

async function reviewFromMenu(app: Harness) {
  await app.click(get("button", /^origin/));
  await app.contextMenu(refRow("refs/remotes/origin/main")!);
  await app.click(get("menuitem", "Rebase main onto origin/main…"));
}

it("the branch menu reviews a rebase onto the selected branch, and Rebase writes what it showed and lands one Undo", async () => {
  const app = await mountApp();
  recorded(app);
  app.bridge.reset();
  await reviewFromMenu(app);
  expect(dialogs()).toEqual([REVIEW]);
  expect(reviews(app)).toEqual([
    { op: "rebaseReview", path: PIN, reference: "refs/remotes/origin/main" },
  ]);
  const dialog = get("dialog", REVIEW);
  const pair = dialog.querySelector(".merge-pair")!.textContent;
  expect(pair).toContain(`refs/heads/main${C4}`);
  expect(pair).toContain(`refs/remotes/origin/main${C3}`);
  expect(dialog.textContent).toContain(
    "Replays 3 commits of main onto origin/main, one at a time.",
  );
  expect(dialog.textContent).toContain(
    "Applies cleanly. Undo puts main back where it was.",
  );
  expect(app.bridge.count("write")).toBe(0);

  await app.click(get("button", "Rebase", dialog));
  expect(writes(app)).toEqual([
    {
      operation: {
        kind: "rebase",
        branch: "refs/heads/main",
        onto: {
          kind: "branch",
          reference: "refs/remotes/origin/main",
          oid: C3,
        },
      },
      expect: {
        head: { kind: "attached", reference: "refs/heads/main", oid: C4 },
      },
    },
  ]);
  expect(dialogs()).toEqual([]);
  expect(get("status", /Rebased main/).textContent).toBe(
    "Rebased main onto origin/main.Undo",
  );
  expect(
    await toolbarItem(app, "More", "Undo Rebase main onto origin/main"),
  ).toBeTruthy();
});

it("the palette reviews a rebase of the current branch onto the selected branch", async () => {
  const app = await mountApp();
  await app.click(refRow("refs/heads/topic")!);
  app.bridge.reset();
  await app.runPaletteItem("Rebase current branch onto selected branch…");
  expect(dialogs()).toEqual(["Rebase onto topic"]);
  expect(reviews(app)).toEqual([
    { op: "rebaseReview", path: PIN, reference: "refs/heads/topic" },
  ]);
  expect(get("dialog", "Rebase onto topic").textContent).toContain(
    `refs/heads/topic${C6}`,
  );
  expect(app.bridge.count("write")).toBe(0);
});

it("a rebase that stops closes the review and opens the rebase panel", async () => {
  const app = await mountApp();
  app.bridge.respond("write", (_request, world) => {
    world.merges.set(
      PIN,
      rebaseInProgress(PIN, ["notes.txt"], {
        unresolved: ["notes.txt"],
        tree: null,
      }),
    );
    throw new Refusal({
      kind: "rebaseStopped",
      message:
        "The rebase stopped on a conflict in commit 2 of 3. Resolve it, then continue or abort the rebase.",
      output: "",
    });
  });
  await reviewFromMenu(app);
  await app.click(get("button", "Rebase", get("dialog", REVIEW)));
  expect(dialogs()).toEqual([]);
  expect(panel().textContent).toContain(
    "1 file still has a conflict. Resolve it, then continue the rebase.",
  );
  expect(query("alert", /Could not/)).toBeNull();
});

it("a branch that moved since the review keeps the review open with the reason and reads it again", async () => {
  const app = await mountApp();
  const message =
    "origin/main moved since L1 Git showed the rebase, so nothing changed. Review it again.";
  app.bridge.fail("write", {
    kind: "staleView",
    reason: "branchChanged",
    message,
  });
  await reviewFromMenu(app);
  app.bridge.reset();
  await app.click(get("button", "Rebase", get("dialog", REVIEW)));
  expect(dialogs()).toEqual([REVIEW]);
  expect(get("alert", /moved since/).textContent).toBe(message);
  expect(app.bridge.count("rebaseReview")).toBeGreaterThan(0);
  expect(query("alert", /Could not rebase/)).toBeNull();
});
