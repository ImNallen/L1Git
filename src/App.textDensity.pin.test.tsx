// @vitest-environment happy-dom
import { expect, it } from "vitest";
import { get, installHarness, mountApp, query } from "./test/appHarness";

installHarness();

const radio = (name: string, value: string) =>
  document.querySelector<HTMLInputElement>(
    `input[name="${name}"][value="${value}"]`,
  );

const rowHeights = () => ({
  branch: document.documentElement.style.getPropertyValue("--row-branch"),
  history: document
    .querySelector<HTMLElement>(".history-table")
    ?.style.getPropertyValue("--history-row-height"),
  graph: document.querySelector(".graph-cell")?.getAttribute("height"),
});

it("density sets the sidebar and history rows, and Restore defaults puts back text and density", async () => {
  const app = await mountApp({
    stored: {
      "l1git.textDensity": JSON.stringify({
        interfaceFont: { kind: "system" },
        textSize: 14,
        density: "compact",
      }),
    },
  });
  expect(rowHeights()).toEqual({
    branch: "26px",
    history: "32px",
    graph: "32",
  });

  await app.click(get("button", "Settings"));
  await app.click(get("button", "Appearance"));
  const restore = get("button", "Restore defaults");
  expect(restore).toHaveProperty("disabled", false);
  await app.click(restore);

  expect(restore).toHaveProperty("disabled", true);
  expect(radio("text-size", "13")).toHaveProperty("checked", true);
  expect(radio("density", "default")).toHaveProperty("checked", true);
  expect(get("button", /^Interface font/).textContent).toBe("Inter");
  expect(query("button", "Restore Text size default")).toBeNull();
  expect(rowHeights()).toEqual({
    branch: "30px",
    history: "38.09375px",
    graph: "38.09375",
  });

  await app.click(radio("density", "comfortable")!);
  expect(rowHeights()).toEqual({
    branch: "34px",
    history: "44px",
    graph: "44",
  });
  expect(restore).toHaveProperty("disabled", false);
});
