import { describe, expect, it } from "vitest";
import { branchStatusSchema } from "./domain/overview";
import {
  explainBehindRejection,
  leaseConfirmation,
  pushAvailabilitySchema,
  pushControl,
  pushDisabledReason,
  pushIntentSchema,
  pushOutcomeText,
} from "./domain/push";

const intent = pushIntentSchema.parse({
  purpose: "upstream",
  branch: "refs/heads/local",
  source: "a".repeat(40),
  remote: "origin",
  destination: "refs/heads/published",
  endpoint: "Local or unrecognized remote",
  tracksEndpoint: true,
  mode: { kind: "fastForward" },
  fingerprint: "b".repeat(40),
});

const local = (state: unknown, oid: string = intent.source) => [
  branchStatusSchema.parse({
    reference: "refs/heads/local",
    name: "local",
    oid,
    role: "default",
    checkedOutAt: "/fixture/pin",
    state,
  }),
];
const tracking = "refs/remotes/origin/published";
const behind = local({
  kind: "behind",
  upstream: tracking,
  target: "c".repeat(40),
  behind: 2,
  blocker: null,
});
const diverged = local({
  kind: "diverged",
  upstream: tracking,
  ahead: 1,
  behind: 2,
});
const rejected = {
  intent,
  outcome: { kind: "rejected", message: "The remote rejected this push." },
  refreshProblem: null,
} as const;

describe("push controls", () => {
  it("displays the full configured destination and source branch before click", () => {
    expect(pushControl({ kind: "ready", intent }, null, [])).toEqual({
      kind: "ready",
      intent,
      label: "Push to origin/published",
      title: "Push local to origin/published (Local or unrecognized remote).",
    });
  });
  it("explains every unsupported configuration and loading failure", () => {
    for (const reason of [
      "detached",
      "unborn",
      "noUpstream",
      "localUpstream",
      "unsupportedConfiguration",
      "mirror",
      "multipleEndpoints",
    ]) {
      const availability = pushAvailabilitySchema.parse({
        kind: "unavailable",
        reason,
      });
      expect(pushControl(availability, null, []).kind).toBe(
        reason === "noUpstream" ? "publish" : "disabled",
      );
      expect(pushDisabledReason(availability)?.length).toBeGreaterThan(20);
    }
    expect(pushDisabledReason(undefined)).toContain("Checking");
    expect(
      pushDisabledReason({ kind: "failed", message: "Refresh needed" }),
    ).toContain("Refresh needed");
  });
  it("distinguishes accepted publication from uncertain and stale outcomes", () => {
    expect(pushOutcomeText({ kind: "pushed" }, intent)).toBe(
      "Pushed local to origin/published.",
    );
    expect(pushOutcomeText({ kind: "upToDate" }, intent)).toContain(
      "already up to date",
    );
    expect(pushOutcomeText({ kind: "stale" }, intent)).toContain(
      "Review the current destination",
    );
    expect(
      pushOutcomeText(
        { kind: "uncertain", message: "Check the remote." },
        intent,
      ),
    ).toBe("Push result uncertain. Check the remote.");
  });
});

