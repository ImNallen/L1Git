// @vitest-environment happy-dom
import { expect, it } from "vitest";
import {
  get,
  historyRow,
  inspectorTitle,
  installHarness,
  mountApp,
  query,
  selectedRow,
} from "./test/appHarness";
import type { Harness } from "./test/appHarness";
import { C1, PIN } from "./test/fixtures";
import { oidSchema, snapshotSchema } from "./domain/repository";
import type { World } from "./test/fakeBridge";

installHarness();

const OLDER = 2_339;
const TOTAL = OLDER + 6;
const older = (index: number) =>
  oidSchema.parse(`f${index.toString(16).padStart(39, "0")}`);

/** PIN with 2,345 commits: its six fixture commits, then a long line below First. */
function longHistory(world: World) {
  const pin = world.snapshots.get(PIN)!;
  const first = pin.commits.find((commit) => commit.oid === C1)!;
  world.snapshots.set(
    PIN,
    snapshotSchema.parse({
      ...pin,
      commits: [
        ...pin.commits.map((commit) =>
          commit.oid === C1 ? { ...commit, parents: [older(0)] } : commit,
        ),
        ...Array.from({ length: OLDER }, (_, index) => ({
          ...first,
          oid: older(index),
          parents: index + 1 < OLDER ? [older(index + 1)] : [],
          subject: `Older ${index}`,
          timestamp: first.timestamp - index - 1,
        })),
      ],
    }),
  );
}

const scroller = () => document.querySelector<HTMLElement>(".history-scroll")!;
/** Both PIN worktrees have uncommitted changes, which take a row each. */
const rowCount = () =>
  Number(get("grid", "Commits").getAttribute("aria-rowcount")) - 3;
const partial = () => query("status", /^Showing the newest/);

async function scrollToRow(app: Harness, row: number) {
  await app.act(() => {
    scroller().scrollTop = row * 38;
    scroller().dispatchEvent(new Event("scroll"));
  });
}

it("loads older commits a page at a time as History scrolls to the end", async () => {
  const app = await mountApp({ world: longHistory });
  expect(rowCount()).toBe(1_000);
  expect(partial()?.textContent).toBe(
    "Showing the newest 1,000 commits · older history not loaded yet",
  );
  expect(get("button", "Load older commits")).toBeTruthy();
  app.bridge.reset();

  const page = app.bridge.hold("snapshot", PIN);
  await scrollToRow(app, 990);
  await page.arrived;
  expect(
    get("status", "Loading older commits…").getAttribute("aria-busy"),
  ).toBe("true");
  expect(query("button", "Load older commits")).toBeNull();
  page.release();
  await app.settle();
  expect(rowCount()).toBe(2_000);
  expect(partial()?.textContent).toMatch(/^Showing the newest 2,000 commits/);

  await scrollToRow(app, 1_990);
  expect(rowCount()).toBe(TOTAL);
  expect(partial()).toBeNull();
  expect(query("button", "Load older commits")).toBeNull();
  expect(get("status", "Beginning of history · 2,345 commits")).toBeTruthy();
  expect(
    app.bridge.log
      .filter((request) => request.op === "snapshot")
      .map((request) => request.history),
  ).toEqual([2_000, 3_000]);
});

it("keeps the selection and scroll position when a page loads", async () => {
  const app = await mountApp({ world: longHistory });
  await app.click(historyRow("Second,"));
  await app.act(() => {
    scroller().scrollTop = 72;
    scroller().dispatchEvent(new Event("scroll"));
  });
  await app.click(get("button", "Load older commits"));
  expect(rowCount()).toBe(2_000);
  expect(selectedRow()).toBe("Second, Pin Author, 2222222");
  expect(scroller().scrollTop).toBe(72);
});

it("a failed page offers Retry and does not retry by itself", async () => {
  const app = await mountApp({ world: longHistory });
  const restore = app.bridge.fail(
    "snapshot",
    { kind: "timedOut", message: "Reading pin took too long." },
    PIN,
  );
  const reads = app.bridge.count("snapshot", PIN);
  await scrollToRow(app, 990);
  expect(get("alert").textContent).toBe("Could not load older commits.Retry");
  await scrollToRow(app, 995);
  await scrollToRow(app, 999);
  expect(app.bridge.count("snapshot", PIN)).toBe(reads + 1);
  expect(rowCount()).toBe(1_000);
  expect(query("alert", /The last successful view is retained/)).toBeNull();

  restore();
  await app.click(get("button", "Retry"));
  expect(rowCount()).toBe(2_000);
  expect(query("alert")).toBeNull();
});

it("a refresh during a page load wins, and the page load does not stay pending", async () => {
  const app = await mountApp({ world: longHistory });
  const page = app.bridge.hold("snapshot", PIN);
  await app.click(get("button", "Load older commits"));
  await page.arrived;
  expect(get("status", "Loading older commits…")).toBeTruthy();
  app.dom.clock.offset += 5_000;
  await app.refocusWindow();
  page.release();
  await app.settle();
  expect(rowCount()).toBe(1_000);
  expect(query("status", "Loading older commits…")).toBeNull();
  await app.click(get("button", "Load older commits"));
  expect(rowCount()).toBe(2_000);
});

