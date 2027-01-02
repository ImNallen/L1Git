// @vitest-environment happy-dom
import { expect, it, vi } from "vitest";
import {
  get,
  historyRow,
  inspectorTitle,
  installHarness,
  mountApp,
  openFirstFile,
  query,
  repositoryRow,
  selectedRow,
} from "./test/appHarness";
import type { Harness } from "./test/appHarness";
import { OTHER, PIN } from "./test/fixtures";
import type { Bridge } from "./test/fakeBridge";
import { SLOW_MS } from "./slow";

installHarness();

async function withFakeTimers(run: () => Promise<void>) {
  vi.useFakeTimers({
    toFake: ["setTimeout", "clearTimeout"],
    shouldAdvanceTime: true,
    advanceTimeDelta: 1,
  });
  try {
    await run();
  } finally {
    vi.useRealTimers();
  }
}

const wait = (app: Harness, ms: number) =>
  app.act(() => {
    vi.advanceTimersByTime(ms);
  });
const SOON = SLOW_MS - 100;

function indicators() {
  const seen: string[] = [];
  const note = (records: MutationRecord[]) => {
    for (const { addedNodes } of records)
      for (const node of addedNodes)
        seen.push(
          ...(node.textContent?.match(
            /(?:Reading|Loading) [^…]*…|Optimizing for faster opens/g,
          ) ?? []),
        );
  };
  const observer = new MutationObserver(note);
  observer.observe(document.body, { childList: true, subtree: true });
  return () => {
    note(observer.takeRecords());
    return seen;
  };
}

/** Strict Mode starts a mounting view's read twice, so this holds both. */
function holdTwice(bridge: Bridge, op: string, path: string) {
  const holds = [bridge.hold(op, path), bridge.hold(op, path)];
  return () => {
    for (const hold of holds) hold.release();
  };
}

async function startOpening(app: Harness) {
  const snapshot = app.bridge.hold("snapshot", OTHER);
  const refs = app.bridge.hold("refs", OTHER);
  await app.click(repositoryRow(OTHER));
  await Promise.all([snapshot.arrived, refs.arrived]);
  return async () => {
    snapshot.release();
    refs.release();
    await app.settle();
  };
}

const withFileHistory = (bridge: Bridge) =>
  bridge.respond("fileHistory", (_request, world) =>
    world.snapshots
      .get(PIN)!
      .commits.filter(({ subject }) => subject === "Main tip")
      .map((commit) => ({ commit, path: "notes.txt" })),
  );

async function startFileHistory(app: Harness) {
  await openFirstFile(app);
  const release = holdTwice(app.bridge, "fileHistory", PIN);
  await app.click(get("button", "History", get("group", "File view")));
  return async () => {
    release();
    await app.settle();
  };
}

const placeholder = () => get("region", "Commit history");
const inspector = () => get("complementary", "Commit inspector");
const revisions = () => query("listbox", "Commits that changed this file");
const cancelled = (app: Harness) =>
  app.bridge.log
    .filter(({ op }) => op === "cancelFileHistory")
    .map(({ read }) => read);

it("a fast open shows no indicator, not even for a moment", () =>
  withFakeTimers(async () => {
    const seen = indicators();
    const app = await mountApp();
    const answer = await startOpening(app);
    await wait(app, SOON);
    expect(placeholder().textContent).toBe("");
    await answer();
    expect(get("grid", "Commits")).toBeTruthy();
    await wait(app, SLOW_MS * 2);
    expect(get("grid", "Commits")).toBeTruthy();
    expect(seen()).toEqual([]);
  }));

it("a slow open says so only after the delay, until the history arrives", () =>
  withFakeTimers(async () => {
    const seen = indicators();
    const app = await mountApp();
    const answer = await startOpening(app);
    await wait(app, SOON);
    expect(placeholder().getAttribute("aria-busy")).toBe("true");
    expect(placeholder().textContent).toBe("");
    expect(seen()).toEqual([]);

    await wait(app, 100);
    expect(get("status", undefined, placeholder()).textContent).toBe(
      "Reading history…",
    );
    expect(placeholder().querySelector("h2")?.textContent).toBe(
      "other commits",
    );
    expect(placeholder().querySelectorAll("tbody tr").length).toBeGreaterThan(
      3,
    );
    expect(get("status", undefined, inspector()).textContent).toBe(
      "Reading commit…",
    );
    expect(get("status", "Loading branches…")).toBeTruthy();

    await answer();
    expect(get("grid", "Commits")).toBeTruthy();
    expect(query("status", /^(Reading|Loading)/)).toBeNull();
    expect(seen().toSorted()).toEqual([
      "Loading branches…",
      "Reading commit…",
      "Reading history…",
    ]);
  }));

