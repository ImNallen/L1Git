import { useEffect, useRef, useState } from "react";
import { problemFrom } from "./domain/repository";
import type { Problem } from "./domain/repository";
import { useSlow } from "./slow";

export type Read<T> =
  | { kind: "loading" }
  | { kind: "slow" }
  | { kind: "ready"; value: T }
  | { kind: "error"; error: Problem };

type State<T> = { key: string } & Read<T>;

/**
 * Reads again whenever `key` changes and shows only the latest key's answer.
 * `read` must depend only on what `key` names.
 */
export function useRead<T>(
  key: string | null,
  read: (signal: AbortSignal) => Promise<T>,
): [Read<T>, () => void] {
  const reader = useRef(read);
  reader.current = read;
  const [attempt, setAttempt] = useState(0);
  const [state, setState] = useState<State<T> | null>(null);
  useSlow(
    state?.kind === "loading" ? state : null,
    setState,
    ({ key }): State<T> => ({ key, kind: "slow" }),
  );
  useEffect(() => {
    if (key === null) return;
    const unwanted = new AbortController();
    const { signal } = unwanted;
    setState({ key, kind: "loading" });
    reader.current(signal).then(
      (value) => !signal.aborted && setState({ key, kind: "ready", value }),
      (error: unknown) =>
        !signal.aborted &&
        setState({ key, kind: "error", error: problemFrom(error) }),
    );
    return () => unwanted.abort();
  }, [key, attempt]);
  return [
    state !== null && state.key === key ? state : { kind: "loading" },
    () => setAttempt((attempt) => attempt + 1),
  ];
}
