// @vitest-environment happy-dom
import { expect, it, vi } from "vitest";
import type { PullRequest, ReviewThread } from "./domain/pullRequest";
import type { RangeFile } from "./domain/range";
import { markOf } from "./domain/viewedFiles";
import { get, installHarness, query } from "./test/appHarness";
import type { Harness } from "./test/appHarness";
import { pullKey } from "./test/fakeBridge";
import type { Bridge } from "./test/fakeBridge";
import { box, choose, head, oid, words } from "./test/lineComments";
import {
  at,
  open,
  page,
  pull as anyPull,
  tab,
  visit,
} from "./test/pullRequests";

installHarness();

const DAY = 86_400_000;

const replayed = oid("5");
const reviewed = { oid: oid("e"), at: at(3) };
const file = (path: string, fields: Partial<RangeFile> = {}): RangeFile => ({
  path,
  status: "M",
  from: null,
  similarity: null,
  added: 2,
  deleted: 1,
  oldBlob: oid("1"),
  newBlob: oid("2"),
  oldMode: "100644",
  newMode: "100644",
  submodule: false,
  ...fields,
});
/** The pull request now: a.ts the author changed again, b.ts only the rebase moved, c.ts and d.ts as reviewed. */
const now = [
  file("src/a.ts", { newBlob: oid("3") }),
  file("src/b.ts", { oldBlob: oid("4"), newBlob: oid("6") }),
  file("src/c.ts"),
  file("src/d.ts"),
];
const asReviewed = [file("src/a.ts"), file("src/b.ts"), now[2]!, now[3]!];
const since = [file("src/a.ts", { added: 1, deleted: 1 })];
const own = (path: string) =>
  path === "src/a.ts"
    ? "@@ -10,3 +10,4 @@\n one\n-two\n+TWO\n+AND\n three\n"
    : "@@ -1,1 +1,1 @@\n-x\n+y\n";
const patchOf = (path: string, lines: string) => ({
  path,
  patch: {
    kind: "text",
    patch: `diff --git a/${path} b/${path}\n--- a/${path}\n+++ b/${path}\n${lines}`,
    lossy: false,
  },
});
const rebased = {
  id: "F1",
  kind: "forcePushed" as const,
  from: oid("e"),
  to: head,
  by: "maja",
  at: at(4),
};
const pull = (fields: Partial<PullRequest> = {}) =>
  anyPull(1, {
    changedFiles: 4,
    additions: 8,
    deletions: 4,
    reviewed,
    timeline: page([rebased]),
    ...fields,
  });

function answer(bridge: Bridge) {
  bridge.respond("rangeFiles", () => ({
    kind: "ready",
    mergeBase: oid("a"),
    files: now,
    contentMissing: false,
    shallow: false,
  }));
  bridge.respond("sinceReview", () => ({
    kind: "ready",
    since: replayed,
    fromBase: { kind: "leftOut" },
    reviewed: asReviewed,
    files: since,
    contentMissing: false,
  }));
  bridge.respond("rangePatches", (request) =>
    request.mergeBase === replayed
      ? [
          patchOf(
            "src/a.ts",
            "@@ -10,4 +10,4 @@\n one\n TWO\n-and\n+AND\n three\n",
          ),
        ]
      : now.map(({ path }) => patchOf(path, own(path))),
  );
}

async function openFiles(
  fields: Partial<PullRequest> = {},
  more: (bridge: Bridge) => void = () => {},
  view: "one" | "all" = "one",
  stored: Record<string, string> = {},
): Promise<Harness> {
  const app = await visit({
    stored: {
      "l1git.filesChanged.v1": JSON.stringify({
        version: 1,
        diffStyle: "unified",
        view,
      }),
      ...stored,
    },
    bridge: (bridge) => {
      answer(bridge);
      more(bridge);
    },
    world: (world) => {
      world.host.details.set(pullKey("octo/pin", 1), pull(fields));
    },
  });
  await open(app, 1);
  await app.click(tab("Files changed"));
  await frames(app);
  return app;
}
async function frames(app: Harness) {
  for (let frame = 0; frame < 5; frame += 1) await app.flushFrames();
}
const panel = () => get("tabpanel", /^Files changed/);
const place = () => document.querySelector(".files-position")?.textContent;
const path = () =>
  document.querySelector(".files-toolbar .file-diff-path")?.textContent;
const toggle = (name: RegExp) => get("button", name, panel());
const notice = () =>
  panel().querySelector(".since-notice, .since-stopped")?.textContent ?? null;
const chips = () =>
  [...document.querySelectorAll(".thread-chip-row")].map(
    (row) => row.textContent,
  );

