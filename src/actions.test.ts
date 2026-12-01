import { describe, expect, it, vi } from "vitest";
import {
  claimedWhilePaletteOpen,
  matchesShortcut,
  PALETTE_SHORTCUT,
  shortcutAction,
  typingIn,
} from "./actions";
import type { ActionContext, Commands } from "./actions";
import { filterPalette, paletteItems } from "./palette";
import type { BranchRef } from "./domain/overview";
import type { FullRef, Oid, RepositoryRoot } from "./domain/repository";

const repositoryScreen: ActionContext = {
  screen: "repository",
  place: "repository",
  section: "appearance",
  dialogOpen: false,
  adding: false,
  searchable: true,
  inspectable: true,
  pullRequestOpen: false,
  openPullRequest: null,
  filesChanged: null,
  repository: {
    fetching: false,
    idle: true,
    ready: 0,
    fetch: {
      kind: "ready",
      branch: "refs/heads/main" as FullRef,
      detail: "Fetch origin/main, the upstream of main.",
    },
  },
  push: null,
  file: null,
  selection: null,
  picked: null,
  compare: null,
  sidebarBranch: null,
  sidebarTag: null,
  rule: "none",
  worktree: null,
  history: { undo: null, redo: null },
  writing: false,
  merging: false,
  mergeAvailable: false,
  selectedMergeAvailable: false,
  replay: null,
  pull: { kind: "unavailable", reason: "Check out a branch to pull into it." },
  typing: false,
  menuOpen: false,
};

function commands(): Commands {
  return {
    addRepository: vi.fn(),
    openSettings: vi.fn(),
    leaveSettings: vi.fn(),
    showPullRequests: vi.fn(),
    showHistory: vi.fn(),
    searchPullRequests: vi.fn(),
    closePullRequest: vi.fn(),
    openPullRequest: vi.fn(),
    nextFile: vi.fn(),
    previousFile: vi.fn(),
    nextChange: vi.fn(),
    previousChange: vi.fn(),
    toggleViewed: vi.fn(),
    commentOnChange: vi.fn(),
    toggleSidebar: vi.fn(),
    toggleInspector: vi.fn(),
    fetch: vi.fn(),
    fetchAll: vi.fn(),
    fastForward: vi.fn(),
    pullFastForwardIfPossible: vi.fn(),
    pullFastForwardOnly: vi.fn(),
    pullRebase: vi.fn(),
    mergeUpstream: vi.fn(),
    mergeBranch: vi.fn(),
    rebaseBranch: vi.fn(),
    replay: vi.fn(),
    push: vi.fn(),
    search: vi.fn(),
    closeFile: vi.fn(),
    showFile: vi.fn(),
    compareWithWorkingCopy: vi.fn(),
    compareWithPick: vi.fn(),
    pick: vi.fn(),
    clearPick: vi.fn(),
    swapCompare: vi.fn(),
    endCompare: vi.fn(),
    toggleHide: vi.fn(),
    toggleSolo: vi.fn(),
    showAllBranches: vi.fn(),
    checkout: vi.fn(),
    newBranch: vi.fn(),
    renameBranch: vi.fn(),
    deleteBranch: vi.fn(),
    tryLocally: vi.fn(),
    removeWorktree: vi.fn(),
    createTag: vi.fn(),
    deleteTag: vi.fn(),
    openRepository: vi.fn(),
    jumpToRef: vi.fn(),
    showStash: vi.fn(),
    stageAll: vi.fn(),
    unstageAll: vi.fn(),
    discardAll: vi.fn(),
    stashChanges: vi.fn(),
    focusCommit: vi.fn(),
    undo: vi.fn(),
    redo: vi.fn(),
    writeLines: vi.fn(),
  };
}

const repositories = [
  { root: "/work/l1-demo" as RepositoryRoot, name: "l1-demo" },
  { root: "/work/sync" as RepositoryRoot, name: "sync" },
];
const stash = {
  name: "stash@{0}",
  oid: "c".repeat(40) as Oid,
  message: "On main: try a retry",
  timestamp: 0,
};
const branches = [
  { reference: "refs/heads/main" as FullRef, name: "main" },
  {
    reference: "refs/heads/feature/fetch-retry" as FullRef,
    name: "feature/fetch-retry",
  },
  {
    reference: "refs/remotes/origin/main" as FullRef,
    name: "origin/main",
  },
];

const refs = {
  branches,
  tags: [{ reference: "refs/tags/v1.0.0" as FullRef, name: "v1.0.0" }],
  stashes: [stash],
};

function titles(context: ActionContext, query: string, mac = true) {
  return filterPalette(
    paletteItems(context, commands(), mac, repositories, {
      branches,
      tags: [],
      stashes: [],
    }),
    query,
  ).map((item) => item.title);
}

const key = (
  key: string,
  modifiers: Partial<
    Pick<KeyboardEvent, "metaKey" | "ctrlKey" | "shiftKey" | "altKey">
  > = {},
) => ({
  key,
  metaKey: false,
  ctrlKey: false,
  shiftKey: false,
  altKey: false,
  ...modifiers,
});

