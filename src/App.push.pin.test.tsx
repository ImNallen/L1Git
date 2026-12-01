// @vitest-environment happy-dom
import { expect, it } from "vitest";
import {
  dialogs,
  get,
  installHarness,
  mountApp,
  toolbarItem,
} from "./test/appHarness";
import { C3, C5, PIN, pinOverview, readyPush } from "./test/fixtures";
import { pushAvailabilitySchema, pushReportSchema } from "./domain/push";
import { overviewSchema } from "./domain/overview";

installHarness();

function mainBehind() {
  const overview = pinOverview();
  return overviewSchema.parse({
    ...overview,
    branches: overview.branches.map((branch) =>
      branch.name === "main"
        ? {
            ...branch,
            state: {
              kind: "behind",
              upstream: "refs/remotes/origin/main",
              target: "e".repeat(40),
              behind: 2,
              blocker: null,
            },
          }
        : branch,
    ),
  });
}

it("disables Push on a behind branch and says why in the menu", async () => {
  const app = await mountApp({
    world: (world) => world.overviews.set(PIN, mainBehind()),
  });
  const item = await toolbarItem(app, "Push", "Push to origin/main");
  expect(item.getAttribute("aria-disabled")).toBe("true");
  expect(item.title).toBe(
    "Nothing to push. main is 2 behind origin/main. Pull first.",
  );
  await app.click(item);
  expect(app.bridge.count("push")).toBe(0);
});

it("a rejected push names the diverged branch", async () => {
  const app = await mountApp();
  app.bridge.respond("push", () =>
    pushReportSchema.parse({
      outcome: { kind: "rejected", message: "The remote said no." },
      refresh: { kind: "failed", message: "Not refreshed." },
    }),
  );
  await app.click(await toolbarItem(app, "Push", "Push to origin/main"));
  expect(get("alert", /Push rejected/).textContent).toContain(
    "Push rejected. main has diverged from origin/main (1 ahead, 1 behind). Pull, then push again.",
  );
});

function rewritten() {
  const ready = readyPush();
  if (ready.kind !== "ready") throw new Error("The fixture push is not ready.");
  return pushAvailabilitySchema.parse({
    kind: "ready",
    intent: {
      ...ready.intent,
      mode: {
        kind: "lease",
        expected: C3,
        replaced: 2,
        dropped: [{ oid: C5, subject: "Keep the retry loop" }],
      },
    },
  });
}

it("confirms a force push with lease and lists the commits it removes before pushing", async () => {
  const app = await mountApp({
    world: (world) => world.pushes.set(PIN, rewritten()),
  });
  const sent: unknown[] = [];
  app.bridge.respond("push", (request) => {
    sent.push(request);
    return pushReportSchema.parse({
      outcome: { kind: "pushed" },
      refresh: { kind: "failed", message: "Not refreshed." },
    });
  });
  await app.click(await toolbarItem(app, "Push", "Force push (with lease)"));
  expect(app.bridge.count("push")).toBe(0);
  const dialog = get("dialog", "Force push main to origin/main?");
  expect(dialog.textContent).toContain(
    "origin/main has 3 commits that main does not. 2 of them are in main as rebased commits.",
  );
  expect(get("note", undefined, dialog).textContent).toBe(
    "The push removes 1 commit from origin/main whose changes are not in main:",
  );
  expect(
    dialog.querySelector('[aria-label="Commits the push removes"]')
      ?.textContent,
  ).toBe(`${C5.slice(0, 7)} Keep the retry loop`);

  await app.click(get("button", "Force push", dialog));
  expect(sent).toEqual([
    expect.objectContaining({
      op: "push",
      intent: expect.objectContaining({
        mode: expect.objectContaining({ kind: "lease", expected: C3 }),
      }),
    }),
  ]);
  expect(dialogs()).toEqual([]);
  expect(get("status", /Force pushed main to origin\/main/)).toBeTruthy();
});

it("cancelling the force push confirmation pushes nothing", async () => {
  const app = await mountApp({
    world: (world) => world.pushes.set(PIN, rewritten()),
  });
  await app.click(await toolbarItem(app, "Push", "Force push (with lease)"));
  await app.click(get("button", "Cancel"));
  expect(dialogs()).toEqual([]);
  expect(app.bridge.count("push")).toBe(0);
});
