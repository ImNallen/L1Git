import { z } from "zod";
import { branchRefSchema, divergence, overviewSchema } from "./overview";
import type { BranchStatus, Divergence } from "./overview";
import { oidSchema } from "./repository";
import { shortBranch } from "./refs";

const pushModeSchema = z.discriminatedUnion("kind", [
  z.strictObject({ kind: z.literal("fastForward") }),
  z.strictObject({
    kind: z.literal("lease"),
    expected: oidSchema,
    replaced: z.number().int().nonnegative(),
    dropped: z.array(z.strictObject({ oid: oidSchema, subject: z.string() })),
  }),
]);
export const pushIntentSchema = z.strictObject({
  purpose: z.enum(["upstream", "publish"]),
  branch: branchRefSchema,
  source: oidSchema,
  remote: z.string().min(1),
  destination: branchRefSchema,
  endpoint: z.string(),
  tracksEndpoint: z.boolean(),
  mode: pushModeSchema,
  fingerprint: z.string().regex(/^[0-9a-f]{40}$/),
});
const pushUnavailableSchema = z.enum([
  "detached",
  "unborn",
  "noUpstream",
  "localUpstream",
  "unsupportedConfiguration",
  "mirror",
  "multipleEndpoints",
  "unusableFetchMapping",
  "pullRequestHead",
]);
export const pushAvailabilitySchema = z.discriminatedUnion("kind", [
  z.strictObject({ kind: z.literal("ready"), intent: pushIntentSchema }),
  z.strictObject({
    kind: z.literal("unavailable"),
    reason: pushUnavailableSchema,
  }),
]);
export const publishChoiceSchema = z.strictObject({
  remote: z.string().min(1),
  destination: branchRefSchema,
});
export const publishOptionsSchema = z.discriminatedUnion("kind", [
  z.strictObject({
    kind: z.literal("available"),
    branch: branchRefSchema,
    source: oidSchema,
    remotes: z.array(
      z.strictObject({
        name: z.string().min(1),
        availability: z.discriminatedUnion("kind", [
          z.strictObject({ kind: z.literal("eligible"), endpoint: z.string() }),
          z.strictObject({
            kind: z.literal("unavailable"),
            reason: pushUnavailableSchema,
          }),
        ]),
      }),
    ),
  }),
  z.strictObject({
    kind: z.literal("unavailable"),
    reason: pushUnavailableSchema,
  }),
]);
export type PublishOptions = z.infer<typeof publishOptionsSchema>;
export type PublishChoice = z.infer<typeof publishChoiceSchema>;

export const addRemoteInputSchema = z.strictObject({
  name: z.string().min(1),
  url: z.string().min(1),
});
export const addRemoteReportSchema = z.strictObject({
  name: z.string().min(1),
  refresh: z.discriminatedUnion("kind", [
    z.strictObject({
      kind: z.literal("refreshed"),
      options: publishOptionsSchema,
    }),
    z.strictObject({ kind: z.literal("failed"), message: z.string() }),
  ]),
});
export type AddRemoteInput = z.infer<typeof addRemoteInputSchema>;
export type AddRemoteReport = z.infer<typeof addRemoteReportSchema>;