describe("command palette", () => {
  it("routes Open General settings to the General section", () => {
    const handlers = commands();
    const item = paletteItems(repositoryScreen, handlers, false, [], null).find(
      (item) => item.id === "action:generalSettings",
    );
    if (!item) throw new Error("General command is missing");
    item.run();
    expect(handlers.openSettings).toHaveBeenCalledExactlyOnceWith("general");
  });
  it("ranks a prefix, then word starts, then letters in order", () => {
    expect(titles(repositoryScreen, "fetch")).toEqual([
      "Fetch",
      "Fetch all",
      "feature/fetch-retry",
    ]);
    expect(titles(repositoryScreen, "main")).toEqual(["main", "origin/main"]);
    expect(titles(repositoryScreen, "sync")).toEqual(["sync"]);
    expect(titles(repositoryScreen, "tgsb")).toEqual(["Toggle sidebar"]);
  });

  it("offers Fetch only with a branch to fetch, and Fetch all regardless", () => {
    const handlers = commands();
    const items = paletteItems(repositoryScreen, handlers, false, [], null);
    expect(items.find((item) => item.id === "action:fetch")?.detail).toBe(
      "Fetch origin/main, the upstream of main.",
    );
    items.find((item) => item.id === "action:fetchAll")?.run();
    expect(handlers.fetchAll).toHaveBeenCalledOnce();
    expect(handlers.fetch).not.toHaveBeenCalled();
    const solo: ActionContext = {
      ...repositoryScreen,
      repository: {
        ...repositoryScreen.repository!,
        fetch: { kind: "unavailable", reason: "solo has no upstream." },
      },
    };
    expect(titles(solo, "fetch")).toEqual(["Fetch all", "feature/fetch-retry"]);
  });

  it("offers both Pull modes for a branch with an upstream", () => {
    const handlers = commands();
    const pulling: ActionContext = {
      ...repositoryScreen,
      pull: {
        kind: "ready",
        branch: "refs/heads/main" as BranchRef,
        name: "main",
        upstream: "origin/main",
      },
    };
    const items = paletteItems(pulling, handlers, false, [], null);
    const only = items.find((item) => item.id === "action:pullFastForwardOnly");
    expect(only?.detail).toBe(
      "Fetch origin/main, then fast-forward main. Nothing changes if it has diverged.",
    );
    only?.run();
    expect(handlers.pullFastForwardOnly).toHaveBeenCalledOnce();
    expect(titles(pulling, "pull (")).toEqual([
      "Pull (Fast-forward if possible)",
      "Pull (Fast-forward only)",
      "Pull (Rebase)",
    ]);
    expect(titles(repositoryScreen, "pull (")).toEqual([]);
  });

  it("folds case and accents and says nothing for no match", () => {
    expect(titles(repositoryScreen, "  FETCH ")[0]).toBe("Fetch");
    expect(titles(repositoryScreen, "zzzz")).toEqual([]);
  });

  it("lists actions, then repositories, then branches when empty", () => {
    expect(titles(repositoryScreen, "")).toEqual([
      "Fetch",
      "Fetch all",
      "Search history",
      "Add repository",
      "Show pull requests",
      "Toggle sidebar",
      "Toggle commit inspector",
      "Open Settings",
      "Open General settings",
      "Open Appearance settings",
      "Open Hosts settings",
      "l1-demo",
      "sync",
      "main",
      "feature/fetch-retry",
      "origin/main",
    ]);
  });

  it("names the parent folder of repositories that share a name", () => {
    const items = paletteItems(
      repositoryScreen,
      commands(),
      true,
      [
        ...repositories,
        { root: "/old/l1-demo" as RepositoryRoot, name: "l1-demo" },
      ],
      null,
    );
    expect(
      filterPalette(items, "l1-demo").map(({ title, detail }) => ({
        title,
        detail,
      })),
    ).toEqual([
      { title: "l1-demo (work)", detail: "/work/l1-demo" },
      { title: "l1-demo (old)", detail: "/old/l1-demo" },
    ]);
  });

  it("leaves repository actions, repositories, and branches off Settings", () => {
    const settings: ActionContext = { ...repositoryScreen, screen: "settings" };
    expect(titles(settings, "")).toEqual([
      "Toggle sidebar",
      "Open General settings",
      "Open Hosts settings",
      "Back to repository",
    ]);
    expect(titles(settings, "general")).toEqual(["Open General settings"]);
    expect(titles({ ...settings, section: "general" }, "settings")).toEqual([
      "Open Appearance settings",
      "Open Hosts settings",
    ]);
  });

  it("leaves only its own actions on the pull requests", () => {
    const pulls: ActionContext = {
      ...repositoryScreen,
      screen: "pullRequests",
      place: "pullRequests",
    };
    expect(titles(pulls, "")).toEqual([
      "Back to history",
      "Search pull requests",
      "Toggle sidebar",
      "Open Settings",
      "Open General settings",
      "Open Appearance settings",
      "Open Hosts settings",
    ]);
    expect(titles(repositoryScreen, "pull requests")).toEqual([
      "Show pull requests",
    ]);
    expect(titles({ ...pulls, screen: "settings" }, "back to")).toEqual([
      "Back to pull requests",
    ]);
  });

  it("offers selection and comparison actions only when they apply", () => {
    const comparing: ActionContext = {
      ...repositoryScreen,
      repository: {
        ...repositoryScreen.repository!,
        fetching: true,
        idle: false,
        ready: 2,
      },
      selection: { kind: "commit", oid: "a".repeat(40) as Oid },
      compare: { swappable: true },
      file: { hasCommit: false, lineActions: [] },
      sidebarBranch: {
        name: "feature/fetch-retry",
        visibility: "hidden",
        outOfView: false,
        local: true,
        checkedOut: false,
        removableWorktree: null,
      },
      rule: "hide",
    };
    expect(titles(comparing, "")).toEqual([
      "Back to history",
      "Show unified diff",
      "Show split diff",
      "Compare with working copy",
      "Pick for comparison",
      "Swap compared commits",
      "Stop comparing",
      "Show feature/fetch-retry",
      "Solo feature/fetch-retry",
      "Show all branches",
      "Check out feature/fetch-retry",
      "New branch from feature/fetch-retry…",
      "Rename feature/fetch-retry…",
      "Delete feature/fetch-retry…",
      "Try feature/fetch-retry locally…",
      "Create tag…",
      "Add repository",
      "Show pull requests",
      "Toggle sidebar",
      "Toggle commit inspector",
      "Open Settings",
      "Open General settings",
      "Open Appearance settings",
      "Open Hosts settings",
      "l1-demo",
      "sync",
      "main",
      "feature/fetch-retry",
      "origin/main",
    ]);
    const ready: ActionContext = {
      ...repositoryScreen,
      repository: { ...repositoryScreen.repository!, ready: 1 },
      file: { hasCommit: true, lineActions: [] },
      sidebarBranch: {
        name: "main",
        visibility: "soloed",
        outOfView: false,
        local: true,
        checkedOut: true,
        removableWorktree: null,
      },
      rule: "solo",
    };
    expect(titles(ready, "o")).toContain("Fast-forward all branches (1)");
    expect(titles(ready, "show")).toEqual([
      "Show unified diff",
      "Show split diff",
      "Show file history",
      "Show blame",
      "Show all branches",
      "Show pull requests",
    ]);
    expect(titles(ready, "solo")).toEqual([
      "Stop soloing main",
      "Show file history",
    ]);
  });

  it("only shows a branch whose hidden notice is up", () => {
    const notice = (rule: ActionContext["rule"]): ActionContext => ({
      ...repositoryScreen,
      sidebarBranch: {
        name: "feature/fetch-retry",
        visibility: rule === "hide" ? "hidden" : "shown",
        outOfView: true,
        local: false,
        checkedOut: false,
        removableWorktree: null,
      },
      rule,
    });
    expect(titles(notice("hide"), "feature/fetch-retry")).toEqual([
      "feature/fetch-retry",
      "Show feature/fetch-retry",
      "Solo feature/fetch-retry",
      "Check out feature/fetch-retry",
      "New branch from feature/fetch-retry…",
      "Try feature/fetch-retry locally…",
    ]);
    expect(titles(notice("solo"), "feature/fetch-retry")).toEqual([
      "feature/fetch-retry",
      "Show feature/fetch-retry",
      "Check out feature/fetch-retry",
      "New branch from feature/fetch-retry…",
      "Try feature/fetch-retry locally…",
    ]);
  });

  it("offers branch and worktree writes for the sidebar branch as Git allows them", () => {
    const sidebar = (
      local: boolean,
      checkedOut: boolean,
      writing = false,
    ): ActionContext => ({
      ...repositoryScreen,
      writing,
      sidebarBranch: {
        name: "topic",
        visibility: "shown",
        outOfView: false,
        local,
        checkedOut,
        removableWorktree: null,
      },
    });
    const branchWrites = (context: ActionContext) =>
      titles(context, "").filter((title) => title.endsWith("…"));
    expect(branchWrites(sidebar(true, false))).toEqual([
      "New branch from topic…",
      "Rename topic…",
      "Delete topic…",
      "Try topic locally…",
    ]);
    expect(branchWrites(sidebar(true, true))).toEqual([
      "New branch from topic…",
      "Rename topic…",
    ]);
    expect(branchWrites(sidebar(false, false))).toEqual([
      "New branch from topic…",
      "Try topic locally…",
    ]);
    const held = sidebar(true, true);
    expect(
      branchWrites({
        ...held,
        sidebarBranch: held.sidebarBranch && {
          ...held.sidebarBranch,
          removableWorktree: "app-topic",
        },
      }),
    ).toEqual([
      "New branch from topic…",
      "Rename topic…",
      "Remove worktree app-topic…",
    ]);
    expect(branchWrites(sidebar(true, false, true))).toEqual([]);
    expect(branchWrites({ ...repositoryScreen })).toEqual([]);
  });

  it("offers Check out for the sidebar branch unless a worktree has it checked out", () => {
    const sidebar = (
      local: boolean,
      checkedOut: boolean,
      writing = false,
    ): ActionContext => ({
      ...repositoryScreen,
      writing,
      sidebarBranch: {
        name: "topic",
        visibility: "shown",
        outOfView: false,
        local,
        checkedOut,
        removableWorktree: null,
      },
    });
    const checkouts = (context: ActionContext) =>
      titles(context, "").filter((title) => title.startsWith("Check out"));
    expect(checkouts(sidebar(true, true))).toEqual([]);
    expect(checkouts(sidebar(true, false))).toEqual(["Check out topic"]);
    expect(checkouts(sidebar(false, false))).toEqual(["Check out topic"]);
    expect(checkouts(sidebar(false, false, true))).toEqual([]);
    expect(checkouts({ ...repositoryScreen })).toEqual([]);
  });

  it("offers Cherry-pick and Revert for a selected commit, naming the branch", () => {
    const commit = { kind: "commit" as const, oid: "a".repeat(40) as Oid };
    const replays = (context: Partial<ActionContext>) =>
      titles({ ...repositoryScreen, ...context }, "").filter((title) =>
        /Cherry-pick|Revert/.test(title),
      );
    expect(replays({ selection: commit, replay: { branch: "main" } })).toEqual([
      "Cherry-pick onto main…",
      "Revert on main…",
    ]);
    expect(replays({ selection: commit, replay: { branch: null } })).toEqual([
      "Cherry-pick onto current branch…",
      "Revert…",
    ]);
    expect(
      replays({ selection: commit, replay: null }),
      "the worktree is not idle",
    ).toEqual([]);
    expect(
      replays({ selection: null, replay: { branch: "main" } }),
      "no commit is selected",
    ).toEqual([]);
    expect(
      replays({
        selection: {
          kind: "worktree",
          root: "/work/l1-demo" as RepositoryRoot,
        },
        replay: { branch: "main" },
      }),
    ).toEqual([]);
    expect(
      replays({
        screen: "settings",
        selection: commit,
        replay: { branch: "main" },
      }),
    ).toEqual([]);
  });

  it("runs the matching replay command", () => {
    const run = commands();
    const context = {
      ...repositoryScreen,
      selection: { kind: "commit" as const, oid: "a".repeat(40) as Oid },
      replay: { branch: "main" },
    };
    paletteItems(context, run, false, [], null)
      .find((item) => item.title === "Revert on main…")
      ?.run();
    expect(run.replay).toHaveBeenCalledExactlyOnceWith("revert");
  });

  it("offers Create tag for a selected commit and Delete tag for the sidebar tag", () => {
    const commit = { kind: "commit" as const, oid: "a".repeat(40) as Oid };
    const tagWrites = (context: Partial<ActionContext>) =>
      titles({ ...repositoryScreen, ...context }, "").filter((title) =>
        title.includes(" tag"),
      );
    expect(tagWrites({ selection: commit })).toEqual(["Create tag…"]);
    expect(
      tagWrites({
        selection: {
          kind: "worktree",
          root: "/work/l1-demo" as RepositoryRoot,
        },
      }),
    ).toEqual([]);
    expect(tagWrites({})).toEqual([]);
    expect(tagWrites({ sidebarTag: { name: "v0.1.0" } })).toEqual([
      "Delete tag v0.1.0…",
    ]);
    expect(
      tagWrites({
        selection: commit,
        sidebarTag: { name: "v0.1.0" },
        writing: true,
      }),
    ).toEqual([]);
  });

  it("offers a pick only for another commit", () => {
    const picked = "b".repeat(40) as Oid;
    const other: ActionContext = {
      ...repositoryScreen,
      selection: { kind: "commit", oid: "a".repeat(40) as Oid },
      picked,
    };
    expect(titles(other, "pick")).toEqual([
      "Pick for comparison",
      "Clear pick",
    ]);
    expect(titles(other, "compare with")).toEqual([
      "Compare with working copy",
      "Compare with bbbbbbb",
    ]);
    const same: ActionContext = {
      ...other,
      selection: { kind: "commit", oid: picked },
    };
    expect(titles(same, "pick")).toEqual(["Clear pick"]);
    expect(titles(same, "compare with")).toEqual(["Compare with working copy"]);
    expect(titles({ ...repositoryScreen, picked }, "compare")).toEqual([]);
  });

  it("runs the command an item names", () => {
    const run = commands();
    const items = paletteItems(repositoryScreen, run, true, repositories, refs);
    filterPalette(items, "origin/main")[0]?.run();
    filterPalette(items, "v1.0")[0]?.run();
    filterPalette(items, "try a retry")[0]?.run();
    expect(filterPalette(items, "stash@{0}").map((item) => item.title)).toEqual(
      ["On main: try a retry"],
    );
    filterPalette(items, "sync")[0]?.run();
    filterPalette(items, "fetch")[0]?.run();
    expect(run.jumpToRef).toHaveBeenCalledWith("refs/remotes/origin/main");
    expect(run.jumpToRef).toHaveBeenCalledWith("refs/tags/v1.0.0");
    expect(run.showStash).toHaveBeenCalledWith(stash);
    expect(run.openRepository).toHaveBeenCalledWith("/work/sync");
    expect(run.fetch).toHaveBeenCalledOnce();
  });

  it("labels shortcuts for the platform", () => {
    const items = paletteItems(repositoryScreen, commands(), true, [], null);
    const other = paletteItems(repositoryScreen, commands(), false, [], null);
    const shortcut = (list: typeof items, title: string) =>
      list.find((item) => item.title === title)?.shortcut;
    expect(shortcut(items, "Add repository")).toBe("⌘O");
    expect(shortcut(other, "Search history")).toBe("Ctrl+F");
    expect(
      shortcut(
        paletteItems(
          { ...repositoryScreen, file: { hasCommit: true, lineActions: [] } },
          commands(),
          true,
          [],
          null,
        ),
        "Back to history",
      ),
    ).toBe("Esc");
  });
});

