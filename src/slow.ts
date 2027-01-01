import { useEffect, useEffectEvent } from "react";
import type { Dispatch, SetStateAction } from "react";

export const SLOW_MS = 350;

/**
 * The timer can fire after an answer was set but before React commits it, so
 * it replaces only the very state it waited on.
 */
export function useSlow<S, W extends S>(
  waiting: W | null,
  setState: Dispatch<SetStateAction<S>>,
  slow: (waiting: W) => NoInfer<S>,
) {
  const turnSlow = useEffectEvent((waiting: W) => {
    const next = slow(waiting);
    setState((shown) => (shown === waiting ? next : shown));
  });
  useEffect(() => {
    if (waiting === null) return;
    const timer = setTimeout(() => turnSlow(waiting), SLOW_MS);
    return () => clearTimeout(timer);
  }, [waiting]);
}
