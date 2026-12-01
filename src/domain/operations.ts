import { subjectOf } from "./commitMessage";
import { replayNames } from "./merge";
import {
  branchRef,
  shortBranch,
  shortRef,
  shortRemote,
  shortTag,
} from "./refs";
import { shownText, splittable } from "./lineSelection";
import type { BranchRef } from "./overview";
import { pushSucceeded } from "./push";
import type { PushResult } from "./push";
import type { ListSide } from "./worktree";
import type {
  Applied,
  Branch,
  BranchMerged,
  BranchTip,
  EntryId,
  Expect,
  FullRef,
  Head,
  LinePick,
  Oid,
  Operation,
  Problem,
  RepositoryRoot,
  Start,
  StatusEntry,
  Stash,
  Tag,
  Worktree,
  WorktreePatch,
  WorktreeSource,
  WorktreeStatus,
} from "./repository";
import { shortOid } from "./shortOid";

type FileOperation = Extract<Operation, { entries: unknown }>;
type BranchOperation = Extract<
  Operation,
  { kind: "createBranch" | "renameBranch" | "deleteBranch" }
>;
type TagOperation = Extract<Operation, { kind: "createTag" | "deleteTag" }>;
type StashOperation = Extract<
  Operation,
  { kind: "stashPush" | "stashApply" | "stashPop" | "stashDrop" }
>;
type CommitOperation = Extract<
  Operation,
  { kind: "commit" | "amend" | "editMessage" }
>;
type PartOperation = Extract<Operation, { shown: unknown }>;
export type FileWrite = FileOperation["kind"];
type CommitWrite = CommitOperation["kind"];
type PartWrite = PartOperation["kind"];

export type Write = {
  operation: Operation;
  expect: Expect;
  label?: string;
};

export function writeFor(
  kind: FileWrite,
  status: WorktreeStatus,
  paths: readonly string[],
): Write | null {
  const wanted = new Set(paths);
  const entries = status.entries.filter((entry) => wanted.has(entry.path));
  if (entries.length === 0) return null;
  return { operation: { kind, entries }, expect: { head: status.head } };
}

export function commitWrite(
  kind: CommitWrite,
  status: WorktreeStatus,
  message: string,
): Write {
  const operation: Operation =
    kind === "editMessage"
      ? { kind, message }
      : { kind, message, staged: status.stagedStamp };
  return { operation, expect: { head: status.head } };
}

export type PartAction = "stage" | "unstage" | "discard";
export type PartChoice =
  | { kind: "hunk"; hunk: number }
  | { kind: "lines"; lines: LinePick[] };

const hunkWrites = {
  stage: "stageHunk",
  unstage: "unstageHunk",
  discard: "discardHunk",
} as const satisfies Record<PartAction, PartWrite>;
const lineWrites = {
  stage: "stageLines",
  unstage: "unstageLines",
  discard: "discardLines",
} as const satisfies Record<PartAction, PartWrite>;

const decodedWithReplacements = (path: string) => path.includes("\uFFFD");

export function partActions(
  patch: WorktreePatch,
  entry: StatusEntry | undefined,
  side: ListSide,
): readonly PartAction[] {
  const shown = shownText(patch);
  if (
    shown === null ||
    !splittable(shown) ||
    entry === undefined ||
    side === "conflict" ||
    decodedWithReplacements(entry.path)
  )
    return [];
  switch (entry.kind) {
    case "unmerged":
      return [];
    case "untracked":
      return ["stage", "discard"];
    case "renamed":
      if (entry.submodule !== null || entry.side.kind === "unstaged") return [];
      return side === "staged" ? ["unstage"] : ["stage", "discard"];
    case "ordinary": {
      if (entry.submodule !== null) return [];
      if (side === "staged") return ["unstage"];
      const addedWithIntent = entry.index === null;
      return addedWithIntent ? ["stage"] : ["stage", "discard"];
    }
  }
}