describe("shortcuts", () => {
  const id = (
    context: ActionContext,
    event: ReturnType<typeof key>,
    mac = true,
  ) => shortcutAction(context, event, mac)?.id ?? null;

  it("opens Add with Cmd or Ctrl and O, even while adding", () => {
    expect(id(repositoryScreen, key("o", { metaKey: true }))).toBe(
      "addRepository",
    );
    expect(
      id(repositoryScreen, key("O", { ctrlKey: true, shiftKey: true })),
    ).toBe("addRepository");
    expect(
      id({ ...repositoryScreen, adding: true }, key("o", { metaKey: true })),
    ).toBe("addRepository");
    expect(
      id(
        { ...repositoryScreen, screen: "settings" },
        key("o", { metaKey: true }),
      ),
    ).toBeNull();
  });

  it("searches with Cmd+F on macOS and Ctrl+F elsewhere", () => {
    expect(id(repositoryScreen, key("f", { metaKey: true }))).toBe("search");
    expect(id(repositoryScreen, key("f", { ctrlKey: true }))).toBeNull();
    expect(id(repositoryScreen, key("f", { ctrlKey: true }), false)).toBe(
      "search",
    );
    expect(id(repositoryScreen, key("f", { metaKey: true }), false)).toBeNull();
    expect(
      id(repositoryScreen, key("f", { metaKey: true, shiftKey: true })),
    ).toBeNull();
    expect(
      id(
        { ...repositoryScreen, file: { hasCommit: true, lineActions: [] } },
        key("f", { metaKey: true }),
      ),
    ).toBeNull();
    expect(
      id({ ...repositoryScreen, adding: true }, key("f", { metaKey: true })),
    ).toBeNull();
  });

  it("closes a file or leaves Settings with Escape unless a dialog owns it", () => {
    const file: ActionContext = {
      ...repositoryScreen,
      file: { hasCommit: true, lineActions: [] },
    };
    expect(id(file, key("Escape"))).toBe("closeFile");
    expect(id({ ...file, dialogOpen: true }, key("Escape"))).toBeNull();
    expect(id({ ...file, adding: true }, key("Escape"))).toBeNull();
    expect(id(repositoryScreen, key("Escape"))).toBeNull();
    const settings: ActionContext = { ...repositoryScreen, screen: "settings" };
    expect(id(settings, key("Escape"))).toBe("leaveSettings");
    expect(id({ ...settings, dialogOpen: true }, key("Escape"))).toBeNull();
  });

  it("leaves the pull requests with Escape and searches them with Cmd+F, unless a dialog or typing owns the key", () => {
    const pulls: ActionContext = {
      ...repositoryScreen,
      screen: "pullRequests",
      place: "pullRequests",
      file: { hasCommit: true, lineActions: [] },
    };
    const find = key("f", { metaKey: true });
    expect(id(pulls, key("Escape"))).toBe("showHistory");
    expect(id({ ...pulls, typing: true }, key("Escape"))).toBeNull();
    expect(id({ ...pulls, dialogOpen: true }, key("Escape"))).toBeNull();
    expect(id(pulls, find)).toBe("searchPullRequests");
    expect(id({ ...pulls, typing: true }, find)).toBe("searchPullRequests");
    expect(id({ ...pulls, dialogOpen: true }, find)).toBeNull();
    expect(id(pulls, key("z", { metaKey: true }))).toBeNull();
    expect(id(pulls, key("o", { metaKey: true }))).toBeNull();
  });

  it("leaves a pull request for the list with Escape, and has no list to search", () => {
    const pull: ActionContext = {
      ...repositoryScreen,
      screen: "pullRequests",
      place: "pullRequests",
      pullRequestOpen: true,
    };
    expect(id(pull, key("Escape"))).toBe("closePullRequest");
    expect(id({ ...pull, typing: true }, key("Escape"))).toBeNull();
    expect(id({ ...pull, dialogOpen: true }, key("Escape"))).toBeNull();
    expect(id(pull, key("f", { metaKey: true }))).toBeNull();
    const settings: ActionContext = { ...pull, screen: "settings" };
    expect(id(settings, key("Escape"))).toBe("leaveSettings");
  });
});