it("opens at what changed since your review, and shows all changes in one click", async () => {
  // The fixture's times are fixed, so the age it shows depends on today.
  vi.useFakeTimers({
    toFake: ["Date"],
    now: new Date(at(0)).getTime() + 2 * DAY,
  });
  try {
    const app = await openFiles();
    expect(tab("Files changed").textContent).toBe("Files changed1 new");
    expect(toggle(/^Since your last review/).textContent).toBe(
      "Since your last review1",
    );
    expect(toggle(/^Since your last review/).getAttribute("aria-pressed")).toBe(
      "true",
    );
    expect(panel().querySelector(".since-reviewed")?.textContent).toMatch(
      /^OYou reviewed eeeeeee .+ ago\.$/,
    );
    expect(place()).toBe("1 of 1");
    expect(path()).toBe("src/a.ts");
    expect(
      get("complementary", "Pull request details").querySelector(
        ".files-section h3",
      )?.textContent,
    ).toBe("Since your last review1 of 4+1−1");
    expect(panel().querySelector(".files-toolbar")?.textContent).toContain(
      "+1−1since your review",
    );
    expect(panel().querySelector(".files-next")?.textContent).toContain(
      "That's everything new in this file.",
    );
    expect(
      app.bridge.log.filter(({ op }) => op === "sinceReview"),
    ).toMatchObject([{ base: "b".repeat(40), reviewed: oid("e"), head }]);

    await app.click(toggle(/^All changes/));
    expect(place(), "at the same file").toBe("1 of 4");
    expect(path()).toBe("src/a.ts");
    expect(panel().querySelector(".files-next")?.textContent).not.toContain(
      "everything new",
    );
    await app.click(toggle(/^Since your last review/));
    expect(place()).toBe("1 of 1");
  } finally {
    vi.useRealTimers();
  }
});

it("shows what changed since your review in All files too", async () => {
  const app = await openFiles({}, () => {}, "all");
  const headers = () =>
    [...panel().querySelectorAll("diffs-container")].map(
      (each) =>
        each.shadowRoot?.querySelector(".files-header")?.textContent ??
        each.querySelector(".files-header")?.textContent,
    );
  expect(panel().querySelector(".files-all")?.textContent).toContain("1 file");
  expect(headers().join()).toContain("src/a.ts+1−1since your review");
  await app.click(get("button", "Show them"));
  await frames(app);
  expect(panel().querySelector(".files-all")?.textContent).toContain("2 files");
});

const VIEWED = "l1git.viewed.v1";
/** What you marked viewed as you reviewed: every file of the pull request then. */
const viewedAtReview = {
  [VIEWED]: JSON.stringify({
    version: 1,
    pulls: [{ pull: "octo/pin#1", marks: asReviewed.map(markOf) }],
  }),
};
const viewedBox = () => get("checkbox", "Viewed", panel()) as HTMLInputElement;
const progress = () => document.querySelector(".files-progress")?.textContent;

it("keeps the mark of a file main alone changed, in both views", async () => {
  const app = await openFiles({}, () => {}, "one", viewedAtReview);
  expect(viewedBox().checked, "a.ts changed again").toBe(false);
  await app.click(get("button", "Show them"));
  await app.press("j");
  expect(path()).toBe("src/b.ts");
  expect(viewedBox().checked, "only the rebase moved b.ts").toBe(true);
  await app.click(toggle(/^All changes/));
  expect(progress()).toBe("Viewed3 of 4");
  const pulls = (
    JSON.parse(localStorage.getItem(VIEWED) ?? "{}") as {
      pulls: { marks: string[] }[];
    }
  ).pulls;
  expect(pulls[0]?.marks).toHaveLength(5);
});

it("keeps a file you unmark before the since read lands unmarked once it does", async () => {
  // b.ts was carried on an earlier look, so it has its mark as reviewed and now.
  const carriedBefore = {
    [VIEWED]: JSON.stringify({
      version: 1,
      pulls: [
        {
          pull: "octo/pin#1",
          marks: [...asReviewed.map(markOf), markOf(now[1]!)],
        },
      ],
    }),
  };
  let held: ReturnType<Bridge["hold"]> | null = null;
  const app = await openFiles(
    {},
    (bridge) => {
      held = bridge.hold("sinceReview");
    },
    "one",
    carriedBefore,
  );
  await app.click(toggle(/^All changes/));
  await app.press("j");
  expect(path()).toBe("src/b.ts");
  expect(viewedBox().checked).toBe(true);
  await app.click(viewedBox());
  expect(viewedBox().checked).toBe(false);
  held!.release();
  await app.settle();
  await frames(app);
  expect(path()).toBe("src/b.ts");
  expect(viewedBox().checked, "the carry doesn't bring it back").toBe(false);
  expect(progress(), "c.ts and d.ts").toBe("Viewed2 of 4");
});

