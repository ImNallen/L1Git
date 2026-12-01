import { z } from "zod";

export const rootSchema = z
  .string()
  .regex(/^(?:\/|[A-Za-z]:[\\/]|\\\\)/)
  .brand<"RepositoryRoot">();
export const oidSchema = z
  .string()
  .regex(/^(?:[a-f0-9]{40}|[a-f0-9]{64})$/)
  .brand<"Oid">();
export const refSchema = z
  .string()
  .regex(/^refs\/.+\/.+$/)
  .brand<"FullRef">();
export const localRefSchema = z
  .string()
  .regex(/^refs\/heads\/.+$/)
  .brand<"FullRef">();
const tagRefSchema = z
  .string()
  .regex(/^refs\/tags\/.+$/)
  .brand<"FullRef">();
const remoteRefSchema = z
  .string()
  .regex(/^refs\/remotes\/.+\/.+$/)
  .brand<"FullRef">();
export const branchTipSchema = z.strictObject({
  reference: localRefSchema,
  oid: oidSchema,
});
const tagTipSchema = z.strictObject({
  reference: tagRefSchema,
  oid: oidSchema,
});
const localStartSchema = z.strictObject({
  kind: z.literal("local"),
  reference: localRefSchema,
  oid: oidSchema,
});
const remoteStartSchema = z.strictObject({
  kind: z.literal("remote"),
  reference: remoteRefSchema,
  oid: oidSchema,
});
const startSchema = z.discriminatedUnion("kind", [
  z.strictObject({ kind: z.literal("commit"), oid: oidSchema }),
  localStartSchema,
  remoteStartSchema,
]);
/** What Try it locally checks out: a branch, never a bare commit. */
export const worktreeSourceSchema = z.discriminatedUnion("kind", [
  localStartSchema,
  remoteStartSchema,
]);
export const worktreeReviewSchema = z.strictObject({
  folder: z.string().min(1),
  branch: z.discriminatedUnion("kind", [
    z.strictObject({ kind: z.literal("existing"), reference: localRefSchema }),
    z.strictObject({
      kind: z.literal("new"),
      reference: localRefSchema,
      upstream: remoteRefSchema.nullable(),
    }),
  ]),
});
export const headSchema = z.discriminatedUnion("kind", [
  z.strictObject({
    kind: z.literal("attached"),
    reference: refSchema,
    oid: oidSchema,
  }),
  z.strictObject({ kind: z.literal("unborn"), reference: refSchema }),
  z.strictObject({ kind: z.literal("detached"), oid: oidSchema }),
]);
export const branchSchema = z.discriminatedUnion("kind", [
  z.object({
    kind: z.literal("local"),
    reference: refSchema,
    name: z.string(),
    oid: oidSchema,
    upstream: refSchema.nullable(),
  }),
  z.object({
    kind: z.literal("remote"),
    reference: refSchema,
    name: z.string(),
    oid: oidSchema,
    remote: z.string(),
  }),
]);
const tagSchema = z.object({
  reference: refSchema,
  name: z.string(),
  oid: oidSchema,
  object: oidSchema,
  annotated: z.boolean(),
});
const stashSchema = z.object({
  name: z.string(),
  oid: oidSchema,
  message: z.string(),
  timestamp: z.number().int(),
});
const stashTipSchema = z.strictObject({
  name: z.string(),
  oid: oidSchema,
  message: z.string().optional(),
});
const submoduleSchema = z.object({
  path: z.string(),
  oid: oidSchema,
});
const worktreeSchema = z.object({
  root: rootSchema,
  name: z.string(),
  head: headSchema,
  current: z.boolean(),
  /** The repository's main worktree, which Git never removes. */
  main: z.boolean(),
});
const commitSchema = z.object({
  oid: oidSchema,
  parents: z.array(oidSchema),
  subject: z.string(),
  author: z.string(),
  email: z.string(),
  timestamp: z.number().int(),
});
/** `commit` carries the combined changes of the branch that ends at `tip`. */
const squashSchema = z.object({ tip: oidSchema, commit: oidSchema });
/** A repository by its name on one GitHub. A pull request's head names its
 * fork without the host, which is always its base's. */
export const repositoryNameSchema = z.object({
  owner: z.string(),
  repo: z.string(),
});
/** `host` is the lowercase hostname, without a port, as Hosts names it. */
export const githubRepositorySchema = repositoryNameSchema.extend({
  host: z.string(),
});
export type GitHubRepository = z.infer<typeof githubRepositorySchema>;