describe("staging and undo", () => {
  const id = (context: ActionContext, event: ReturnType<typeof key>) =>
    shortcutAction(context, event, true)?.id ?? null;
  const history: ActionContext = {
    ...repositoryScreen,
    history: { undo: "Stage README.md", redo: "Unstage 2 files" },
  };

  it("steps through the changes of a pull request with bare letters", () => {
    const files = {
      ...repositoryScreen,
      screen: "pullRequests" as const,
      place: "pullRequests" as const,
      pullRequestOpen: true,
      filesChanged: { at: 1, count: 3, isViewed: false },
    };
    const pressed = (context: ActionContext, letter: string, init = {}) =>
      shortcutAction(context, key(letter, init), true)?.id ?? null;
    expect(
      ["j", "k", "n", "p", "v", "c"].map((each) => pressed(files, each)),
    ).toEqual([
      "nextFile",
      "previousFile",
      "nextChange",
      "previousChange",
      "toggleViewed",
      "commentOnChange",
    ]);
    const at = (at: number) => ({
      ...files,
      filesChanged: { at, count: 3, isViewed: false },
    });
    expect(pressed(at(0), "k")).toBeNull();
    expect(pressed(at(2), "j")).toBeNull();
    expect(pressed(at(2), "n"), "a change may be left").toBe("nextChange");
    for (const held of ["metaKey", "ctrlKey", "altKey", "shiftKey"])
      expect(pressed(files, "j", { [held]: true })).toBeNull();
    for (const instead of [
      { typing: true },
      { dialogOpen: true },
      { menuOpen: true },
      { filesChanged: null },
      { pullRequestOpen: false },
      { screen: "settings" as const },
    ])
      expect(pressed({ ...files, ...instead }, "j")).toBeNull();
    expect(
      claimedWhilePaletteOpen(key("j"), true),
      "the palette's search has it",
    ).toBe(false);
    expect(
      paletteItems(files, commands(), true, [], null).find(
        ({ title }) => title === "Next file",
      )?.shortcut,
    ).toBe("J");
    const toggle = (isViewed: boolean) => {
      const context = { ...at(1), filesChanged: { at: 1, count: 3, isViewed } };
      return paletteItems(context, commands(), true, [], null).find(
        ({ shortcut }) => shortcut === "V",
      )?.title;
    };
    expect(toggle(false)).toBe("Mark file viewed");
    expect(toggle(true)).toBe("Mark file unviewed");
  });

  it("offers Undo and Redo only with an entry, titled with its label", () => {
    expect(titles(repositoryScreen, "undo")).toEqual([]);
    expect(titles(repositoryScreen, "redo")).toEqual([]);
    expect(titles(history, "undo")).toEqual(["Undo Stage README.md"]);
    expect(titles(history, "redo")).toEqual(["Redo Unstage 2 files"]);
    expect(titles({ ...history, writing: true }, "undo")).toEqual([]);
    expect(titles({ ...history, writing: true }, "redo")).toEqual([]);
  });

  it("offers Stage all and Unstage all only for a list with files", () => {
    const unstaged: ActionContext = {
      ...repositoryScreen,
      worktree: { unstaged: 2, staged: 0, discardable: 2 },
    };
    expect(titles(unstaged, "stage all")).toEqual(["Stage all"]);
    expect(
      titles(
        { ...unstaged, worktree: { unstaged: 0, staged: 1, discardable: 0 } },
        "unstage",
      ),
    ).toEqual(["Unstage all"]);
    expect(titles({ ...unstaged, writing: true }, "stage")).toEqual([]);
    expect(titles(repositoryScreen, "stage")).toEqual([]);
  });

  it("offers line writes only for a range of changed lines in a worktree diff", () => {
    const diff = (lines: ActionContext["file"]) => ({
      ...repositoryScreen,
      file: lines,
    });
    const unstaged = diff({
      hasCommit: false,
      lineActions: ["stage", "discard"],
    });
    expect(titles(unstaged, "chosen lines")).toEqual([
      "Stage chosen lines",
      "Discard chosen lines…",
    ]);
    expect(
      titles(
        diff({ hasCommit: false, lineActions: ["unstage"] }),
        "chosen lines",
      ),
    ).toEqual(["Unstage chosen lines"]);
    expect(
      titles(diff({ hasCommit: false, lineActions: [] }), "chosen lines"),
    ).toEqual([]);
    expect(titles(diff({ hasCommit: true, lineActions: [] }), "lines")).toEqual(
      [],
    );
    expect(titles(diff(null), "lines")).toEqual([]);
    expect(titles({ ...unstaged, writing: true }, "lines")).toEqual([]);
    const run = commands();
    paletteItems(unstaged, run, true, [], null)
      .find((item) => item.title === "Discard chosen lines…")
      ?.run();
    expect(run.writeLines).toHaveBeenCalledWith("discard");
  });

  it("offers Discard all changes only with unstaged files it can discard", () => {
    const unstaged: ActionContext = {
      ...repositoryScreen,
      worktree: { unstaged: 2, staged: 0, discardable: 1 },
    };
    expect(titles(unstaged, "discard")).toEqual(["Discard all changes…"]);
    expect(
      titles(
        { ...unstaged, worktree: { unstaged: 1, staged: 3, discardable: 0 } },
        "discard",
      ),
    ).toEqual([]);
    expect(titles({ ...unstaged, writing: true }, "discard")).toEqual([]);
    expect(titles(repositoryScreen, "discard")).toEqual([]);
  });

  it("offers Stash changes for any uncommitted change", () => {
    const dirty: ActionContext = {
      ...repositoryScreen,
      worktree: { unstaged: 1, staged: 0, discardable: 0 },
    };
    expect(titles(dirty, "stash")).toEqual(["Stash changes…"]);
    expect(
      titles(
        {
          ...repositoryScreen,
          worktree: { unstaged: 0, staged: 0, conflicts: 1, discardable: 0 },
        },
        "stash",
      ),
    ).toEqual(["Stash changes…"]);
    expect(titles(repositoryScreen, "stash")).toEqual([]);
    expect(titles({ ...dirty, writing: true }, "stash")).toEqual([]);
    const run = commands();
    paletteItems(dirty, run, true, [], null)
      .find((item) => item.title === "Stash changes…")
      ?.run();
    expect(run.stashChanges).toHaveBeenCalled();
  });

  it("offers Commit only with staged files", () => {
    const staged: ActionContext = {
      ...repositoryScreen,
      worktree: { unstaged: 0, staged: 1, discardable: 0 },
    };
    expect(titles(staged, "commit…")).toEqual(["Commit…"]);
    expect(
      titles(
        { ...staged, worktree: { unstaged: 3, staged: 0, discardable: 3 } },
        "commit…",
      ),
    ).toEqual([]);
    expect(titles({ ...staged, writing: true }, "commit…")).toEqual([]);
  });

  it("undoes with Cmd+Z and redoes with Cmd+Shift+Z", () => {
    expect(id(history, key("z", { metaKey: true }))).toBe("undo");
    expect(id(history, key("Z", { metaKey: true, shiftKey: true }))).toBe(
      "redo",
    );
    expect(
      shortcutAction(history, key("z", { ctrlKey: true }), false)?.id,
    ).toBe("undo");
    expect(id(repositoryScreen, key("z", { metaKey: true }))).toBeNull();
  });

  it("leaves Cmd+Z to a text field, a dialog, or the palette", () => {
    expect(id({ ...history, typing: true }, key("z", { metaKey: true }))).toBe(
      null,
    );
    expect(
      id(
        { ...history, typing: true },
        key("Z", { metaKey: true, shiftKey: true }),
      ),
    ).toBeNull();
    expect(
      id({ ...history, dialogOpen: true }, key("z", { metaKey: true })),
    ).toBeNull();
    expect(claimedWhilePaletteOpen(key("z", { metaKey: true }), true)).toBe(
      false,
    );
  });

  it("labels the redo shortcut with Shift", () => {
    const shortcut = (mac: boolean) =>
      paletteItems(history, commands(), mac, [], null).find(
        (item) => item.title === "Redo Unstage 2 files",
      )?.shortcut;
    expect(shortcut(true)).toBe("⇧⌘Z");
    expect(shortcut(false)).toBe("Ctrl+Shift+Z");
  });
});