it("keeps a file you unmark unmarked after the next rebase", async () => {
  const app = await openFiles({}, () => {}, "one", viewedAtReview);
  await app.click(toggle(/^All changes/));
  await app.press("j");
  expect(path()).toBe("src/b.ts");
  await app.click(viewedBox());
  expect(viewedBox().checked).toBe(false);
  const again = now.map((each) =>
    each.path === "src/b.ts" ? { ...each, newBlob: oid("7") } : each,
  );
  app.bridge.respond("rangeFiles", () => ({
    kind: "ready",
    mergeBase: oid("a"),
    files: again,
    contentMissing: false,
    shallow: false,
  }));
  await app.click(get("button", "Pull requests"));
  await open(app, 1);
  await app.click(tab("Files changed"));
  await frames(app);
  await app.click(toggle(/^All changes/));
  expect(progress(), "c.ts and d.ts").toBe("Viewed2 of 4");
});

it("lists unchanged files in one folded row, and opens one in All changes", async () => {
  const app = await openFiles();
  const inspector = () => get("complementary", "Pull request details");
  const trees = () =>
    [...inspector().querySelectorAll("file-tree-container")].map((tree) =>
      [
        ...(tree.shadowRoot?.querySelectorAll("[data-item-type=file]") ?? []),
      ].map((row) => row.getAttribute("data-item-path")),
    );
  const row = (name: RegExp) => get("button", name, inspector());
  expect(trees()).toEqual([["src/a.ts"]]);
  expect(row(/^Unchanged since your review/).textContent).toBe(
    "Unchanged since your review2",
  );
  expect(
    row(/^Unchanged since your review/).getAttribute("aria-expanded"),
  ).toBe("false");
  expect(row(/^Changed only by the rebase/).textContent).toBe(
    "Changed only by the rebase1",
  );

  await app.click(row(/^Changed only by the rebase/));
  expect(trees(), "the same as Show them").toEqual([
    ["src/a.ts"],
    ["src/b.ts"],
  ]);
  expect(get("button", "Hide them")).toBeTruthy();

  await app.click(row(/^Unchanged since your review/));
  expect(trees()).toEqual([
    ["src/a.ts"],
    ["src/c.ts", "src/d.ts"],
    ["src/b.ts"],
  ]);
  const unchanged = inspector().querySelectorAll("file-tree-container")[1]!;
  await app.click(
    unchanged.shadowRoot!.querySelector<HTMLElement>(
      '[data-item-path="src/d.ts"]',
    )!,
  );
  expect(toggle(/^All changes/).getAttribute("aria-pressed")).toBe("true");
  expect(place()).toBe("4 of 4");
  expect(path()).toBe("src/d.ts");
});

it("shows the files main alone changed when asked", async () => {
  const app = await openFiles();
  expect(notice()).toBe(
    "maja rebased onto main after your review. 1 file changed only because of main, so it's hidden.Show them",
  );
  await app.click(get("button", "Show them"));
  expect(place()).toBe("1 of 2");
  expect(notice()).toBe(
    "maja rebased onto main after your review. 1 file changed only because of main, listed after the others.Hide them",
  );
  await app.press("j");
  expect(path()).toBe("src/b.ts");
  expect(panel().querySelector(".files-toolbar")?.textContent).not.toContain(
    "since your review",
  );
  await app.click(get("button", "Hide them"));
  expect(place()).toBe("1 of 1");
});

it("shows all changes, and says why, when the commit you reviewed can't be had", async () => {
  const app = await openFiles({}, (bridge) => {
    bridge.respond("sinceReview", () => ({
      kind: "missing",
      oids: [oid("e")],
    }));
    bridge.respond("fetchCommits", () => ({ kind: "noRemote" }));
  });
  expect(notice()).toBe(
    "Couldn't get eeeeeee, the commit you reviewed, so this shows all changes. This clone has no remote for octo/pin.Retry",
  );
  expect(place()).toBe("1 of 4");
  expect(
    app.bridge.log.filter(({ op }) => op === "fetchCommits"),
  ).toMatchObject([{ oids: [oid("e")] }]);
  expect(query("button", /^Since your last review/)).toBeNull();
  expect(tab("Files changed").textContent).toBe("Files changed4");

  const gone = await openFiles({ reviewed: { oid: null, at: at(3) } });
  expect(notice()).toBe(
    "Your review was of a commit GitHub no longer has, so this shows all changes.",
  );
  expect(place()).toBe("1 of 4");
  expect(
    gone.bridge.log.filter(({ op }) => op === "sinceReview"),
    "no Git call",
  ).toEqual([]);
});

