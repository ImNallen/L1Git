import { loginOn } from "./domain/host";
import type { HostProblem, HostStatus } from "./domain/host";
import type { PullRequestList } from "./domain/pullRequest";
import { repositoryKey } from "./domain/repository";
import type { GitHubRepository } from "./domain/repository";
import type { HostClient } from "./host";

type HostReader = Pick<HostClient, "read" | "subscribe" | "ask">;
type Answered<T> =
  | { ok: true; reply: { data: T } }
  | { ok: false; problem: HostProblem };

/** The last value stays while a read runs and after one fails. */
export type Read<T> = {
  value: T | null;
  /** When `value` was answered, in milliseconds. */
  at: number | null;
  /** The `stamp` taken when the read that answered `value` was asked. */
  askedAt: number | null;
  reading: boolean;
  problem: HostProblem | null;
};
export const unread: Read<never> = {
  value: null,
  at: null,
  askedAt: null,
  reading: false,
  problem: null,
};

let stamped = 0;
/** Milliseconds that never repeat, so of two stamps the later one was taken
 * later. A read asked after a write's answer has the greater stamp. */
export const stamp = () => (stamped = Math.max(Date.now(), stamped + 1));

/**
 * Names the sign-ins to every GitHub at once. Two never share a name, so a
 * read that starts and ends under one name was answered for the account it
 * asked as. Only the same account signing in twice within a second keeps its
 * name. Null while no GitHub is signed in to.
 */
export function signIn(status: HostStatus | null): string | null {
  const names = (status?.hosts ?? []).flatMap(({ host, github }) =>
    github.kind === "connected"
      ? [`${host} ${github.login} ${github.connectedAt}`]
      : [],
  );
  return names.length === 0 ? null : names.join("\n");
}

function createReads<Request extends { repository: GitHubRepository }, T>(
  host: HostReader,
  keyOf: (request: Request) => string,
  ask: (request: Request) => Promise<Answered<T>>,
  hear: (problem: HostProblem | null, name: string) => void,
) {
  const listeners = new Set<() => void>();
  const hold = (
    name: string | null,
    running = new Map<string, Promise<void>>(),
    reads: ReadonlyMap<string, Read<T>> = new Map(),
  ) => ({
    name,
    running,
    reads,
    look: (request: Request): Read<T> => reads.get(keyOf(request)) ?? unread,
  });
  let held = hold(null);

  /** Derived on every access, so nothing read under another sign-in can show. */
  function current() {
    const name = signIn(host.read().status);
    if (held.name !== name) held = hold(name);
    return held;
  }

  function put(key: string, read: Read<T>) {
    const { name, running, reads } = held;
    held = hold(name, running, new Map(reads).set(key, read));
    listeners.forEach((listener) => listener());
  }

  function refresh(request: Request): Promise<void> {
    const { name, running, look } = current();
    const status = host.read().status;
    if (name === null || loginOn(status, request.repository.host) === null)
      return Promise.resolve();
    const key = keyOf(request);
    const already = running.get(key);
    if (already) return already;
    const last = look(request);
    const askedAt = stamp();
    const read = ask(request).then((answer) => {
      running.delete(key);
      if (current().running !== running) return;
      hear(answer.ok ? null : answer.problem, name);
      put(
        key,
        answer.ok
          ? {
              value: answer.reply.data,
              at: Date.now(),
              askedAt,
              reading: false,
              problem: null,
            }
          : { ...last, problem: answer.problem },
      );
    });
    running.set(key, read);
    put(key, { ...last, reading: true });
    return read;
  }

  return {
    /** Changes identity whenever any answer it gives does. */
    read: () => current().look,
    refresh,
    subscribe(listener: () => void) {
      const heard = () => listener();
      listeners.add(heard);
      const stop = host.subscribe(heard);
      return () => {
        listeners.delete(heard);
        stop();
      };
    },
  };
}

export function createPullRequests(host: HostReader) {
  let met: { problem: HostProblem; name: string } | null = null;
  const hear = (problem: HostProblem | null, name: string) => {
    if (problem?.kind === "keychain" || problem?.kind === "rateLimited")
      met = { problem, name };
    // Any other answer got past the keychain, and only a success past a limit.
    else if (problem === null || met?.problem.kind === "keychain") met = null;
  };
  return {
    /** What keeps every read back, whichever read met it, until one gets past. */
    met: () =>
      (met?.name === signIn(host.read().status) ? met : null)?.problem ?? null,
    lists: createReads(
      host,
      (of: { repository: GitHubRepository; list: PullRequestList }) =>
        `${repositoryKey(of.repository)} ${of.list}`,
      (of) => host.ask({ op: "pullRequests", ...of }),
      hear,
    ),
    details: createReads(
      host,
      (of: { repository: GitHubRepository; number: number }) =>
        `${repositoryKey(of.repository)} ${of.number}`,
      (of) => host.ask({ op: "pullRequest", ...of }),
      hear,
    ),
  };
}