describe("palette shortcut", () => {
  it("opens with Cmd+P on macOS and Ctrl+P elsewhere", () => {
    expect(
      matchesShortcut(PALETTE_SHORTCUT, key("p", { metaKey: true }), true),
    ).toBe(true);
    expect(
      matchesShortcut(PALETTE_SHORTCUT, key("p", { ctrlKey: true }), true),
    ).toBe(false);
    expect(
      matchesShortcut(PALETTE_SHORTCUT, key("p", { ctrlKey: true }), false),
    ).toBe(true);
    expect(
      matchesShortcut(PALETTE_SHORTCUT, key("p", { metaKey: true }), false),
    ).toBe(false);
    expect(
      matchesShortcut(
        PALETTE_SHORTCUT,
        key("P", { metaKey: true, shiftKey: true }),
        true,
      ),
    ).toBe(false);
    expect(matchesShortcut(PALETTE_SHORTCUT, key("p"), true)).toBe(false);
  });

  it("claims the app's own modified shortcuts while it is open", () => {
    expect(claimedWhilePaletteOpen(key("o", { metaKey: true }), true)).toBe(
      true,
    );
    expect(claimedWhilePaletteOpen(key("o", { ctrlKey: true }), false)).toBe(
      true,
    );
    expect(claimedWhilePaletteOpen(key("f", { metaKey: true }), true)).toBe(
      true,
    );
    expect(claimedWhilePaletteOpen(key("f", { ctrlKey: true }), false)).toBe(
      true,
    );
    expect(claimedWhilePaletteOpen(key("f", { ctrlKey: true }), true)).toBe(
      false,
    );
    expect(claimedWhilePaletteOpen(key("Escape"), true)).toBe(false);
    expect(claimedWhilePaletteOpen(key("ArrowDown"), true)).toBe(false);
  });

  it("stays out of text fields", () => {
    expect(typingIn({ tagName: "INPUT", type: "text" })).toBe(true);
    expect(typingIn({ tagName: "INPUT", type: "search" })).toBe(true);
    expect(typingIn({ tagName: "TEXTAREA" })).toBe(true);
    expect(typingIn({ tagName: "DIV", isContentEditable: true })).toBe(true);
    expect(typingIn({ tagName: "INPUT", type: "radio" })).toBe(false);
    expect(typingIn({ tagName: "INPUT", type: "color" })).toBe(false);
    expect(typingIn({ tagName: "TABLE" })).toBe(false);
    expect(typingIn(null)).toBe(false);
  });
});