const trackingOutcomeSchema = z.discriminatedUnion("kind", [
  z.strictObject({ kind: z.literal("set") }),
  z.strictObject({ kind: z.literal("failed"), message: z.string() }),
  z.strictObject({ kind: z.literal("skippedChanged"), message: z.string() }),
]);
export const pushOutcomeSchema = z.discriminatedUnion("kind", [
  z.strictObject({
    kind: z.literal("published"),
    tracking: trackingOutcomeSchema,
  }),
  z.strictObject({ kind: z.literal("pushed") }),
  z.strictObject({ kind: z.literal("upToDate") }),
  z.strictObject({ kind: z.literal("stale") }),
  z.strictObject({ kind: z.literal("rejected"), message: z.string() }),
  z.strictObject({ kind: z.literal("failed"), message: z.string() }),
  z.strictObject({ kind: z.literal("uncertain"), message: z.string() }),
]);
export const pushReportSchema = z.strictObject({
  outcome: pushOutcomeSchema,
  refresh: z.discriminatedUnion("kind", [
    z.strictObject({
      kind: z.literal("refreshed"),
      overview: overviewSchema,
      availability: pushAvailabilitySchema,
    }),
    z.strictObject({ kind: z.literal("failed"), message: z.string() }),
  ]),
});
export type PushIntent = z.infer<typeof pushIntentSchema>;
export type LeaseIntent = PushIntent & {
  mode: Extract<PushIntent["mode"], { kind: "lease" }>;
};
export type PushAvailability = z.infer<typeof pushAvailabilitySchema>;
export type PushOutcome = z.infer<typeof pushOutcomeSchema>;
export type PushReport = z.infer<typeof pushReportSchema>;
export type PushPreparation =
  | PushAvailability
  | { kind: "loading" }
  | { kind: "failed"; message: string };
export type PushResult = {
  intent: PushIntent;
  outcome: PushOutcome;
  refreshProblem: string | null;
};

const unavailableText: Record<z.infer<typeof pushUnavailableSchema>, string> = {
  detached: "Check out a branch to push.",
  unborn: "Create a commit before pushing.",
  noUpstream:
    "This branch has no configured upstream. Publish it to an existing remote.",
  localUpstream:
    "This branch tracks a local branch. Choose a remote upstream with Git first.",
  unsupportedConfiguration:
    "This branch's upstream configuration is unsupported. Check its remote and merge branch in Git.",
  mirror: "Push is unavailable for a mirror remote.",
  multipleEndpoints: "Push requires exactly one effective push URL.",
  unusableFetchMapping:
    "This destination needs one unambiguous fetch mapping to a safe tracking ref and must not be excluded. Check the remote fetch refspecs in Git.",
  pullRequestHead:
    "This branch follows a pull request that takes no pushes from you, so its commits stay local.",
};

function pushDestination(intent: PushIntent): string {
  return `${intent.remote}/${shortBranch(intent.destination)}`;
}

function countsAgainstDestination(
  intent: PushIntent,
  branches: readonly BranchStatus[],
): Divergence | null {
  if (!intent.tracksEndpoint) return null;
  const branch = branches.find(
    (status) =>
      status.reference === intent.branch && status.oid === intent.source,
  );
  const counts = branch && divergence(branch.state);
  return counts?.upstream === `refs/remotes/${pushDestination(intent)}`
    ? counts
    : null;
}

function standing(intent: PushIntent, counts: Divergence): string {
  const branch = shortBranch(intent.branch);
  const target = pushDestination(intent);
  if (counts.behind === 0) return `${branch} is up to date with ${target}.`;
  return counts.ahead === 0
    ? `${branch} is ${counts.behind} behind ${target}. Pull first.`
    : `${branch} has diverged from ${target} (${counts.ahead} ahead, ${counts.behind} behind). Pull, then push again.`;
}

export function explainBehindRejection(
  result: PushResult,
  branches: readonly BranchStatus[],
): PushResult {
  // A lease names its own refusal: the remote moved since the fetch.
  if (result.outcome.kind !== "rejected" || result.intent.mode.kind === "lease")
    return result;
  const counts = countsAgainstDestination(result.intent, branches);
  if (!counts || counts.behind === 0) return result;
  return {
    ...result,
    outcome: { kind: "rejected", message: standing(result.intent, counts) },
  };
}

export function pushDisabledReason(
  preparation: PushPreparation | undefined,
): string | null {
  if (!preparation || preparation.kind === "loading")
    return "Checking the current branch's upstream…";
  switch (preparation.kind) {
    case "ready":
      return null;
    case "failed":
      return `Could not check the push destination. ${preparation.message}`;
    case "unavailable":
      return unavailableText[preparation.reason];
    default: {
      const exhaustive: never = preparation;
      return exhaustive;
    }
  }
}

export const pushSucceeded: Record<PushOutcome["kind"], boolean> = {
  published: true,
  pushed: true,
  upToDate: true,
  stale: false,
  rejected: false,
  failed: false,
  uncertain: false,
};

