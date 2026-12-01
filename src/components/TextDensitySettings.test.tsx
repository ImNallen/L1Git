// @vitest-environment happy-dom
import { act, StrictMode } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { useAppearance } from "../appearance";
import { DEFAULT_THEME_SETTINGS } from "../themes/catalog";
import {
  restoreTextDensity,
  useTextDensity,
  type InstalledFont,
} from "../textDensity";
import { AppearanceSettings } from "./AppearanceSettings";

const FONTS: InstalledFont[] = [
  { family: "Atkinson Hyperlegible Next", monospaced: false },
  { family: "Fira Code", monospaced: true },
  { family: "Geist", monospaced: false },
  { family: "JetBrains Mono", monospaced: true },
];
const loadFonts = () => Promise.resolve(FONTS);

let container: HTMLDivElement;
let root: ReturnType<typeof createRoot>;

function View() {
  return (
    <AppearanceSettings
      appearance={useAppearance(DEFAULT_THEME_SETTINGS)}
      text={useTextDensity(restoreTextDensity(localStorage), loadFonts)}
    />
  );
}

async function mount() {
  container = document.createElement("div");
  document.body.append(container);
  root = createRoot(container);
  await act(async () =>
    root.render(
      <StrictMode>
        <View />
      </StrictMode>,
    ),
  );
}

async function remount() {
  await act(async () => root.unmount());
  container.remove();
  document.documentElement.removeAttribute("style");
  await mount();
}

beforeEach(async () => {
  vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
  localStorage.clear();
  await mount();
});

afterEach(async () => {
  await act(async () => root.unmount());
  container.remove();
  document.documentElement.removeAttribute("style");
  vi.unstubAllGlobals();
});

const rootProperty = (name: string) =>
  document.documentElement.style.getPropertyValue(name);

function radio(name: string, value: string) {
  const found = container.querySelector<HTMLInputElement>(
    `input[name="${name}"][value="${value}"]`,
  );
  if (!found) throw new Error(`Missing ${name} ${value}`);
  return found;
}

function button(label: string) {
  const found = [...container.querySelectorAll("button")].find(
    (item) =>
      item.getAttribute("aria-label") === label ||
      item.textContent?.trim() === label,
  );
  if (!found) throw new Error(`Missing ${label}`);
  return found;
}

const trigger = (role: "interface" | "code") => {
  const found = container.querySelector<HTMLButtonElement>(
    `[aria-labelledby^="${role}-font-label"]`,
  );
  if (!found) throw new Error(`Missing ${role} font picker`);
  return found;
};

const options = () =>
  [...container.querySelectorAll('[role="option"]')].map(
    (option) => option.querySelector(".font-picker-name")?.textContent,
  );

const option = (name: string) => {
  const found = [...container.querySelectorAll('[role="option"]')].find(
    (item) => item.querySelector(".font-picker-name")?.textContent === name,
  );
  if (!found) throw new Error(`Missing option ${name}. Shown: ${options()}`);
  return found;
};

const searchFonts = () => {
  const found = container.querySelector<HTMLInputElement>(
    'input[aria-label="Search fonts"]',
  );
  if (!found) throw new Error("Missing font search");
  return found;
};

async function type(input: HTMLInputElement, value: string) {
  await act(async () => {
    Object.getOwnPropertyDescriptor(
      HTMLInputElement.prototype,
      "value",
    )?.set?.call(input, value);
    input.dispatchEvent(new Event("input", { bubbles: true }));
  });
}

const press = (target: Element, key: string) =>
  act(async () => {
    target.dispatchEvent(
      new KeyboardEvent("keydown", { key, bubbles: true, cancelable: true }),
    );
  });

async function openPicker(role: "interface" | "code") {
  await act(async () => trigger(role).click());
  await act(async () => {});
}

it("starts at the defaults with no restore buttons", () => {
  expect(trigger("interface").textContent).toBe("Inter");
  expect(trigger("code").textContent).toBe("IBM Plex Mono");
  expect(radio("text-size", "13").checked).toBe(true);
  expect(radio("density", "default").checked).toBe(true);
  expect(container.querySelector(".settings-reset-small")).toBeNull();
  expect(rootProperty("--row-branch")).toBe("30px");
});