it("shows the prepared push destination and keeps unavailable push visible but disabled", async () => {
  const { pushControl, pushIntentSchema } = await import("./domain/push");
  const intent = pushIntentSchema.parse({
    purpose: "upstream",
    branch: "refs/heads/topic",
    source: "a".repeat(40),
    remote: "upstream",
    destination: "refs/heads/release",
    endpoint: "https://example.test/project",
    tracksEndpoint: true,
    mode: { kind: "fastForward" },
    fingerprint: "b".repeat(40),
  });
  const available = {
    ...repositoryScreen,
    push: pushControl({ kind: "ready", intent }, null, []),
  };
  const run = commands();
  const item = paletteItems(available, run, true, [], null).find(
    ({ id }) => id === "action:push",
  );
  expect(item?.title).toBe("Push to upstream/release");
  item?.run();
  expect(run.push).toHaveBeenCalledOnce();
  const unavailable = {
    ...repositoryScreen,
    push: pushControl({ kind: "unavailable", reason: "detached" }, null, []),
  };
  const disabled = paletteItems(unavailable, run, true, [], null).find(
    ({ id }) => id === "action:push",
  );
  expect(disabled).toMatchObject({
    title: "Push",
    disabled: true,
    detail: expect.stringContaining("Check out a branch"),
  });
  disabled?.run();
  expect(run.push).toHaveBeenCalledOnce();
  const busy = {
    ...repositoryScreen,
    push: pushControl(
      { kind: "ready", intent },
      "Wait for the current operation.",
      [],
    ),
  };
  expect(
    paletteItems(busy, run, true, [], null).find(
      ({ id }) => id === "action:push",
    ),
  ).toMatchObject({ disabled: true });
});