it("reading a repository again while it opens is the same wait", () =>
  withFakeTimers(async () => {
    const app = await mountApp();
    await startOpening(app);
    for (let read = 0; read < 9; read += 1) app.bridge.hold("snapshot", OTHER);
    const refocus = async () => {
      const reads = app.bridge.count("snapshot", OTHER);
      app.dom.clock.offset += 5_000;
      await app.refocusWindow();
      expect(app.bridge.count("snapshot", OTHER)).toBeGreaterThan(reads);
    };
    await wait(app, SOON);
    await refocus();
    await wait(app, 100);
    const shown = get("status", "Reading history…");
    await refocus();
    expect(get("status", "Reading history…")).toBe(shown);
  }));

it("a failed open replaces the indicator, and trying again waits afresh", () =>
  withFakeTimers(async () => {
    const app = await mountApp();
    const restore = app.bridge.fail(
      "snapshot",
      { kind: "timedOut", message: "Reading other took too long." },
      OTHER,
    );
    const answer = await startOpening(app);
    await wait(app, SLOW_MS);
    expect(get("status", "Reading history…")).toBeTruthy();
    await answer();
    expect(get("alert").textContent).toBe("Reading other took too long.");
    expect(query("status", "Reading history…")).toBeNull();

    restore();
    const retry = app.bridge.hold("snapshot", OTHER);
    await app.click(get("button", "Try again"));
    await retry.arrived;
    expect(query("alert")).toBeNull();
    expect(placeholder().textContent).toBe("");
    retry.release();
    await app.settle();
    expect(get("grid", "Commits")).toBeTruthy();
  }));

const HINT = "Optimizing for faster opens";

it("history says a commit-graph is being written, and works meanwhile", () =>
  withFakeTimers(async () => {
    let release = () => {};
    const app = await mountApp({
      bridge: (bridge) => {
        release = holdTwice(bridge, "waitForCommitGraph", PIN);
      },
    });
    expect(query("status", HINT)).toBeNull();
    await wait(app, SLOW_MS);
    expect(get("status", HINT)).toBeTruthy();
    await app.click(historyRow("Second,"));
    expect(selectedRow()).toMatch(/^Second,/);
    expect(get("status", HINT)).toBeTruthy();
    release();
    await app.settle();
    expect(query("status", HINT)).toBeNull();
    expect(selectedRow()).toMatch(/^Second,/);
  }));

it("a fast file history shows no indicator, not even for a moment", () =>
  withFakeTimers(async () => {
    const seen = indicators();
    const app = await mountApp({ bridge: withFileHistory });
    const answer = await startFileHistory(app);
    await wait(app, SOON);
    expect(revisions()).toBeNull();
    await answer();
    expect(revisions()).toBeTruthy();
    await wait(app, SLOW_MS * 2);
    expect(revisions()).toBeTruthy();
    expect(seen()).toEqual([]);
  }));

it("a slow file history says so after the delay, until the list arrives", () =>
  withFakeTimers(async () => {
    const app = await mountApp({ bridge: withFileHistory });
    const answer = await startFileHistory(app);
    await wait(app, SOON);
    expect(query("status", /^Reading/)).toBeNull();
    await wait(app, 100);
    expect(get("status", "Reading this file's history…")).toBeTruthy();
    await answer();
    expect(query("status", /^Reading/)).toBeNull();
    expect(revisions()).toBeTruthy();
  }));

it("a failed file history replaces the indicator, and Retry waits afresh", () =>
  withFakeTimers(async () => {
    const app = await mountApp({ bridge: withFileHistory });
    const restore = app.bridge.fail("fileHistory", {
      kind: "timedOut",
      message: "Reading this file's history took too long.",
    });
    const answer = await startFileHistory(app);
    await wait(app, SLOW_MS);
    expect(get("status", "Reading this file's history…")).toBeTruthy();
    await answer();
    expect(get("alert").textContent).toBe(
      "Reading this file's history took too long.",
    );
    expect(query("status", /^Reading/)).toBeNull();

    restore();
    const retry = app.bridge.hold("fileHistory", PIN);
    await app.click(get("button", "Retry"));
    await retry.arrived;
    expect(query("alert")).toBeNull();
    expect(query("status", /^Reading/)).toBeNull();
    retry.release();
    await app.settle();
    expect(revisions()).toBeTruthy();
  }));