export function partWrite(
  action: PartAction,
  status: WorktreeStatus,
  path: string,
  shown: string,
  choice: PartChoice,
): Write {
  const operation: Operation =
    choice.kind === "hunk"
      ? { kind: hunkWrites[action], path, hunk: choice.hunk, shown }
      : { kind: lineWrites[action], path, lines: choice.lines, shown };
  return { operation, expect: { head: status.head } };
}

const isStashOperation = (operation: Operation): operation is StashOperation =>
  operation.kind === "stashPush" ||
  operation.kind === "stashApply" ||
  operation.kind === "stashPop" ||
  operation.kind === "stashDrop";

export const movesRefs = (operation: Operation) =>
  "message" in operation ||
  isBranchOperation(operation) ||
  isTagOperation(operation) ||
  isStashOperation(operation) ||
  operation.kind === "checkout" ||
  operation.kind === "replay" ||
  operation.kind === "rebase" ||
  operation.kind === "continueRebase" ||
  operation.kind === "skipRebase";

export type BranchAsk =
  | { kind: "create"; at: Start; from: string }
  | { kind: "rename"; branch: BranchTip; name: string }
  | { kind: "delete"; branch: BranchTip; name: string };

/** A sidebar branch as a Check out target or a Try it locally source. */
export const startAt = ({ kind, reference, oid }: Branch): WorktreeSource =>
  kind === "local"
    ? { kind: "local", reference, oid }
    : { kind: "remote", reference, oid };

/**
 * What Remove worktree can do for the worktree that holds a branch: nothing
 * for the main worktree, which Git never removes, and only from another
 * worktree for the open one.
 */
export type WorktreeRemoval =
  | { kind: "none" }
  | { kind: "open"; worktree: Worktree }
  | { kind: "linked"; worktree: Worktree };

export function worktreeRemoval(holder: Worktree | undefined): WorktreeRemoval {
  if (holder === undefined || holder.main) return { kind: "none" };
  return { kind: holder.current ? "open" : "linked", worktree: holder };
}

export const removableWorktree = (holder: Worktree | undefined) => {
  const removal = worktreeRemoval(holder);
  return removal.kind === "linked" ? removal.worktree.name : null;
};

export const OPEN_WORKTREE_REMOVAL =
  "Open another worktree of this repository to remove this one.";

export function branchAsks(branch: Branch): {
  create: BranchAsk;
  rename: BranchAsk | null;
  delete: BranchAsk | null;
} {
  const { reference, oid, name } = branch;
  const create: BranchAsk = { kind: "create", at: startAt(branch), from: name };
  if (branch.kind === "remote") return { create, rename: null, delete: null };
  const tip = { reference, oid };
  return {
    create,
    rename: { kind: "rename", branch: tip, name },
    delete: { kind: "delete", branch: tip, name },
  };
}

const isBranchOperation = (
  operation: Operation,
): operation is BranchOperation =>
  operation.kind === "createBranch" ||
  operation.kind === "renameBranch" ||
  operation.kind === "deleteBranch";

export const localBranch = (name: string, oid: Oid): Branch => ({
  kind: "local",
  reference: branchRef(name),
  name,
  oid,
  upstream: null,
});

type BranchStep = { left: Branch | null; gone: FullRef | null };

export function branchStep(operation: BranchOperation, step: Step): BranchStep {
  switch (operation.kind) {
    case "createBranch": {
      const { name, at } = operation;
      return step === "undo"
        ? { left: null, gone: branchRef(name) }
        : { left: localBranch(name, at.oid), gone: null };
    }
    case "renameBranch": {
      const { branch, to } = operation;
      const [from, into] =
        step === "undo"
          ? [to, shortBranch(branch.reference)]
          : [shortBranch(branch.reference), to];
      return { left: localBranch(into, branch.oid), gone: branchRef(from) };
    }
    case "deleteBranch": {
      const { branch } = operation;
      return step === "undo"
        ? {
            left: localBranch(shortBranch(branch.reference), branch.oid),
            gone: null,
          }
        : { left: null, gone: branch.reference };
    }
  }
}