/** `owner/repo`, after its host when that is not github.com. */
export const repositoryTitle = ({ host, owner, repo }: GitHubRepository) =>
  host === "github.com" ? `${owner}/${repo}` : `${host}/${owner}/${repo}`;

/** Names one repository in keys and storage, ignoring case as GitHub does.
 * github.com's stay `owner/repo`, as they were before other hosts. */
export const repositoryKey = (github: GitHubRepository) =>
  repositoryTitle(github).toLowerCase();

/** A remote, and the repository its URL names on whatever host it is. */
export const remoteSchema = z.object({
  name: z.string(),
  url: z.string(),
  github: githubRepositorySchema.nullable(),
});
export const snapshotSchema = z.object({
  root: rootSchema,
  name: z.string(),
  head: headSchema,
  branches: z.array(branchSchema),
  tags: z.array(tagSchema),
  stashes: z.array(stashSchema),
  submodules: z.array(submoduleSchema),
  worktrees: z.array(worktreeSchema),
  remotes: z.array(remoteSchema),
  commits: z.array(commitSchema),
  squashes: z.array(squashSchema),
  historyTruncated: z.boolean(),
});
export const historyMatchesSchema = z.object({
  matches: z.array(
    z.object({ oid: oidSchema, position: z.number().int().nonnegative() }),
  ),
  more: z.boolean(),
});
export const refsSchema = snapshotSchema.pick({
  root: true,
  name: true,
  head: true,
  branches: true,
  tags: true,
  stashes: true,
  submodules: true,
});
const changeStatusSchema = z.enum(["A", "D", "M", "T"]);
export const detailSchema = z.object({
  base: z.discriminatedUnion("kind", [
    z.strictObject({ kind: z.literal("emptyTree") }),
    z.strictObject({ kind: z.literal("firstParent") }),
    z.strictObject({ kind: z.literal("commit"), commit: commitSchema }),
  ]),
  target: z.discriminatedUnion("kind", [
    z.strictObject({
      kind: z.literal("commit"),
      commit: commitSchema,
      message: z.string(),
    }),
    z.strictObject({
      kind: z.literal("worktree"),
      root: rootSchema,
      head: headSchema,
    }),
  ]),
  files: z.array(z.object({ path: z.string(), status: changeStatusSchema })),
});
export const filePatchSchema = z.discriminatedUnion("kind", [
  z.strictObject({
    kind: z.literal("text"),
    patch: z.string(),
    lossy: z.boolean(),
  }),
  z.strictObject({ kind: z.literal("binary") }),
  z.strictObject({
    kind: z.literal("tooLarge"),
    bytes: z.number().int().positive(),
  }),
]);
export const fileHistorySchema = z.array(
  z.strictObject({ commit: commitSchema, path: z.string() }),
);
const blameRangeSchema = z.strictObject({
  oid: oidSchema,
  start: z.number().int().positive(),
  lines: z.number().int().positive(),
  author: z.string(),
  email: z.string(),
  timestamp: z.number().int(),
  summary: z.string(),
});
export const blameSchema = z.discriminatedUnion("kind", [
  z.strictObject({
    kind: z.literal("text"),
    contents: z.string(),
    lossy: z.boolean(),
    ranges: z.array(blameRangeSchema),
  }),
  z.strictObject({ kind: z.literal("binary") }),
  z.strictObject({
    kind: z.literal("tooLarge"),
    bytes: z.number().int().positive(),
  }),
]);
export const lineStatsSchema = z.array(
  z.object({
    oid: oidSchema,
    added: z.number().int().nonnegative(),
    deleted: z.number().int().nonnegative(),
  }),
);
const sidesSchema = z.discriminatedUnion("kind", [
  z.strictObject({ kind: z.literal("staged"), staged: changeStatusSchema }),
  z.strictObject({ kind: z.literal("unstaged"), unstaged: changeStatusSchema }),
  z.strictObject({
    kind: z.literal("both"),
    staged: changeStatusSchema,
    unstaged: changeStatusSchema,
  }),
]);
const submoduleStateSchema = z.strictObject({
  commitChanged: z.boolean(),
  modified: z.boolean(),
  untracked: z.boolean(),
});
const modeSchema = z.enum(["100644", "100755", "120000", "160000"]);
const indexObjectSchema = z.strictObject({
  mode: modeSchema,
  oid: oidSchema,
});
const stagesSchema = z.strictObject({
  base: indexObjectSchema.nullable(),
  ours: indexObjectSchema.nullable(),
  theirs: indexObjectSchema.nullable(),
});
const moveSideSchema = z.discriminatedUnion("kind", [
  z.strictObject({
    kind: z.literal("staged"),
    unstaged: changeStatusSchema.nullable(),
    index: indexObjectSchema,
  }),
  z.strictObject({ kind: z.literal("unstaged"), original: indexObjectSchema }),
]);
const conflictSchema = z.enum([
  "bothDeleted",
  "addedByUs",
  "deletedByThem",
  "addedByThem",
  "deletedByUs",
  "bothAdded",
  "bothModified",
]);
export const statusEntrySchema = z.discriminatedUnion("kind", [
  z.strictObject({
    kind: z.literal("ordinary"),
    path: z.string(),
    submodule: submoduleStateSchema.nullable(),
    sides: sidesSchema,
    index: indexObjectSchema.nullable(),
  }),
  z.strictObject({
    kind: z.literal("renamed"),
    path: z.string(),
    original: z.string(),
    how: z.enum(["renamed", "copied"]),
    submodule: submoduleStateSchema.nullable(),
    side: moveSideSchema,
  }),
  z.strictObject({
    kind: z.literal("unmerged"),
    path: z.string(),
    conflict: conflictSchema,
    submodule: submoduleStateSchema.nullable(),
    stages: stagesSchema,
  }),
  z.strictObject({ kind: z.literal("untracked"), path: z.string() }),
]);
export const stagedStampSchema = z
  .string()
  .regex(/^[0-9a-f]{40}$/)
  .brand<"StagedStamp">();
