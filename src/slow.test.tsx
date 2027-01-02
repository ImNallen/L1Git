// @vitest-environment happy-dom
import { act, useState } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { SLOW_MS, useSlow } from "./slow";

beforeEach(() => {
  vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
  vi.useFakeTimers({ toFake: ["setTimeout", "clearTimeout"] });
});
afterEach(() => {
  vi.useRealTimers();
  vi.unstubAllGlobals();
});

it("keeps an answer that was set before the delay ended but not yet drawn", async () => {
  let answer = () => {};
  function Waiting() {
    const [state, setState] = useState<"waiting" | "slow" | "answer">(
      "waiting",
    );
    useSlow(state === "waiting" ? state : null, setState, (): "slow" => "slow");
    answer = () => setState("answer");
    return state;
  }
  const container = document.createElement("div");
  const root = createRoot(container);
  await act(async () => root.render(<Waiting />));
  await act(async () => {
    answer();
    vi.advanceTimersByTime(SLOW_MS);
    expect(container.textContent, "the answer is not drawn yet").toBe(
      "waiting",
    );
  });
  expect(container.textContent).toBe("answer");
  await act(async () => root.unmount());
});