export type RefStep = { left: FullRef | null; gone: FullRef | null };

export function refStep(operation: Operation, step: Step): RefStep | null {
  if (isBranchOperation(operation)) {
    const { left, gone } = branchStep(operation, step);
    return { left: left?.reference ?? null, gone };
  }
  if (!isTagOperation(operation)) return null;
  const reference =
    operation.kind === "createTag"
      ? (`refs/tags/${operation.name}` as FullRef)
      : operation.tag.reference;
  return (operation.kind === "createTag") === (step === "redo")
    ? { left: reference, gone: null }
    : { left: null, gone: reference };
}

export type TagAsk =
  | { kind: "create"; at: Oid; subject: string }
  | { kind: "delete"; tag: Tag };

const isTagOperation = (operation: Operation): operation is TagOperation =>
  operation.kind === "createTag" || operation.kind === "deleteTag";

export const createTagWrite = (
  name: string,
  at: Oid,
  message: string,
  head: Head,
): Write => ({
  operation: {
    kind: "createTag",
    name,
    at,
    message: message.trim() === "" ? null : message,
  },
  expect: { head },
});

export const answeredInTagDialog = ({ kind }: Problem) =>
  kind === "invalidRef" || kind === "gitFailed" || kind === "missingIdentity";

export const deleteTagWrite = (tag: Tag, head: Head): Write => ({
  operation: {
    kind: "deleteTag",
    tag: { reference: tag.reference, oid: tag.object },
  },
  expect: { head },
});

const stashTip = ({ name, oid, message }: Stash) => ({ name, oid, message });

export const stashPushWrite = (
  message: string,
  untracked: boolean,
  paths: readonly string[],
  head: Head,
): Write => ({
  operation: { kind: "stashPush", message, untracked, paths: [...paths] },
  expect: { head },
});

export const stashApplyWrite = (stash: Stash, head: Head): Write => ({
  operation: { kind: "stashApply", stash: stashTip(stash) },
  expect: { head },
});

export const stashPopWrite = (stash: Stash, head: Head): Write => ({
  operation: { kind: "stashPop", stash: stashTip(stash) },
  expect: { head },
});

export const stashDropWrite = (stash: Stash, head: Head): Write => ({
  operation: { kind: "stashDrop", stash: stashTip(stash) },
  expect: { head },
});

const stashBranch = /^(?:WIP on|On) ([^:]*): /;

export const stashTitle = (message: string) => message.replace(stashBranch, "");

const stashLabel = ({ name, message }: { name: string; message?: string }) =>
  message === undefined ? name : `stash ${quoted(stashTitle(message))}`;

/** The worktree apply and pop change. A selected worktree wins. Otherwise the one worktree checked out on the branch Git names in the stash message, then the repository that was added. */
export function worktreeForStash(
  repository: {
    root: RepositoryRoot;
    head: Head;
    worktrees: readonly { root: RepositoryRoot; head: Head }[];
  },
  message: string,
  selected: { root: RepositoryRoot; head: Head } | null,
): { root: RepositoryRoot; head: Head } {
  if (selected) return selected;
  const branch = stashBranch.exec(message)?.[1];
  if (branch && branch !== "(no branch)") {
    const reference = branchRef(branch);
    const matches = repository.worktrees.filter(
      (worktree) =>
        worktree.head.kind === "attached" &&
        worktree.head.reference === reference,
    );
    const worktree = matches[0];
    if (matches.length === 1 && worktree) {
      return { root: worktree.root, head: worktree.head };
    }
  }
  return { root: repository.root, head: repository.head };
}

