// @vitest-environment happy-dom
import { expect, it } from "vitest";
import { get, installHarness, mountApp, toolbarItem } from "./test/appHarness";
import type { Harness } from "./test/appHarness";
import { PIN } from "./test/fixtures";
import { pushReportSchema } from "./domain/push";

installHarness();

const busy = () =>
  ["Fetch", "Pull", "Push"].filter(
    (name) => get("button", name).getAttribute("aria-busy") === "true",
  );

async function whileHeld(
  app: Harness,
  op: string,
  menu: string,
  item: string,
): Promise<string[]> {
  const held = app.bridge.hold(op, PIN);
  await app.click(await toolbarItem(app, menu, item));
  await held.arrived;
  await app.settle();
  const shown = busy();
  held.release();
  await app.settle();
  return shown;
}

it("marks only the toolbar button whose job is running as busy", async () => {
  const app = await mountApp();
  app.bridge.respond("push", () =>
    pushReportSchema.parse({
      outcome: { kind: "rejected", message: "The remote said no." },
      refresh: { kind: "failed", message: "Not refreshed." },
    }),
  );
  expect(busy()).toEqual([]);
  expect(await whileHeld(app, "overview", "Fetch", "Fetch")).toEqual(["Fetch"]);
  expect(busy()).toEqual([]);
  expect(
    await whileHeld(app, "overview", "Pull", "Pull (Fast-forward only)"),
  ).toEqual(["Pull"]);
  expect(busy()).toEqual([]);
  expect(await whileHeld(app, "push", "Push", "Push to origin/main")).toEqual([
    "Push",
  ]);
  expect(busy()).toEqual([]);
});