export function pushOutcomeText(
  outcome: PushOutcome,
  intent: PushIntent,
): string {
  const target = pushDestination(intent);
  switch (outcome.kind) {
    case "published":
      return `Published ${shortBranch(intent.branch)} to ${target}. ${outcome.tracking.kind === "set" ? "Upstream set." : outcome.tracking.message}`;
    case "pushed":
      return `${intent.mode.kind === "lease" ? "Force pushed" : "Pushed"} ${shortBranch(intent.branch)} to ${target}.`;
    case "upToDate":
      return `${target} is already up to date.`;
    case "stale":
      return "The branch or push destination changed. Review the current destination before pushing again.";
    case "rejected":
      return `Push rejected. ${outcome.message}`;
    case "failed":
      return `Push failed. ${outcome.message}`;
    case "uncertain":
      return `Push result uncertain. ${outcome.message}`;
    default: {
      const exhaustive: never = outcome;
      return exhaustive;
    }
  }
}

export type PushControl =
  | { kind: "ready"; intent: PushIntent; label: string; title: string }
  | { kind: "lease"; intent: LeaseIntent; label: string; title: string }
  | { kind: "publish"; label: string; title: string }
  | { kind: "disabled"; label: string; title: string };

export function pushControl(
  preparation: PushPreparation | undefined,
  busy: string | null,
  branches: readonly BranchStatus[],
): PushControl {
  if (
    !busy &&
    preparation?.kind === "unavailable" &&
    preparation.reason === "noUpstream"
  )
    return {
      kind: "publish",
      label: "Publish branch…",
      title:
        "Choose an existing remote and review this branch before publishing.",
    };
  const label =
    preparation?.kind !== "ready"
      ? "Push"
      : preparation.intent.mode.kind === "lease"
        ? "Force push (with lease)"
        : `Push to ${pushDestination(preparation.intent)}`;
  const reason = busy ?? pushDisabledReason(preparation);
  if (reason || preparation?.kind !== "ready")
    return {
      kind: "disabled",
      label,
      title: reason ?? "Check the current push destination.",
    };
  const counts = countsAgainstDestination(preparation.intent, branches);
  if (counts?.ahead === 0)
    return {
      kind: "disabled",
      label,
      title: `Nothing to push. ${standing(preparation.intent, counts)}`,
    };
  const { intent } = preparation;
  if (intent.mode.kind === "lease")
    return {
      kind: "lease",
      intent: { ...intent, mode: intent.mode },
      label,
      title: `Replace ${pushDestination(intent)} with the rewritten ${shortBranch(intent.branch)} (${intent.endpoint}). Review first.`,
    };
  return {
    kind: "ready",
    intent,
    label,
    title: `Push ${shortBranch(intent.branch)} to ${pushDestination(intent)} (${intent.endpoint}).`,
  };
}

const commits = (count: number) =>
  `${count.toLocaleString()} ${count === 1 ? "commit" : "commits"}`;

/** What a force push with lease replaces, for its confirmation. */
export function leaseConfirmation(intent: LeaseIntent) {
  const { replaced, dropped } = intent.mode;
  const local = shortBranch(intent.branch);
  const target = pushDestination(intent);
  const total = replaced + dropped.length;
  const which =
    replaced === total
      ? total === 1
        ? "It is"
        : `All ${total.toLocaleString()} are`
      : `${replaced.toLocaleString()} of them ${replaced === 1 ? "is" : "are"}`;
  const kept =
    replaced === 0
      ? `None of them is in ${local}.`
      : `${which} in ${local} as ${replaced === 1 ? "a rebased commit" : "rebased commits"}.`;
  return {
    title: `Force push ${local} to ${target}?`,
    replaces: `${target} has ${commits(total)} that ${local} does not. ${kept} Git refuses the push if someone pushed to ${target} since your last fetch. A push has no Undo.`,
    dropped:
      dropped.length === 0
        ? null
        : `The push removes ${commits(dropped.length)} from ${target} whose changes are not in ${local}:`,
  };
}