export const noticeLabel = (step: Step, operation: Operation, label: string) =>
  step === "undo" &&
  (operation.kind === "stashPop" || operation.kind === "stashDrop")
    ? `${label}. The entry returns at stash@{0}`
    : label;

export const branchWrite = (operation: BranchOperation, head: Head): Write => ({
  operation,
  expect: { head },
});

export const checkoutWrite = (target: Start, head: Head): Write => ({
  operation: { kind: "checkout", target },
  expect: { head },
});

const startName = (start: Start) =>
  start.kind === "commit" ? shortOid(start.oid) : shortRef(start.reference);

export function notMergedInto(
  name: string,
  merged: BranchMerged,
  head: string,
): string | null {
  const missing = [
    ...(merged.head ? [] : [head]),
    ...(merged.upstream && !merged.upstream.merged
      ? [`its upstream ${shortRemote(merged.upstream.reference)}`]
      : []),
  ];
  if (missing.length === 0) return null;
  return `${name} is not merged into ${missing.join(" or ")}.`;
}

function discardable(entry: StatusEntry): boolean {
  switch (entry.kind) {
    case "ordinary": {
      const addedWithIntent = entry.index === null;
      return (
        entry.submodule === null &&
        !addedWithIntent &&
        entry.sides.kind !== "staged"
      );
    }
    case "renamed":
      return (
        entry.submodule === null &&
        entry.side.kind === "staged" &&
        entry.side.unstaged !== null
      );
    case "untracked": {
      const nestedRepository = entry.path.endsWith("/");
      return !nestedRepository;
    }
    case "unmerged":
      return false;
  }
}

export const discardablePaths = (status: WorktreeStatus): ReadonlySet<string> =>
  new Set(status.entries.filter(discardable).map((entry) => entry.path));

export function discardChoice(
  status: WorktreeStatus,
  paths: readonly string[],
): { paths: string[]; untracked: number; skipped: number } {
  const able = discardablePaths(status);
  const kept = paths.filter((path) => able.has(path));
  const chosen = new Set(kept);
  const untracked = status.entries.filter(
    (entry) => entry.kind === "untracked" && chosen.has(entry.path),
  ).length;
  return { paths: kept, untracked, skipped: paths.length - kept.length };
}

const SHOWN_PATHS = 10;

export function shownPaths(paths: readonly string[]): {
  shown: readonly string[];
  more: number;
} {
  return {
    shown: paths.slice(0, SHOWN_PATHS),
    more: Math.max(0, paths.length - SHOWN_PATHS),
  };
}

const SUBJECT_LIMIT = 60;

function quoted(message: string): string {
  const subject = subjectOf(message);
  return `“${subject.length > SUBJECT_LIMIT ? `${subject.slice(0, SUBJECT_LIMIT - 1)}…` : subject}”`;
}

/** A write is named as a command before it runs, and as a result once it has. */
type Tense = "now" | "past";
type Verb = Record<Tense, string>;

const commitVerbs: Record<CommitWrite, Verb> = {
  commit: { now: "Commit", past: "Committed" },
  amend: { now: "Amend", past: "Amended" },
  editMessage: { now: "Edit message to", past: "Edited message to" },
};

const fileVerbs: Record<FileWrite, Verb> = {
  stageFiles: { now: "Stage", past: "Staged" },
  unstageFiles: { now: "Unstage", past: "Unstaged" },
  discard: { now: "Discard", past: "Discarded" },
};

const partVerbs: Record<PartWrite, Verb> = {
  stageHunk: { now: "Stage a hunk of", past: "Staged a hunk of" },
  unstageHunk: { now: "Unstage a hunk of", past: "Unstaged a hunk of" },
  discardHunk: { now: "Discard a hunk of", past: "Discarded a hunk of" },
  stageLines: { now: "Stage lines of", past: "Staged lines of" },
  unstageLines: { now: "Unstage lines of", past: "Unstaged lines of" },
  discardLines: { now: "Discard lines of", past: "Discarded lines of" },
};

