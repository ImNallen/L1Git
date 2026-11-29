import { useEffect, useState, useSyncExternalStore } from "react";
import {
  hostErrorSchema,
  hostOf,
  hostResponseSchema,
  hostRoute,
} from "./domain/host";
import type {
  GhProbe,
  GitHubHost,
  HostAdd,
  HostCheck,
  HostCommand,
  HostDrafts,
  HostOpenPull,
  HostProblem,
  HostRead,
  HostRequest,
  HostResponse,
  HostSendAgain,
  HostStatus,
  HostWrite,
  Opened,
  Wrote,
} from "./domain/host";
import { Unsent, send } from "./transport";

type Op = HostCommand["op"];
type Busy = Exclude<Op, "status" | "devicePoll">;
/** What a sign-in screen shows for one GitHub while L1 Git asks it. */
export type HostLocal = {
  probe: GhProbe | null;
  busy: Busy | null;
  problem: string | null;
};
type HostView = {
  status: HostStatus | null;
  /** By host name. A host with none is idle. */
  local: ReadonlyMap<string, HostLocal>;
  /** Why the status itself could not be read. */
  problem: string | null;
};
type HostTransport = (request: HostRequest) => Promise<unknown>;
type Reply<R extends HostRequest> = Extract<HostResponse, { op: R["op"] }>;
type Exchanged<R extends HostRequest> =
  | { ok: true; reply: Reply<R> }
  | { ok: false; problem: HostProblem };

const idle: HostLocal = { probe: null, busy: null, problem: null };

function answers<R extends HostRequest>(
  request: R,
  response: HostResponse,
): response is Reply<R> {
  return response.op === request.op;
}

const transportProblem = (error: unknown) =>
  error instanceof Error
    ? error.message
    : typeof error === "string"
      ? error
      : "L1 Git could not reach its GitHub connection. Try again.";

const unreachableRetryMs = 5_000;

const unheard =
  "L1 Git sent this to its GitHub connection and did not hear back, so GitHub may or may not have done it.";

const unheardOpening =
  "L1 Git sent this to its GitHub connection and did not hear back, so the pull request may already be open. L1 Git looks for it on GitHub before it sends anything again.";

/** Rust answers a request for a host that is gone before it sends anything. */
const neverSent = (problem: HostProblem) =>
  (problem.kind === "transport" && problem.unsent === true) ||
  problem.kind === "unknownHost";