it("keeps a chosen density, text size and font across a remount", async () => {
  await act(async () => radio("density", "compact").click());
  await act(async () => radio("text-size", "15").click());
  await openPicker("interface");
  await act(async () => (option("Geist") as HTMLElement).click());

  expect(radio("density", "compact").checked).toBe(true);
  expect(rootProperty("--row-branch")).toBe("26px");
  expect(trigger("interface").textContent).toBe("Geist");
  expect(rootProperty("--font-ui")).toBe(
    '"Geist", "InterVariable", Inter, sans-serif',
  );

  await remount();
  expect(radio("density", "compact").checked).toBe(true);
  expect(radio("text-size", "15").checked).toBe(true);
  expect(trigger("interface").textContent).toBe("Geist");
  expect(rootProperty("--font-ui")).toBe(
    '"Geist", "InterVariable", Inter, sans-serif',
  );
  expect(rootProperty("--row-commit")).toBe("32px");
});

it("restores each changed row to its default", async () => {
  await act(async () => radio("text-size", "14").click());
  await openPicker("code");
  await act(async () => (option("Fira Code") as HTMLElement).click());

  await act(async () => button("Restore Text size default").click());
  expect(radio("text-size", "13").checked).toBe(true);
  await act(async () => button("Restore Code font default").click());
  expect(trigger("code").textContent).toBe("IBM Plex Mono");
  expect(container.querySelector(".settings-reset-small")).toBeNull();
  await remount();
  expect(radio("text-size", "13").checked).toBe(true);
  expect(trigger("code").textContent).toBe("IBM Plex Mono");
});

it("lists built-in fonts first, only fixed-width ones for code, and filters by search", async () => {
  await openPicker("code");
  expect(options()).toEqual([
    "IBM Plex Mono",
    "System monospace",
    "Fira Code",
    "JetBrains Mono",
  ]);
  expect(option("IBM Plex Mono").getAttribute("aria-selected")).toBe("true");
  await type(searchFonts(), "jet");
  expect(options()).toEqual(["JetBrains Mono"]);
  await type(searchFonts(), "nothing");
  expect(container.querySelector(".font-picker-list")?.textContent).toContain(
    "No fonts match “nothing”.",
  );
});

it("previews a hovered font and reverts it on Escape", async () => {
  await openPicker("interface");
  await act(async () => {
    option("Atkinson Hyperlegible Next").dispatchEvent(
      new MouseEvent("mousemove", { bubbles: true }),
    );
  });
  expect(rootProperty("--font-ui")).toBe(
    '"Atkinson Hyperlegible Next", "InterVariable", Inter, sans-serif',
  );
  await press(searchFonts(), "Escape");
  expect(container.querySelector('[role="listbox"]')).toBeNull();
  expect(rootProperty("--font-ui")).toBe('"InterVariable", Inter, sans-serif');
  expect(document.activeElement).toBe(trigger("interface"));
  expect(trigger("interface").textContent).toBe("Inter");
});

it("chooses with the arrow keys and Enter", async () => {
  await openPicker("interface");
  await press(searchFonts(), "ArrowDown");
  expect(rootProperty("--font-ui")).toBe(
    "system-ui, -apple-system, sans-serif",
  );
  await press(searchFonts(), "Enter");
  expect(trigger("interface").textContent).toBe("System font");
  expect(document.activeElement).toBe(trigger("interface"));
});

it("chooses the first match when a search replaces another", async () => {
  await openPicker("code");
  await type(searchFonts(), "fira");
  await type(searchFonts(), "jet");
  expect(rootProperty("--mono")).toBe(
    '"JetBrains Mono", "IBM Plex Mono", monospace',
  );
  await press(searchFonts(), "Enter");
  expect(trigger("code").textContent).toBe("JetBrains Mono");
});

it("warns when the chosen font is not installed, and keeps the choice", async () => {
  localStorage.setItem(
    "l1git.textDensity",
    JSON.stringify({
      codeFont: { kind: "installed", family: "Berkeley Mono" },
    }),
  );
  await remount();
  await act(async () => {});
  expect(trigger("code").querySelector("s")?.textContent).toBe("Berkeley Mono");
  expect(container.querySelector(".settings-warning")?.textContent).toBe(
    "Berkeley Mono is not installed, so L1 Git uses IBM Plex Mono for now.",
  );
  expect(rootProperty("--mono")).toBe(
    '"Berkeley Mono", "IBM Plex Mono", monospace',
  );
  expect(JSON.parse(localStorage.getItem("l1git.textDensity")!)).toEqual({
    codeFont: { kind: "installed", family: "Berkeley Mono" },
  });
});