/**
 * Whether a landed write posts its result with Undo. Staging and resolving run
 * often and show their result in place, so a notice for each would replace the
 * one worth reading.
 */
export const announcesResult: Record<Operation["kind"], boolean> = {
  stageFiles: false,
  unstageFiles: false,
  stageHunk: false,
  unstageHunk: false,
  stageLines: false,
  unstageLines: false,
  saveConflict: false,
  resolveWhole: false,
  discard: true,
  discardHunk: true,
  discardLines: true,
  commit: true,
  amend: true,
  editMessage: true,
  createBranch: true,
  renameBranch: true,
  deleteBranch: true,
  checkout: true,
  createTag: true,
  deleteTag: true,
  stashPush: true,
  stashApply: true,
  stashPop: true,
  stashDrop: true,
  replay: true,
  finishReplay: true,
  rebase: true,
  continueRebase: true,
  skipRebase: true,
};

function folderOf(path: string): string[] {
  return path.replace(/\/$/, "").split("/").slice(0, -1);
}

function sharedFolder(paths: readonly string[]): string {
  const [first = [], ...rest] = paths.map(folderOf);
  let length = first.length;
  for (const folder of rest) {
    let same = 0;
    while (same < length && folder[same] === first[same]) same++;
    length = same;
  }
  return first.slice(0, length).join("/");
}

export function describe(operation: Operation, tense: Tense = "now"): string {
  const say = (now: string, past: string) => (tense === "now" ? now : past);
  switch (operation.kind) {
    case "saveConflict":
      return `${say("Save", "Saved")} conflict result for ${operation.path}`;
    case "resolveWhole":
      return `${say("Keep", "Kept")} the ${operation.keep} side of ${operation.path}`;
    case "createBranch":
      return `${say("Create", "Created")} branch ${operation.name}`;
    case "renameBranch":
      return `${say("Rename", "Renamed")} branch ${shortBranch(operation.branch.reference)} to ${operation.to}`;
    case "deleteBranch":
      return `${say("Delete", "Deleted")} branch ${shortBranch(operation.branch.reference)}`;
    case "checkout":
      return `${say("Check out", "Checked out")} ${startName(operation.target)}`;
    case "createTag":
      return `${say("Create", "Created")} tag ${operation.name}`;
    case "deleteTag":
      return `${say("Delete", "Deleted")} tag ${shortTag(operation.tag.reference)}`;
    case "stashPush":
      return operation.message.trim() === ""
        ? `${say("Stash", "Stashed")} changes`
        : `${say("Stash", "Stashed")} ${quoted(operation.message)}`;
    case "stashApply":
      return `${say("Apply", "Applied")} ${stashLabel(operation.stash)}`;
    case "stashPop":
      return `${say("Pop", "Popped")} ${stashLabel(operation.stash)}`;
    case "stashDrop":
      return `${say("Drop", "Dropped")} ${stashLabel(operation.stash)}`;
    case "replay": {
      const { kind, commit, subject, destination } = operation.review;
      const { title, past } = replayNames[kind];
      return tense === "now"
        ? `${title} ${quoted(subject)}`
        : `${past} ${shortOid(commit)} ${kind === "cherryPick" ? "onto" : "on"} ${shortBranch(destination.reference)}`;
    }
    case "finishReplay": {
      const { title, past } = replayNames[operation.of.kind];
      return `${say(title, past)} ${quoted(operation.message)}`;
    }
    case "rebase":
      return `${say("Rebase", "Rebased")} ${shortBranch(operation.branch)} onto ${shortRef(operation.onto.reference)}`;
    // Its undo entry holds the whole rebase, whichever step ended it.
    case "continueRebase":
    case "skipRebase":
      return `${say("Rebase", "Rebased")} ${shortBranch(operation.of.branch)} onto ${shortOid(operation.of.onto)}`;
  }
  if ("message" in operation)
    return `${commitVerbs[operation.kind][tense]} ${quoted(operation.message)}`;
  if ("shown" in operation)
    return `${partVerbs[operation.kind][tense]} ${operation.path}`;
  const paths = operation.entries.map((entry) => entry.path);
  const resolving =
    operation.kind === "stageFiles" &&
    operation.entries.every((entry) => entry.kind === "unmerged");
  const folder = sharedFolder(paths);
  const files =
    paths.length === 1
      ? paths[0]
      : `${paths.length.toLocaleString()} files${folder === "" ? "" : ` in ${folder}`}`;
  if (resolving) return `${say("Mark", "Marked")} ${files} resolved`;
  return `${fileVerbs[operation.kind][tense]} ${files}`;
}