export const worktreeStatusSchema = z.strictObject({
  root: rootSchema,
  head: headSchema,
  entries: z.array(statusEntrySchema),
  stagedStamp: stagedStampSchema,
});
const sideSchema = z.enum(["staged", "unstaged"]);
export const worktreePatchSchema = z.discriminatedUnion("kind", [
  z.strictObject({ kind: z.literal("diff"), diff: filePatchSchema }),
  z.strictObject({
    kind: z.literal("submodule"),
    submodule: submoduleStateSchema,
  }),
  z.strictObject({
    kind: z.literal("conflicted"),
    conflict: conflictSchema,
    diff: filePatchSchema.nullable(),
  }),
]);
export const CONFLICT_TEXT_LIMIT = 256 * 1024;
export const conflictTextSchema = z
  .string()
  .refine(
    (text) =>
      new TextEncoder().encode(text).length <= CONFLICT_TEXT_LIMIT &&
      !text.includes("\0"),
    "Use UTF-8 text without NUL bytes, up to 256 KiB.",
  );
export const conflictVersionSchema = z
  .string()
  .regex(/^[a-f0-9]{40}$/)
  .brand<"ConflictVersion">();
const conflictObjectSchema = z.strictObject({
  mode: z.enum(["100644", "100755"]),
  oid: oidSchema,
});
export const conflictSnapshotSchema = z.strictObject({
  root: rootSchema,
  path: z.string().max(4096),
  head: headSchema,
  entry: z.strictObject({
    kind: z.literal("unmerged"),
    path: z.string(),
    conflict: z.literal("bothModified"),
    submodule: z.null(),
    stages: z.strictObject({
      base: conflictObjectSchema,
      ours: conflictObjectSchema,
      theirs: conflictObjectSchema,
    }),
  }),
  version: conflictVersionSchema,
  base: conflictTextSchema,
  current: conflictTextSchema,
  incoming: conflictTextSchema,
  working: conflictTextSchema,
});
const conflictUnsupportedSchema = z.enum([
  "structural",
  "binary",
  "encoding",
  "tooLarge",
  "specialFile",
  "attributes",
]);
export const conflictFileSchema = z.discriminatedUnion("kind", [
  z.strictObject({
    kind: z.literal("editable"),
    snapshot: conflictSnapshotSchema,
  }),
  z.strictObject({
    kind: z.literal("external"),
    root: rootSchema,
    path: z.string(),
    reason: conflictUnsupportedSchema,
  }),
]);
const conflictSideSchema = z.strictObject({
  mode: modeSchema,
  size: z.number().int().nonnegative(),
});
const wholeFileShapeSchema = z.enum([
  "deletedByThem",
  "deletedByUs",
  "addedByUs",
  "addedByThem",
  "binary",
  "symlink",
]);
const wholeFileDiskSchema = z.enum([
  "matchesCurrent",
  "matchesIncoming",
  "missing",
  "edited",
  "unknown",
]);
export const conflictSummarySchema = z.array(
  z.discriminatedUnion("kind", [
    z.strictObject({
      kind: z.literal("text"),
      path: z.string(),
      conflicts: z.number().int().nonnegative(),
    }),
    z.strictObject({
      kind: z.literal("wholeFile"),
      path: z.string(),
      version: conflictVersionSchema,
      shape: wholeFileShapeSchema,
      current: conflictSideSchema.nullable(),
      incoming: conflictSideSchema.nullable(),
      disk: wholeFileDiskSchema,
    }),
    z.strictObject({
      kind: z.literal("external"),
      path: z.string(),
      reason: conflictUnsupportedSchema,
    }),
  ]),
);
const wholeFileSideSchema = conflictSideSchema.extend({
  text: z.string().nullable(),
});
export const wholeFileConflictSchema = z
  .strictObject({
    head: headSchema,
    version: conflictVersionSchema,
    shape: wholeFileShapeSchema,
    base: z.string().nullable(),
    current: wholeFileSideSchema.nullable(),
    incoming: wholeFileSideSchema.nullable(),
    disk: wholeFileDiskSchema,
  })
  .nullable();