it("comments on a new line at the head's line number, and on no old one", async () => {
  const app = await openFiles();
  await choose(app, 12, 12, "change-deletion");
  expect(box()).toBeNull();
  expect(panel().textContent).toContain(
    "In Since your last review, comments go on new lines. Switch to All changes to comment on old ones.",
  );
  await choose(app, 12);
  await app.type(words(), "Why upper case?");
  await app.click(get("button", "Add single comment"));
  await app.settle();
  expect(app.bridge.world.host.mutations).toEqual([
    {
      kind: "singleComment",
      pull: "PR_1",
      commit: head,
      lines: { path: "src/a.ts", side: "right", line: 12, start: null },
      body: "Why upper case?",
    },
  ]);
});

const thread = (id: string, fields: Partial<ReviewThread>): ReviewThread => ({
  id,
  review: null,
  path: "src/a.ts",
  line: 12,
  startLine: null,
  originalLine: 12,
  originalStartLine: null,
  side: "right",
  outdated: false,
  resolved: false,
  hunk: "",
  can: { reply: true, resolve: true, unresolve: false },
  comments: page([
    { id: `${id}-1`, by: "sara", at: at(2), body: `Says ${id}` },
  ]),
  ...fields,
});

it("places a right-side thread on its line, and a left-side one above the diff", async () => {
  const app = await openFiles({
    threads: page([
      thread("new", {}),
      thread("old", { side: "left", line: 11 }),
    ]),
  });
  expect(chips()).toEqual(["S1 commentsara: “Says new”"]);
  expect(get("button", "1 comment that isn't on a line here")).toBeTruthy();
  await app.click(toggle(/^All changes/));
  await frames(app);
  expect(chips(), "both have lines in All changes").toEqual([
    "S1 commentsara: “Says new”",
    "S1 commentsara: “Says old”",
  ]);
});

it("shows a thread on an old line in All changes, where its line is drawn", async () => {
  const app = await openFiles({
    threads: page([thread("old", { side: "left", line: 11 })]),
  });
  expect(place()).toBe("1 of 1");
  await app.click(tab("Conversation"));
  await app.click(get("button", /^Threads/));
  await app.click(get("button", /Says old/));
  await app.click(get("button", "Show in diff"));
  await frames(app);
  expect(toggle(/^All changes/).getAttribute("aria-pressed")).toBe("true");
  expect(place()).toBe("1 of 4");
  expect(chips()).toEqual(["S1 commentsara: “Says old”"]);
});

it("says a file has no contents here when the since read couldn't read them", async () => {
  await openFiles({}, (bridge) =>
    bridge.respond("sinceReview", () => ({
      kind: "ready",
      since: replayed,
      fromBase: { kind: "leftOut" },
      reviewed: asReviewed,
      files: [file("src/a.ts", { added: null, deleted: null })],
      contentMissing: true,
    })),
  );
  expect(path()).toBe("src/a.ts");
  expect(panel().textContent).toContain(
    "This is a partial clone, and file contents aren't on this computer.",
  );
});

it("takes no comment outside the pull request's own hunks when its patch came by itself", async () => {
  const app = await openFiles({}, (bridge) => {
    bridge.respond("rangePatches", (request) =>
      request.mergeBase === replayed
        ? [
            patchOf(
              "src/a.ts",
              "@@ -10,4 +10,4 @@\n one\n TWO\n-and\n+AND\n three\n",
            ),
          ]
        : now.map(({ path }) =>
            path === "src/a.ts"
              ? { path, patch: null }
              : patchOf(path, own(path)),
          ),
    );
    bridge.respond(
      "filePatch",
      () => patchOf("src/a.ts", own("src/b.ts")).patch,
    );
  });
  await choose(app, 12);
  expect(box()).toBeNull();
  expect(panel().textContent).toContain(
    "GitHub takes comments only on lines this pull request changes. Choose lines inside one of its hunks.",
  );
});

it("counts a file the pull request no longer changes among the files it counts", async () => {
  // You reviewed c.ts and x.ts. Since then the author took x.ts back out.
  const kept = file("src/c.ts");
  await openFiles({ changedFiles: 1 }, (bridge) => {
    bridge.respond("rangeFiles", () => ({
      kind: "ready",
      mergeBase: oid("a"),
      files: [kept],
      contentMissing: false,
      shallow: false,
    }));
    bridge.respond("sinceReview", () => ({
      kind: "ready",
      since: replayed,
      fromBase: { kind: "leftOut" },
      reviewed: [kept, file("src/x.ts")],
      files: [file("src/x.ts", { newBlob: oid("1") })],
      contentMissing: false,
    }));
    bridge.respond("rangePatches", (request) =>
      request.mergeBase === replayed
        ? [patchOf("src/x.ts", own("src/x.ts"))]
        : [patchOf("src/c.ts", own("src/c.ts"))],
    );
  });
  expect(tab("Files changed").textContent).toBe("Files changed1 new");
  expect(
    get("complementary", "Pull request details").querySelector(
      ".files-section h3 .count",
    )?.textContent,
  ).toBe("1 of 2");
});
