// @vitest-environment happy-dom
import { act } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { CopyButton } from "./CopyButton";

let container: HTMLDivElement;
let root: ReturnType<typeof createRoot>;

beforeEach(async () => {
  vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
  container = document.createElement("div");
  document.body.append(container);
  root = createRoot(container);
  await act(async () =>
    root.render(<CopyButton text="feature/icons" what="branch" />),
  );
});

afterEach(async () => {
  await act(async () => root.unmount());
  container.remove();
  vi.useRealTimers();
  vi.unstubAllGlobals();
});

function button() {
  const found = container.querySelector("button");
  if (!found) throw new Error("Missing copy button");
  return found;
}
const status = () => container.querySelector('[role="status"]')?.textContent;

it("says it copied, then offers to copy again", async () => {
  const writeText = vi.fn(async () => {});
  vi.stubGlobal("navigator", { clipboard: { writeText } });
  vi.useFakeTimers();
  expect(button().title).toBe("Copy feature/icons");
  await act(async () => button().click());
  expect(writeText).toHaveBeenCalledWith("feature/icons");
  expect(button().getAttribute("aria-label")).toBe("Copy branch feature/icons");
  expect(button().title).toBe("Copied");
  expect(status()).toBe("Copied branch");
  await act(async () => vi.advanceTimersByTime(1500));
  expect(button().title).toBe("Copy feature/icons");
  expect(status()).toBe("");
});

it("says when it could not copy", async () => {
  vi.stubGlobal("navigator", {
    clipboard: { writeText: vi.fn(async () => Promise.reject(new Error())) },
  });
  await act(async () => button().click());
  expect(button().title).toBe("Could not copy");
  expect(status()).toBe("Could not copy");
});