it("a slow diff says so after the delay", () =>
  withFakeTimers(async () => {
    const app = await mountApp();
    const patch = app.bridge.hold("filePatch", PIN);
    await openFirstFile(app);
    await patch.arrived;
    await wait(app, SOON);
    const pane = get("region", "Changes to notes.txt");
    expect(query("status", undefined, pane)).toBeNull();
    await wait(app, 100);
    expect(get("status", undefined, pane).textContent).toBe("Reading changes…");
    patch.release();
    await app.settle();
    expect(query("status", undefined, pane)).toBeNull();
  }));

it("leaving a slow file history cancels the read it was waiting for", () =>
  withFakeTimers(async () => {
    const app = await mountApp({ bridge: withFileHistory });
    await startFileHistory(app);
    await wait(app, SLOW_MS);
    const running = app.bridge.log
      .filter(({ op }) => op === "fileHistory")
      .at(-1)?.read;
    expect(running).toBeTruthy();
    expect(cancelled(app)).not.toContain(running);
    await app.press("Escape");
    expect(revisions()).toBeNull();
    expect(cancelled(app).filter((read) => read === running)).toHaveLength(1);
  }));

it("leaving a file history that answered cancels nothing", async () => {
  const app = await mountApp({ bridge: withFileHistory });
  const answer = await startFileHistory(app);
  await answer();
  expect(revisions()).toBeTruthy();
  app.bridge.reset();
  await app.press("Escape");
  expect(query("region", "Changes to notes.txt")).toBeNull();
  expect(cancelled(app)).toEqual([]);
});

it("the toolbar stays in place while a repository opens", async () => {
  const app = await mountApp();
  const answer = await startOpening(app);
  const fetch = () => get("button", "Fetch") as HTMLButtonElement;
  const search = () =>
    document.querySelector<HTMLInputElement>(".history-search input");
  expect(fetch().disabled).toBe(true);
  expect(search()?.disabled).toBe(true);
  await answer();
  expect(fetch().disabled).toBe(false);
  expect(search()?.disabled).toBe(false);
});

it("a fast commit shows no indicator, not even for a moment", () =>
  withFakeTimers(async () => {
    const app = await mountApp();
    const seen = indicators();
    const detail = app.bridge.hold("commitDetail", PIN);
    await app.click(historyRow("Second,"));
    await detail.arrived;
    await wait(app, SOON);
    expect(inspectorTitle()).toBeNull();
    detail.release();
    await app.settle();
    expect(inspectorTitle()).toBe("Second");
    await wait(app, SLOW_MS * 2);
    expect(seen()).toEqual([]);
  }));

it("a slow commit shows what the history knows, then the rest", () =>
  withFakeTimers(async () => {
    const app = await mountApp();
    const detail = app.bridge.hold("commitDetail", PIN);
    await app.click(historyRow("Second,"));
    await detail.arrived;
    await wait(app, SLOW_MS);
    expect(get("status", "Reading commit…")).toBeTruthy();
    const title = inspector().querySelector("h2");
    expect(title?.textContent).toBe("Second");
    expect(get("button", /^Copy commit SHA 2222222/)).toBeTruthy();
    expect(inspector().textContent).toContain("Pin Author");
    expect(get("button", /^Changed files/).textContent).toBe("Changed files");
    expect(query("textbox", "Filter changed files")).toBeNull();

    detail.release();
    await app.settle();
    expect(query("status", "Reading commit…")).toBeNull();
    expect(inspector().querySelector("h2")).toBe(title);
    expect(get("textbox", "Filter changed files")).toBeTruthy();
  }));

it("a slow comparison shows both ends, then the files", () =>
  withFakeTimers(async () => {
    const app = await mountApp();
    await app.click(historyRow("Main tip,"));
    const detail = app.bridge.hold("commitDetail", PIN);
    await app.act(() => {
      historyRow("Second,").dispatchEvent(
        new MouseEvent("click", { bubbles: true, ctrlKey: true }),
      );
    });
    await detail.arrived;
    await wait(app, SLOW_MS);
    expect(get("status", "Reading comparison…")).toBeTruthy();
    expect(inspectorTitle()).toBe("Compared commits");
    expect(inspector().textContent).toContain("Main tip");
    expect(inspector().textContent).toContain("Second");
    detail.release();
    await app.settle();
    expect(query("status", "Reading comparison…")).toBeNull();
    expect(inspectorTitle()).toBe("Compared commits");
  }));