/** What a write is called while it runs or if it fails. A refused Finish must not read as a refused start. */
export function attemptLabel(operation: Operation): string {
  switch (operation.kind) {
    case "finishReplay":
      return `Finish ${replayNames[operation.of.kind].noun} ${quoted(operation.message)}`;
    case "continueRebase":
      return "Continue rebase";
    case "skipRebase":
      return "Skip commit";
    default:
      return describe(operation);
  }
}

export type Step = "undo" | "redo";

export type HistoryEntry = Applied & { label: string };

export type History =
  | { kind: "unread" }
  | { kind: "read"; undo: HistoryEntry | null; redo: HistoryEntry | null }
  | { kind: "unreadable"; problem: Problem };

export const nextEntry = (history: History, step: Step) =>
  history.kind === "read" ? history[step] : null;

export const steppedText = ({
  step,
  label,
}: Extract<WriteNotice, { kind: "stepped" }>) =>
  `${step === "undo" ? "Undid" : "Redid"} ${label}`;

export const pulledText = ({
  branch,
  commits,
}: Extract<WriteNotice, { kind: "pulled" }>) =>
  `Pulled ${commits.toLocaleString()} ${commits === 1 ? "commit" : "commits"} into ${shortBranch(branch)}.`;

export const fetchedText = ({
  remotes,
  moved,
}: Extract<WriteNotice, { kind: "fetched" }>) =>
  `Fetched ${new Intl.ListFormat("en").format(remotes)}. ${
    moved === 0
      ? "No branches moved."
      : `${moved.toLocaleString()} ${moved === 1 ? "branch" : "branches"} moved.`
  }`;

export const advancedText = ({
  branches,
}: Extract<WriteNotice, { kind: "advanced" }>) =>
  `Fast-forwarded ${
    branches.length <= 3
      ? new Intl.ListFormat("en").format(branches.map(shortBranch))
      : `${branches.length.toLocaleString()} branches`
  }.`;

export const historyFailure = (problem: Problem) =>
  `Undo and redo are unavailable. ${problem.message}`;

export type WriteNotice =
  | { kind: "stepped"; step: Step; label: string }
  | ({ kind: "pushed" } & PushResult)
  | { kind: "pulled"; branch: BranchRef; commits: number }
  | { kind: "wrote"; operation: Operation; entry: EntryId }
  | { kind: "fetched"; remotes: readonly string[]; moved: number }
  | { kind: "advanced"; branches: readonly BranchRef[] }
  | { kind: "removedWorktree"; name: string }
  | {
      kind: "failed";
      action: "write";
      label: string;
      problem: Problem;
      operation: Operation;
    }
  | {
      kind: "failed";
      action: Step;
      label: string;
      problem: Problem;
      entry: EntryId;
    };

const confirmations: Record<Exclude<WriteNotice["kind"], "pushed">, boolean> = {
  fetched: true,
  pulled: true,
  advanced: true,
  stepped: false,
  wrote: false,
  removedWorktree: false,
  failed: false,
};