it("opens the publish review from the palette for an untracked branch", async () => {
  const { pushControl } = await import("./domain/push");
  const context = {
    ...repositoryScreen,
    push: pushControl({ kind: "unavailable", reason: "noUpstream" }, null, []),
  };
  const run = commands();
  const item = paletteItems(context, run, true, [], null).find(
    ({ id }) => id === "action:push",
  );
  expect(item?.title).toBe("Publish branch…");
  expect(item?.disabled).not.toBe(true);
  item?.run();
  expect(run.push).toHaveBeenCalledOnce();
  expect(
    pushControl(
      { kind: "unavailable", reason: "noUpstream" },
      "Wait for fetch.",
      [],
    ).kind,
  ).toBe("disabled");
});

it("offers Merge upstream only when eligible and excludes ordinary destructive actions during a merge", () => {
  const items = (context: ActionContext) =>
    paletteItems(context, commands(), false, [], null).map((item) => item.id);
  expect(items({ ...repositoryScreen, mergeAvailable: true })).toContain(
    "action:mergeUpstream",
  );
  expect(items(repositoryScreen)).not.toContain("action:mergeUpstream");
  const active = items({
    ...repositoryScreen,
    merging: true,
    worktree: { unstaged: 1, staged: 1, discardable: 1 },
    history: { undo: "Save result", redo: null },
  });
  expect(active).toContain("action:undo");
  for (const name of ["focusCommit", "discardAll", "stashChanges"])
    expect(active).not.toContain(`action:${name}`);
});