export function createHostClient(transport: HostTransport) {
  let view: HostView = { status: null, local: new Map(), problem: null };
  const running = new Map<string, Promise<boolean>>();
  const listeners = new Set<() => void>();
  const polls = new Map<string, ReturnType<typeof setTimeout>>();
  let announced: number | undefined;
  function update(next: Partial<HostView>) {
    view = { ...view, ...next };
    announced = view.status?.revision;
    listeners.forEach((listener) => listener());
  }
  /** What one host's screen shows, or for `null` the status's own problem.
   * `update` tells the listeners. */
  function put(host: string | null, next: Partial<HostLocal>) {
    if (host === null) {
      if (next.problem !== undefined) view = { ...view, problem: next.problem };
      return;
    }
    const local = new Map(view.local);
    view = {
      ...view,
      local: local.set(host, { ...(local.get(host) ?? idle), ...next }),
    };
  }
  function schedulePoll(host: string, minimumMs = 0) {
    clearTimeout(polls.get(host));
    polls.delete(host);
    const prompt = hostOf(view.status, host)?.deviceCode;
    if (prompt)
      polls.set(
        host,
        setTimeout(
          () =>
            void runOnce({ op: "devicePoll", host, session: prompt.session }),
          Math.max(prompt.pollAfterMs, minimumMs),
        ),
      );
  }
  function accept(status: HostStatus) {
    if (view.status && status.revision < view.status.revision) return;
    view = { ...view, status };
    for (const host of polls.keys())
      if (!hostOf(status, host)?.deviceCode) schedulePoll(host);
    for (const { host } of status.hosts) schedulePoll(host);
  }
  function busy(host: string) {
    const prefix = `${host} `;
    return (
      [...running.keys()]
        .filter((key) => key.startsWith(prefix))
        .map((key) => key.slice(prefix.length) as Op)
        .findLast((op): op is Busy => op !== "status" && op !== "devicePoll") ??
      null
    );
  }

  /** Every reply carries the status, so every request takes it from here. */
  async function exchange<R extends HostRequest>(
    request: R,
  ): Promise<Exchanged<R>> {
    try {
      const response = hostResponseSchema.parse(await transport(request));
      if (!answers(request, response))
        throw new Error(
          `L1 Git asked for ${request.op} and got an answer for ${response.op}. Try again.`,
        );
      accept(response.status);
      return { ok: true, reply: response };
    } catch (error) {
      const failure = hostErrorSchema.safeParse(error);
      if (!failure.success)
        return {
          ok: false,
          problem: {
            kind: "transport",
            message: transportProblem(error),
            ...(error instanceof Unsent && { unsent: true }),
          },
        };
      accept(failure.data.status);
      return { ok: false, problem: failure.data };
    }
  }

  function runOnce(body: HostCommand): Promise<boolean> {
    const host = body.op === "status" ? null : body.host;
    const key = host === null ? body.op : `${host} ${body.op}`;
    const current = running.get(key);
    if (current) return current;
    const call = exchange(body)
      .then((outcome) => {
        if (outcome.ok) {
          if (outcome.reply.op === "probeGh")
            put(host, { probe: outcome.reply.data });
          return true;
        }
        const { kind, message } = outcome.problem;
        const explained = kind === "signedOut" || kind === "notConnected";
        put(host, { problem: explained ? null : message });
        if (kind === "transport" && body.op === "devicePoll")
          schedulePoll(body.host, unreachableRetryMs);
        return false;
      })
      .finally(() => {
        running.delete(key);
        if (host !== null) put(host, { busy: busy(host) });
        update({});
      });
    running.set(key, call);
    put(host, { problem: null });
    if (host !== null) put(host, { busy: busy(host) });
    update({});
    return call;
  }

  /**
   * Asks GitHub, or the drafts on this computer, through Rust. It leaves
   * `busy` and `problem` to the sign-in screen, but takes the status like any
   * request, so a token GitHub refuses here signs that screen out too.
   */
  async function ask<R extends HostRead | HostDrafts | HostCheck>(
    request: R,
  ): Promise<Exchanged<R>> {
    const exchanged = await exchange(request);
    if (view.status?.revision !== announced) update({});
    return exchanged;
  }

  /**
   * Sends one write to GitHub through Rust. Unlike `ask` and `runOnce`, it
   * never joins another request, and nothing here sends it again. An answer
   * that never came back from Rust may follow GitHub doing it, so it is
   * unknown, unless the request never got to Rust.
   */
  async function write(request: HostWrite | HostSendAgain): Promise<Wrote> {
    const exchanged = await exchange<HostWrite | HostSendAgain>(request);
    if (view.status?.revision !== announced) update({});
    if (exchanged.ok) return exchanged.reply.data;
    const { problem } = exchanged;
    return {
      written: neverSent(problem)
        ? {
            kind: "notSent",
            message: `L1 Git sent nothing. ${problem.message}`,
          }
        : { kind: "unknown", message: unheard },
      drafts: null,
    };
  }

  /**
   * Opens a pull request through Rust, like `write`: never joined, never
   * sent again here, and unknown when the answer was lost after it left.
   */
  async function openPull(request: Omit<HostOpenPull, "op">): Promise<Opened> {
    const exchanged = await exchange<HostOpenPull>({
      op: "openPull",
      ...request,
    });
    if (view.status?.revision !== announced) update({});
    if (exchanged.ok) return exchanged.reply.data;
    const { problem } = exchanged;
    return neverSent(problem)
      ? { kind: "notSent", message: `L1 Git sent nothing. ${problem.message}` }
      : { kind: "unknown", message: unheardOpening };
  }

  function cancelDevice(host: string): Promise<boolean> {
    const starting = running.get(`${host} deviceStart`);
    if (starting) return starting.then(() => cancelDevice(host));
    const prompt = hostOf(view.status, host)?.deviceCode;
    return prompt
      ? runOnce({ op: "deviceCancel", host, session: prompt.session })
      : Promise.resolve(true);
  }

  /** Each host's sign-in steps, made once, so a screen can hold on to them. */
  const actions = new Map<string, HostActions>();
  function on(host: string): HostActions {
    const made = actions.get(host) ?? {
      probeGh: () => runOnce({ op: "probeGh", host }),
      connectGh: (login: string) => runOnce({ op: "connectGh", host, login }),
      verify: () => runOnce({ op: "verify", host }),
      disconnect: () => runOnce({ op: "disconnect", host }),
      startDevice: () => runOnce({ op: "deviceStart", host }),
      cancelDevice: () => cancelDevice(host),
      remove: () => runOnce({ op: "removeHost", host }),
      dismiss: () => {
        put(host, { probe: null, problem: null });
        update({});
      },
    };
    actions.set(host, made);
    return made;
  }

  /** Null once the server is in Hosts, else what Rust or the bridge said. */
  async function addHost(url: string, clientId: string | null) {
    const exchanged = await exchange<HostAdd>({ op: "addHost", url, clientId });
    update({});
    return exchanged.ok ? null : exchanged.problem.message;
  }

  return {
    read: () => view,
    subscribe(listener: () => void) {
      listeners.add(listener);
      return () => {
        listeners.delete(listener);
      };
    },
    ask,
    write: (request: Omit<HostWrite, "op">) =>
      write({ op: "write", ...request }),
    sendAgain: (request: Omit<HostSendAgain, "op">) =>
      write({ op: "sendAgain", ...request }),
    openPull,
    refresh: () => runOnce({ op: "status" }),
    on,
    addHost,
    dispose: () => polls.forEach((poll) => clearTimeout(poll)),
  };
}

type HostActions = {
  probeGh: () => Promise<boolean>;
  connectGh: (login: string) => Promise<boolean>;
  verify: () => Promise<boolean>;
  disconnect: () => Promise<boolean>;
  startDevice: () => Promise<boolean>;
  cancelDevice: () => Promise<boolean>;
  /** Forgets a GitHub Enterprise Server, signing out first. */
  remove: () => Promise<boolean>;
  dismiss: () => void;
};

/** One GitHub as its sign-in screens see it: its status, what L1 Git is
 * asking it, and the steps to take. */
export type SignIn = HostActions &
  HostLocal & { host: string; status: GitHubHost | null };

export function signInTo(
  host: Pick<HostClient, "on"> & Pick<HostView, "status" | "local">,
  name: string,
): SignIn {
  return {
    host: name,
    status: hostOf(host.status, name),
    ...(host.local.get(name) ?? idle),
    ...host.on(name),
  };
}

export function useHost() {
  const [client] = useState(() =>
    createHostClient((request) => send(hostRoute, request)),
  );
  const view = useSyncExternalStore(client.subscribe, client.read, client.read);
  useEffect(() => {
    void client.refresh();
    return client.dispose;
  }, [client]);
  return { ...view, ...client };
}
export type Host = ReturnType<typeof useHost>;
export type HostClient = ReturnType<typeof createHostClient>;