describe("push readiness", () => {
  const ready = { kind: "ready", intent } as const;
  it("disables Push with nothing to push and names a behind branch", () => {
    expect(pushControl(ready, null, behind)).toEqual({
      kind: "disabled",
      label: "Push to origin/published",
      title: "Nothing to push. local is 2 behind origin/published. Pull first.",
    });
    expect(
      pushControl(ready, null, local({ kind: "upToDate", upstream: tracking })),
    ).toEqual({
      kind: "disabled",
      label: "Push to origin/published",
      title: "Nothing to push. local is up to date with origin/published.",
    });
  });
  it("keeps Push enabled when there are commits to push", () => {
    expect(
      pushControl(
        ready,
        null,
        local({ kind: "ahead", upstream: tracking, ahead: 1 }),
      ).kind,
    ).toBe("ready");
    expect(pushControl(ready, null, diverged).kind).toBe("ready");
  });
  it("ignores counts that are not against the push destination", () => {
    const elsewhere = local({
      kind: "behind",
      upstream: "refs/remotes/fork/published",
      target: "c".repeat(40),
      behind: 2,
      blocker: null,
    });
    expect(pushControl(ready, null, elsewhere).kind).toBe("ready");
    const moved = local(
      { kind: "upToDate", upstream: tracking },
      "d".repeat(40),
    );
    expect(pushControl(ready, null, moved).kind).toBe("ready");
    expect(pushControl(ready, null, local({ kind: "untracked" })).kind).toBe(
      "ready",
    );
  });
  it("keeps Push enabled when the push URL is a different repository than the fetch URL", () => {
    const separate = pushIntentSchema.parse({
      ...intent,
      tracksEndpoint: false,
    });
    expect(
      pushControl({ kind: "ready", intent: separate }, null, behind).kind,
    ).toBe("ready");
    const result = explainBehindRejection(
      { ...rejected, intent: separate },
      diverged,
    );
    expect(pushOutcomeText(result.outcome, result.intent)).toBe(
      "Push rejected. The remote rejected this push.",
    );
  });
  it("names a diverged or behind branch in the rejection", () => {
    const text = (branches: typeof behind) => {
      const result = explainBehindRejection(rejected, branches);
      return pushOutcomeText(result.outcome, result.intent);
    };
    expect(text(diverged)).toBe(
      "Push rejected. local has diverged from origin/published (1 ahead, 2 behind). Pull, then push again.",
    );
    expect(text(behind)).toBe(
      "Push rejected. local is 2 behind origin/published. Pull first.",
    );
    expect(text(local({ kind: "ahead", upstream: tracking, ahead: 1 }))).toBe(
      "Push rejected. The remote rejected this push.",
    );
  });
});

describe("force push with lease", () => {
  const lease = (replaced: number, dropped: number) =>
    pushIntentSchema.parse({
      ...intent,
      mode: {
        kind: "lease",
        expected: "c".repeat(40),
        replaced,
        dropped: Array.from({ length: dropped }, (_, index) => ({
          oid: String(index + 1).repeat(40),
          subject: `Dropped ${index + 1}`,
        })),
      },
    });
  const control = (leased: ReturnType<typeof lease>) => {
    const found = pushControl(
      { kind: "ready", intent: leased },
      null,
      diverged,
    );
    if (found.kind !== "lease") throw new Error(`Got ${found.kind}.`);
    return found;
  };

  it("names a force push and keeps the stale-info refusal", () => {
    const leased = lease(2, 0);
    expect(control(leased).label).toBe("Force push (with lease)");
    const result = explainBehindRejection(
      {
        intent: leased,
        outcome: { kind: "rejected", message: "The remote branch moved." },
        refreshProblem: null,
      },
      diverged,
    );
    expect(pushOutcomeText(result.outcome, result.intent)).toBe(
      "Push rejected. The remote branch moved.",
    );
    expect(pushOutcomeText({ kind: "pushed" }, leased)).toBe(
      "Force pushed local to origin/published.",
    );
  });

  it("says what the push replaces and what it removes", () => {
    const words = (replaced: number, dropped: number) =>
      leaseConfirmation(control(lease(replaced, dropped)).intent);
    expect(words(2, 0)).toEqual({
      title: "Force push local to origin/published?",
      replaces:
        "origin/published has 2 commits that local does not. All 2 are in local as rebased commits. Git refuses the push if someone pushed to origin/published since your last fetch. A push has no Undo.",
      dropped: null,
    });
    expect(words(1, 0).replaces).toContain(
      "has 1 commit that local does not. It is in local as a rebased commit.",
    );
    expect(words(1, 2).replaces).toContain(
      "has 3 commits that local does not. 1 of them is in local as a rebased commit.",
    );
    expect(words(0, 1)).toMatchObject({
      replaces: expect.stringContaining("None of them is in local."),
      dropped:
        "The push removes 1 commit from origin/published whose changes are not in local:",
    });
  });
});