const searchCount = () =>
  document.querySelector(".history-search-count")?.textContent;

it("search counts matches in the whole history, not only the loaded commits", async () => {
  const app = await mountApp({ world: longHistory });
  const search = app.bridge.hold("searchHistory", PIN);
  await app.type(get("textbox", "Search history"), "Older 1");
  await search.arrived;
  expect(searchCount()).toBe("Searching…");
  search.release();
  await app.settle();
  expect(searchCount()).toBe(`${(1_111).toLocaleString()} matches`);
  expect(rowCount()).toBe(1_000);
});

it("Enter loads history through a match past the loaded commits and selects it", async () => {
  const app = await mountApp({ world: longHistory });
  const input = get("textbox", "Search history");
  await app.type(input, "Older 150");
  expect(searchCount()).toBe("11 matches");
  await app.press("Enter", { target: input });
  expect(selectedRow()).toMatch(/^Older 150,/);
  expect(searchCount()).toBe("1 of 11");
  app.bridge.reset();
  await app.press("Enter", { target: input });
  expect(
    app.bridge.log
      .filter((request) => request.op === "snapshot")
      .map((request) => request.history),
  ).toEqual([2_000]);
  expect(rowCount()).toBe(2_000);
  expect(selectedRow()).toMatch(/^Older 1500,/);
  expect(inspectorTitle()).toBe("Older 1500");
  expect(searchCount()).toBe("2 of 11");
  await app.press("Enter", { target: input, shiftKey: true });
  expect(selectedRow()).toMatch(/^Older 150,/);
});

it("Enter after a failed load through a match tries the load again", async () => {
  const app = await mountApp({ world: longHistory });
  const input = get("textbox", "Search history");
  await app.type(input, "Older 1500");
  expect(searchCount()).toBe("1 match");
  const restore = app.bridge.fail(
    "snapshot",
    { kind: "timedOut", message: "Reading pin took too long." },
    PIN,
  );
  await app.press("Enter", { target: input });
  expect(get("alert").textContent).toBe("Could not load older commits.Retry");
  expect(rowCount()).toBe(1_000);

  restore();
  await app.press("Enter", { target: input });
  expect(rowCount()).toBe(2_000);
  expect(selectedRow()).toMatch(/^Older 1500,/);
  expect(searchCount()).toBe("1 of 1");
});

it("a reread after the whole history loaded still reaches its first commit", async () => {
  const app = await mountApp({ world: longHistory });
  await app.click(get("button", "Load older commits"));
  await app.click(get("button", "Load older commits"));
  expect(get("status", "Beginning of history · 2,345 commits")).toBeTruthy();
  const pin = app.bridge.world.snapshots.get(PIN)!;
  const tip = pin.commits[0]!;
  app.bridge.world.snapshots.set(PIN, {
    ...pin,
    commits: [
      { ...tip, oid: oidSchema.parse("d".repeat(40)), parents: [tip.oid] },
      ...pin.commits,
    ],
  });
  app.dom.clock.offset += 5_000;
  await app.refocusWindow();
  expect(get("status", "Beginning of history · 2,346 commits")).toBeTruthy();
  expect(partial()).toBeNull();
});

it("a refresh with new commits keeps every loaded commit and the selection", async () => {
  const app = await mountApp({ world: longHistory });
  await app.click(get("button", "Load older commits"));
  await scrollToRow(app, 1_750);
  await app.click(historyRow("Older 1744,"));
  expect(inspectorTitle()).toBe("Older 1744");
  const pin = app.bridge.world.snapshots.get(PIN)!;
  const tip = pin.commits[0]!;
  const newer = Array.from({ length: 300 }, (_, index) => ({
    ...tip,
    oid: oidSchema.parse(`e${index.toString(16).padStart(39, "0")}`),
    parents: [
      index + 1 < 300
        ? oidSchema.parse(`e${(index + 1).toString(16).padStart(39, "0")}`)
        : tip.oid,
    ],
    subject: `Newer ${index}`,
  }));
  app.bridge.world.snapshots.set(PIN, {
    ...pin,
    commits: [...newer, ...pin.commits],
  });
  app.bridge.reset();
  app.dom.clock.offset += 5_000;
  await app.refocusWindow();
  const rereads = app.bridge.log
    .filter((request) => request.op === "snapshot")
    .map((request) => request.history);
  expect(rereads.length).toBeGreaterThan(0);
  expect(rereads.every((history) => history === 3_000)).toBe(true);
  expect(rowCount()).toBe(2_300);
  expect(partial()?.textContent).toMatch(/^Showing the newest 2,300 commits/);
  expect(inspectorTitle()).toBe("Older 1744");
  await scrollToRow(app, 2_050);
  expect(selectedRow()).toMatch(/^Older 1744,/);
});