/** A confirmation leaves on its own. A notice that offers an action, reports a problem, or says what cannot be undone stays until dismissed. */
export function isConfirmation(notice: WriteNotice) {
  if (notice.kind !== "pushed") return confirmations[notice.kind];
  const { outcome, refreshProblem } = notice;
  return (
    pushSucceeded[outcome.kind] &&
    refreshProblem === null &&
    (outcome.kind !== "published" || outcome.tracking.kind === "set")
  );
}

export type StaleReason = Extract<Problem, { kind: "staleView" }>["reason"];

type KnownStale = Exclude<
  Extract<Problem, { kind: "staleView" }>,
  { reason: "unknown" }
>;

export const rereadsRepository = (problem: Problem) =>
  problem.kind === "staleView" &&
  (problem.reason === "headMoved" ||
    problem.reason === "branchChanged" ||
    problem.reason === "tagChanged" ||
    problem.reason === "stashChanged");

function listed(paths: readonly string[]): string {
  const shown =
    paths.length <= 3
      ? paths
      : [
          ...paths.slice(0, 2),
          `${(paths.length - 2).toLocaleString()} more files`,
        ];
  return new Intl.ListFormat("en").format(shown);
}

function staleCause(problem: KnownStale, step: Step | null): string {
  switch (problem.reason) {
    case "headMoved":
      return step === null
        ? "HEAD moved since L1 Git read this worktree."
        : `HEAD moved after this change, so L1 Git cannot ${step} it exactly.`;
    case "pathChanged":
    case "branchChanged":
    case "tagChanged":
    case "stashChanged":
      return problem.message;
    case "pathNotChosen": {
      const { paths } = problem;
      const one = paths.length === 1;
      return step === null
        ? `Git would also change ${listed(paths)}, which ${one ? "was" : "were"} not chosen.`
        : `Git would also change ${listed(paths)}, which ${one ? "is" : "are"} outside this change, so L1 Git cannot ${step} it.`;
    }
    case "stagedChanged":
      return "The staged files changed since L1 Git showed them.";
    case "historyChanged":
      return "The undo history changed since L1 Git showed it.";
  }
}

const HOOK_LINES = 3;

export const hookOutputTail = (problem: Problem): string[] =>
  problem.kind === "afterHookFailed"
    ? problem.output
        .split(/\r?\n|\r/)
        .filter((line) => line.trim() !== "")
        .slice(-HOOK_LINES)
    : [];

const lowerFirst = (text: string) =>
  text.charAt(0).toLowerCase() + text.slice(1);

export function failureText(
  notice: Extract<WriteNotice, { kind: "failed" }>,
  history: History,
): string {
  const { action, label, problem } = notice;
  const what =
    action === "write"
      ? `Could not ${lowerFirst(label)}.`
      : `Could not ${action} ${label}.`;
  if (problem.kind === "raced" || problem.kind === "afterHookFailed")
    return problem.message;
  if (problem.kind !== "staleView" || problem.reason === "unknown")
    return `${what} ${problem.message}`;
  if (action === "write") {
    const part = "shown" in notice.operation;
    if (part && problem.reason === "pathChanged")
      return `${what} The file changed since L1 Git showed its diff. L1 Git reread the diff, so check it and try again.`;
    if (
      problem.reason === "pathChanged" ||
      problem.reason === "branchChanged" ||
      problem.reason === "tagChanged" ||
      problem.reason === "stashChanged" ||
      (part && problem.reason === "pathNotChosen")
    )
      return `${what} ${problem.message}`;
    return `${what} ${staleCause(problem, null)} L1 Git reread the worktree, so check the lists and try again.`;
  }
  const cause = `${what} ${staleCause(problem, action)}`;
  if (history.kind !== "read") return cause;
  const then =
    history[action]?.id !== notice.entry
      ? "L1 Git reread the undo history."
      : action === "undo"
        ? "Undo goes in order, so older changes stay blocked until this one can be undone."
        : "Redo stays blocked until this one can be redone. A new change clears it.";
  return `${cause} ${then}`;
}