const conflictKeepSchema = z.enum(["current", "incoming"]);
export type ConflictFile = z.infer<typeof conflictFileSchema>;
export type ConflictSnapshot = z.infer<typeof conflictSnapshotSchema>;
export type ConflictSummary = z.infer<typeof conflictSummarySchema>[number];
export type ConflictKeep = z.infer<typeof conflictKeepSchema>;
export type WholeFileConflict = NonNullable<
  z.infer<typeof wholeFileConflictSchema>
>;
export type WholeFileSide = NonNullable<WholeFileConflict["current"]>;

export const entryIdSchema = z
  .string()
  .regex(/^[0-9a-f]{16}$/)
  .brand<"EntryId">();
const lineSideSchema = z.enum(["deletions", "additions"]);
const linePickSchema = z.strictObject({
  side: lineSideSchema,
  line: z.number().int().positive(),
});
export const replayKindSchema = z.enum(["cherryPick", "revert"]);
export const replayOfSchema = z.strictObject({
  kind: replayKindSchema,
  commit: oidSchema,
});
/** What Continue, Skip, and Abort carry. The core answers `staleView` once Git's rebase moved on. */
const rebaseOfSchema = z.strictObject({
  branch: localRefSchema,
  onto: oidSchema,
  origHead: oidSchema,
  step: oidSchema,
});
/** Pull (Rebase) names the upstream. A reviewed rebase names the branch and the commit the review showed. */
const rebaseOntoSchema = z.discriminatedUnion("kind", [
  z.strictObject({ kind: z.literal("upstream"), reference: remoteRefSchema }),
  z.strictObject({
    kind: z.literal("branch"),
    reference: refSchema,
    oid: oidSchema,
  }),
]);
const replayPredictionSchema = z.discriminatedUnion("kind", [
  z.strictObject({ kind: z.literal("clean"), tree: oidSchema }),
  z.strictObject({ kind: z.literal("conflict"), paths: z.array(z.string()) }),
  z.strictObject({ kind: z.literal("empty") }),
]);
export const replayReviewSchema = z.strictObject({
  root: rootSchema,
  kind: replayKindSchema,
  commit: oidSchema,
  subject: z.string(),
  destination: branchTipSchema,
  prediction: replayPredictionSchema,
});
const hunkPart = {
  path: z.string(),
  hunk: z.number().int().nonnegative(),
  shown: z.string(),
};
const linesPart = {
  path: z.string(),
  lines: z.array(linePickSchema),
  shown: z.string(),
};
const otherOperationSchema = z.discriminatedUnion("kind", [
  z.strictObject({
    kind: z.literal("resolveWhole"),
    path: z.string().max(4096),
    version: conflictVersionSchema,
    keep: conflictKeepSchema,
  }),
  z.strictObject({
    kind: z.literal("stageFiles"),
    entries: z.array(statusEntrySchema),
  }),
  z.strictObject({
    kind: z.literal("unstageFiles"),
    entries: z.array(statusEntrySchema),
  }),
  z.strictObject({
    kind: z.literal("commit"),
    message: z.string(),
    staged: stagedStampSchema,
  }),
  z.strictObject({
    kind: z.literal("amend"),
    message: z.string(),
    staged: stagedStampSchema,
  }),
  z.strictObject({ kind: z.literal("editMessage"), message: z.string() }),
  z.strictObject({
    kind: z.literal("discard"),
    entries: z.array(statusEntrySchema),
  }),
  z.strictObject({ kind: z.literal("stageHunk"), ...hunkPart }),
  z.strictObject({ kind: z.literal("unstageHunk"), ...hunkPart }),
  z.strictObject({ kind: z.literal("stageLines"), ...linesPart }),
  z.strictObject({ kind: z.literal("unstageLines"), ...linesPart }),
  z.strictObject({ kind: z.literal("discardHunk"), ...hunkPart }),
  z.strictObject({ kind: z.literal("discardLines"), ...linesPart }),
  z.strictObject({
    kind: z.literal("createBranch"),
    name: z.string(),
    at: startSchema,
  }),
  z.strictObject({
    kind: z.literal("renameBranch"),
    branch: branchTipSchema,
    to: z.string(),
  }),
  z.strictObject({ kind: z.literal("deleteBranch"), branch: branchTipSchema }),
  z.strictObject({ kind: z.literal("checkout"), target: startSchema }),
  z.strictObject({
    kind: z.literal("createTag"),
    name: z.string(),
    at: oidSchema,
    message: z.string().nullable(),
  }),
  z.strictObject({ kind: z.literal("deleteTag"), tag: tagTipSchema }),
  z.strictObject({
    kind: z.literal("stashPush"),
    message: z.string(),
    untracked: z.boolean(),
    paths: z.array(z.string()),
  }),
  z.strictObject({ kind: z.literal("stashApply"), stash: stashTipSchema }),
  z.strictObject({ kind: z.literal("stashPop"), stash: stashTipSchema }),
  z.strictObject({ kind: z.literal("stashDrop"), stash: stashTipSchema }),
  z.strictObject({ kind: z.literal("replay"), review: replayReviewSchema }),
  z.strictObject({
    kind: z.literal("finishReplay"),
    of: replayOfSchema,
    staged: stagedStampSchema,
    tree: oidSchema,
    message: z.string(),
  }),
  z.strictObject({
    kind: z.literal("rebase"),
    branch: localRefSchema,
    onto: rebaseOntoSchema,
  }),
  z.strictObject({
    kind: z.literal("continueRebase"),
    of: rebaseOfSchema,
    staged: stagedStampSchema,
    tree: oidSchema,
  }),
  z.strictObject({
    kind: z.literal("skipRebase"),
    of: rebaseOfSchema,
    staged: stagedStampSchema,
  }),
]);
const saveConflictDescriptor = z.strictObject({
  kind: z.literal("saveConflict"),
  path: z.string().max(4096),
  version: conflictVersionSchema,
});
export const operationSchema = z.discriminatedUnion("kind", [
  ...otherOperationSchema.options,
  saveConflictDescriptor.extend({ text: conflictTextSchema }),
]);
const recordedOperationSchema = z.union([
  otherOperationSchema,
  saveConflictDescriptor.transform((operation) => ({ ...operation, text: "" })),
]);
const expectSchema = z.strictObject({ head: headSchema });
export const appliedSchema = z.strictObject({
  id: entryIdSchema,
  root: rootSchema,
  operation: recordedOperationSchema,
});
export const branchMergedSchema = z.strictObject({
  head: z.boolean(),
  upstream: z
    .strictObject({ reference: refSchema, merged: z.boolean() })
    .nullable(),
});
export const undoHistorySchema = z.strictObject({
  undo: appliedSchema.nullable(),
  redo: appliedSchema.nullable(),
});
const staleReasonSchema = z.enum([
  "headMoved",
  "pathChanged",
  "pathNotChosen",
  "stagedChanged",
  "historyChanged",
  "branchChanged",
  "tagChanged",
  "stashChanged",
]);
const staleView = { kind: z.literal("staleView"), message: z.string() };
export const repositoryErrorSchema = z.union([
  z.discriminatedUnion("reason", [
    z.strictObject({
      ...staleView,
      reason: z.literal("pathNotChosen"),
      paths: z.array(z.string()).min(1),
    }),
    z.strictObject({
      ...staleView,
      reason: staleReasonSchema.exclude(["pathNotChosen"]),
    }),
  ]),
  z.object({
    ...staleView,
    reason: z
      .string()
      .refine((reason) => !staleReasonSchema.safeParse(reason).success)
      .transform(() => "unknown" as const),
  }),
  z.object({
    kind: z.enum([
      "missingPath",
      "notRepository",
      "bareRepository",
      "gitMissing",
      "gitFailed",
      "invalidRef",
      "invalidOid",
      "unchangedPath",
      "unsupportedPath",
      "unreadablePath",
      "timedOut",
      "lockHeld",
      "conflict",
      "raced",
    ]),
    message: z.string(),
  }),
  z.object({
    kind: z.enum([
      "hookFailed",
      "afterHookFailed",
      "missingIdentity",
      "replayStopped",
      "rebaseStopped",
    ]),
    message: z.string(),
    output: z.string(),
  }),
]);

export const newWorktreeSchema = z.strictObject({
  root: rootSchema,
  name: z.string().min(1),
  /** Git made the worktree, but its post-checkout hook failed or was stopped. */
  trouble: repositoryErrorSchema.nullable(),
});

export type RepositoryRoot = z.infer<typeof rootSchema>;
export type Oid = z.infer<typeof oidSchema>;
export type FullRef = z.infer<typeof refSchema>;
export type Head = z.infer<typeof headSchema>;
export type Branch = z.infer<typeof branchSchema>;
export type Tag = z.infer<typeof tagSchema>;
export type Stash = z.infer<typeof stashSchema>;
export type Worktree = z.infer<typeof worktreeSchema>;
export type Commit = z.infer<typeof commitSchema>;
export type Squash = z.infer<typeof squashSchema>;
export type RepositorySnapshot = z.infer<typeof snapshotSchema>;
export type RepositoryRefs = z.infer<typeof refsSchema>;
export type HistoryMatches = z.infer<typeof historyMatchesSchema>;
export type HistoryMatch = HistoryMatches["matches"][number];
export type ChangeStatus = z.infer<typeof changeStatusSchema>;
export type CommitDetail = z.infer<typeof detailSchema>;
export type ChangedFile = CommitDetail["files"][number];
export type FilePatch = z.infer<typeof filePatchSchema>;
export type FileRevision = z.infer<typeof fileHistorySchema>[number];
export type BlameRange = z.infer<typeof blameRangeSchema>;
export type LineStats = z.infer<typeof lineStatsSchema>[number];
export type SubmoduleState = z.infer<typeof submoduleStateSchema>;
export type IndexObject = z.infer<typeof indexObjectSchema>;
export type Conflict = z.infer<typeof conflictSchema>;
export type ReplayKind = z.infer<typeof replayKindSchema>;
export type ReplayOf = z.infer<typeof replayOfSchema>;
export type RebaseOf = z.infer<typeof rebaseOfSchema>;
export type ReplayPrediction = z.infer<typeof replayPredictionSchema>;
export type ReplayReview = z.infer<typeof replayReviewSchema>;
export type StatusEntry = z.infer<typeof statusEntrySchema>;
export type WorktreeStatus = z.infer<typeof worktreeStatusSchema>;
export type Side = z.infer<typeof sideSchema>;
export type PatchContext = "hunks" | "whole";
export type WorktreePatch = z.infer<typeof worktreePatchSchema>;
export type EntryId = z.infer<typeof entryIdSchema>;
export type LineSide = z.infer<typeof lineSideSchema>;
export type LinePick = z.infer<typeof linePickSchema>;
export type Operation = z.infer<typeof operationSchema>;
export type Expect = z.infer<typeof expectSchema>;
export type Applied = z.infer<typeof appliedSchema>;
export type UndoHistory = z.infer<typeof undoHistorySchema>;
export type BranchTip = z.infer<typeof branchTipSchema>;
export type Start = z.infer<typeof startSchema>;
export type WorktreeSource = z.infer<typeof worktreeSourceSchema>;
export type WorktreeReview = z.infer<typeof worktreeReviewSchema>;
export type NewWorktree = z.infer<typeof newWorktreeSchema>;
export type BranchMerged = z.infer<typeof branchMergedSchema>;
export type Problem =
  | z.infer<typeof repositoryErrorSchema>
  | { kind: "transport"; message: string };

export function problemFrom(error: unknown): Problem {
  const repositoryError = repositoryErrorSchema.safeParse(error);
  if (repositoryError.success) return repositoryError.data;
  return {
    kind: "transport",
    message:
      error instanceof Error
        ? error.message
        : "The repository reader is unavailable. Try again.",
  };
}
