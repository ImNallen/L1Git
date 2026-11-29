// @vitest-environment happy-dom
import { act, useSyncExternalStore } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import type {
  Access,
  GhProbe,
  GitHubHost,
  HostRequest,
  HostStatus,
} from "../domain/host";
import { createHostClient } from "../host";
import { githubComHost } from "../test/fixtures";
import { HostsSettings } from "./HostsSettings";

let revision: number;
/** github.com first, as Rust lists them. */
let hosts: GitHubHost[];
let probe: GhProbe;
let failures: Map<string, { kind: string; message: string }>;
let sent: HostRequest[];
let client: ReturnType<typeof createHostClient>;
let container: HTMLDivElement;
let root: ReturnType<typeof createRoot>;

const status = (): HostStatus => ({ revision, hosts });
const connected = (
  access: Access = "private",
  method: "gh" | "device" = "gh",
): GitHubHost["github"] => ({
  kind: "connected",
  login: "octo",
  api: "https://api.github.com/",
  method,
  access,
  connectedAt: 1_700_000_000,
});
const prompt = {
  session: "s1",
  userCode: "WDJB-MJHT",
  verificationUri: "https://github.com/login/device",
  expiresInMs: 899_000,
  pollAfterMs: 5_000,
};
const accepted = () =>
  container.querySelector(".settings-row [role='status']")?.textContent;
const row = () =>
  container.querySelector(".settings-row")?.textContent?.replace(/\s+/g, " ");

const server = (name: string, more: Partial<GitHubHost> = {}): GitHubHost => ({
  ...githubComHost(),
  host: name,
  web: `https://${name}/`,
  enterprise: true,
  ...more,
});

/** `name` changes as `next` says, one revision on. */
function change(name: string, next: Partial<GitHubHost>) {
  revision += 1;
  hosts = hosts.map((each) =>
    each.host === name ? { ...each, ...next } : each,
  );
}

async function answer(request: HostRequest) {
  sent.push(request);
  const failure = failures.get(request.op);
  if (failure) throw { ...failure, status: status() };
  if (request.op === "connectGh")
    change(request.host, {
      github: connected(probe.kind === "ready" ? probe.access : "private"),
    });
  if (request.op === "disconnect")
    change(request.host, { github: { kind: "notConnected", ended: null } });
  if (request.op === "deviceStart" || request.op === "deviceCancel")
    change(request.host, {
      deviceCode: request.op === "deviceStart" ? prompt : null,
    });
  if (request.op === "addHost") {
    revision += 1;
    hosts = [
      ...hosts,
      server(new URL(request.url).hostname, {
        deviceSignIn: request.clientId !== null,
      }),
    ];
  }
  if (request.op === "removeHost") {
    revision += 1;
    hosts = hosts.filter(({ host }) => host !== request.host);
  }
  return {
    op: request.op,
    ...(request.op === "probeGh" ? { data: probe } : {}),
    status: status(),
  };
}

function View() {
  const view = useSyncExternalStore(client.subscribe, client.read, client.read);
  return <HostsSettings host={{ ...view, ...client }} />;
}

async function show(github?: GitHubHost["github"]) {
  if (github) {
    revision = 1;
    hosts = [{ ...hosts[0]!, github }, ...hosts.slice(1)];
    await client.refresh();
  }
  await act(async () => root.render(<View />));
}

/** Every host in `hosts`, as the first status says. */
async function showHosts() {
  revision = 1;
  await client.refresh();
  await show();
}

const text = () => container.textContent?.replace(/\s+/g, " ") ?? "";
const promise =
  "L1 Git reads pull requests. It writes to GitHub only when you click, and never in the background.";
const dialog = () => container.querySelector("dialog[open]");
const dialogTitle = () => dialog()?.querySelector("h1")?.textContent;
const ops = () => sent.map((request) => request.op);

function button(label: string) {
  const found = [...container.querySelectorAll("button")].filter(
    (item) => item.textContent?.trim() === label,
  );
  if (found.length !== 1) throw new Error(`${found.length} ${label} buttons`);
  return found[0]!;
}
async function click(label: string) {
  await act(async () => button(label).click());
}
/** In the row that names `host`. */
async function clickIn(host: string, label: string) {
  const row = [...container.querySelectorAll(".settings-row")].find((each) =>
    each.textContent?.includes(host),
  );
  const found = [...(row?.querySelectorAll("button") ?? [])].find(
    (item) => item.textContent?.trim() === label,
  );
  if (!found) throw new Error(`no ${label} in ${host}'s row`);
  await act(async () => found.click());
}
async function type(label: string, value: string) {
  const field = [...container.querySelectorAll("label")].find(
    (each) => each.textContent === label,
  );
  const input = document.getElementById(field?.htmlFor ?? "");
  if (!(input instanceof HTMLInputElement)) throw new Error(`no ${label}`);
  await act(async () => {
    Object.getOwnPropertyDescriptor(
      HTMLInputElement.prototype,
      "value",
    )?.set?.call(input, value);
    input.dispatchEvent(new Event("input", { bubbles: true }));
  });
}
const rows = () =>
  [...container.querySelectorAll(".settings-row")].map((each) =>
    each.textContent?.replace(/\s+/g, " "),
  );

beforeEach(() => {
  vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
  revision = 0;
  hosts = [githubComHost()];
  probe = {
    kind: "ready",
    login: "octo",
    access: "private",
    path: "/opt/homebrew/bin/gh",
  };
  failures = new Map();
  sent = [];
  client = createHostClient(answer);
  container = document.createElement("div");
  document.body.append(container);
  root = createRoot(container);
});
afterEach(async () => {
  await act(async () => root.unmount());
  container.remove();
  vi.unstubAllGlobals();
});

it("shows a neutral line with no actions until the first status arrives", async () => {
  await show();
  expect(text()).toContain("Checking the GitHub connection…");
  expect(container.querySelectorAll("button")).toHaveLength(0);
});

it.each([
  ["revoked", "octo", "GitHub no longer accepts L1 Git's sign-in for @octo."],
  [
    "tokenMissing",
    "octo",
    "L1 Git's sign-in for @octo is no longer in the system keychain.",
  ],
  ["unreadable", null, "L1 Git could not read its saved GitHub connection."],
] as const)(
  "says why a %s connection ended above the sign-in card",
  async (reason, login, sentence) => {
    await show({ kind: "notConnected", ended: { login, reason } });
    expect(text()).toContain(`${sentence}Connect a host to see pull requests`);
    expect(button("Sign in to GitHub")).toBeTruthy();
  },
);

it.each<[GhProbe, string]>([
  [
    { kind: "missing" },
    "L1 Git can't find the GitHub CLI. Install it from cli.github.com, run gh auth login in a terminal, then check again.",
  ],
  [
    { kind: "outdated" },
    "This GitHub CLI is too old for L1 Git to read its sign-in. Update gh, then check again.",
  ],
  [
    { kind: "signedOut" },
    "The GitHub CLI isn't signed in to github.com. Run gh auth login in a terminal, then check again.",
  ],
  [
    { kind: "broken", login: "octo" },
    "The GitHub CLI's sign-in for @octo no longer works. Run gh auth login in a terminal to sign in again, then check again.",
  ],
  [
    { kind: "failed", detail: "gh printed an error." },
    "L1 Git could not read the GitHub CLI's sign-in. gh printed an error.",
  ],
])("the sign-in dialog guides gh in state %o", async (state, guidance) => {
  probe = state;
  await show({ kind: "notConnected", ended: null });
  await click("Sign in to GitHub");
  expect(ops()).toEqual(["status", "probeGh"]);
  expect(dialog()?.textContent?.replace(/\s+/g, " ")).toContain(guidance);
  expect(text()).not.toContain("Sign in as");
  await click("Check again");
  expect(ops()).toEqual(["status", "probeGh", "probeGh"]);
});

it("asks consent for the probed account and connects as that account", async () => {
  probe = {
    kind: "ready",
    login: "hubot",
    access: "publicOnly",
    path: "/opt/homebrew/bin/gh",
  };
  await show({ kind: "notConnected", ended: null });
  await click("Sign in to GitHub");
  const consent = dialog()?.textContent?.replace(/\s+/g, " ");
  expect(consent).toContain(
    `L1 Git will copy the GitHub CLI's sign-in for @hubot into the system keychain. ${promise} Disconnecting later does not sign the GitHub CLI out.`,
  );
  expect(consent).toContain("/opt/homebrew/bin/gh");
  expect(consent).toContain(
    "This sign-in covers public repositories only. To add private ones, cancel, run gh auth refresh -h github.com -s repo in a terminal, then sign in again.",
  );
  await click("Sign in as @hubot");
  expect(sent.at(-1)).toEqual({
    op: "connectGh",
    host: "github.com",
    login: "hubot",
  });
  expect(dialog()).toBeNull();
  expect(row()).toBe(
    "@octogithub.com · Public repositories only.GitHub accepted this sign-in just now.Check connectionDisconnect",
  );
});

it("closes on Cancel without copying anything", async () => {
  await show({ kind: "notConnected", ended: null });
  await click("Sign in to GitHub");
  await click("Cancel");
  expect(dialog()).toBeNull();
  expect(ops()).toEqual(["status", "probeGh"]);
});

it("keeps the dialog open with Rust's message when connecting fails", async () => {
  failures.set("connectGh", {
    kind: "ghSignedOut",
    message:
      "The GitHub CLI is no longer signed in to github.com as octo. Run gh auth login, then try again.",
  });
  await show({ kind: "notConnected", ended: null });
  await click("Sign in to GitHub");
  await click("Sign in as @octo");
  expect(dialog()?.querySelector("[role='alert']")?.textContent).toBe(
    "The GitHub CLI is no longer signed in to github.com as octo. Run gh auth login, then try again.",
  );
  expect(container.querySelectorAll("[role='alert']")).toHaveLength(1);
  await click("Cancel");
  expect(container.querySelector("[role='alert']")).toBeNull();
});

it("says nothing was accepted when a check fails", async () => {
  failures.set("verify", {
    kind: "unreachable",
    message:
      "L1 Git could not reach GitHub. Check your connection, then try again.",
  });
  await show(connected());
  await click("Check connection");
  expect(accepted()).toBeUndefined();
  expect(container.querySelector("[role='alert']")?.textContent).toBe(
    "L1 Git could not reach GitHub. Check your connection, then try again.",
  );
});

it.each([
  ["private", "Private and public repositories."],
  ["publicOnly", "Public repositories only."],
  ["perRepository", "The repositories this token allows."],
] as const)(
  "names the repositories a %s connection covers",
  async (access, words) => {
    await show(connected(access));
    expect(row()).toContain(`github.com · ${words}`);
  },
);

it("says what L1 Git writes to GitHub, connected or not", async () => {
  await show({ kind: "notConnected", ended: null });
  expect(text()).toContain(promise);
  await show(connected());
  expect(text()).toContain(promise);
});

it("checks the connection, and disconnects only after confirming", async () => {
  await show(connected());
  expect(accepted()).toBeUndefined();
  await click("Check connection");
  expect(ops()).toEqual(["status", "verify"]);
  expect(accepted()).toBe("GitHub accepted this sign-in just now.");
  await click("Disconnect");
  expect(dialog()?.textContent).toContain(
    "L1 Git will delete its copy of the sign-in for @octo from the system keychain. The GitHub CLI stays signed in.",
  );
  await click("Cancel");
  expect(ops()).toEqual(["status", "verify"]);
  await click("Disconnect");
  await act(async () =>
    dialog()?.querySelector<HTMLButtonElement>(".button.danger")?.click(),
  );
  expect(ops()).toEqual(["status", "verify", "disconnect"]);
  expect(text()).toContain("Connect a host to see pull requests");
});

it.each<GhProbe>([
  {
    kind: "ready",
    login: "octo",
    access: "private",
    path: "/opt/homebrew/bin/gh",
  },
  { kind: "missing" },
])(
  "offers no browser sign-in in a build without a client ID",
  async (state) => {
    probe = state;
    await show({ kind: "notConnected", ended: null });
    await click("Sign in to GitHub");
    expect(dialog()?.textContent).not.toMatch(/browser/i);
    expect(dialog()?.textContent).not.toContain("Open GitHub");
  },
);

it("signs in through a browser when the GitHub CLI is missing", async () => {
  const writeText = vi.fn(async () => {});
  vi.stubGlobal("navigator", { clipboard: { writeText } });
  hosts = [{ ...hosts[0]!, deviceSignIn: true }];
  probe = { kind: "missing" };
  await show({ kind: "notConnected", ended: null });
  await click("Sign in to GitHub");
  expect(button("Sign in with a browser").className).toBe("button primary");
  expect(button("Check again").className).toBe("button secondary");

  await click("Sign in with a browser");
  expect(sent.at(-1)).toEqual({ op: "deviceStart", host: "github.com" });
  expect(dialog()?.querySelector("output")?.textContent).toBe("WDJB-MJHT");
  expect(dialog()?.textContent?.replace(/\s+/g, " ")).toContain(
    `Enter this code on GitHub to connect L1 Git. L1 Git keeps the sign-in in the system keychain. ${promise}`,
  );
  const open = [...(dialog()?.querySelectorAll("a") ?? [])].find(
    (link) => link.textContent === "Open GitHub",
  );
  expect(open?.getAttribute("href")).toBe("https://github.com/login/device");
  expect(open?.target).toBe("_blank");
  expect(dialog()?.textContent).toContain("The code expires in 15 minutes.");
  await click("Copy code");
  expect(writeText).toHaveBeenCalledWith("WDJB-MJHT");
  expect(button("Copied")).toBeTruthy();

  change("github.com", {
    github: connected("private", "device"),
    deviceCode: null,
  });
  await act(async () => void (await client.refresh()));
  expect(dialog()).toBeNull();
  expect(row()).toContain("@octogithub.com");
  expect(ops()).not.toContain("deviceCancel");
});

it("offers the browser as a second way when the GitHub CLI is ready, and cancels it on close", async () => {
  hosts = [{ ...hosts[0]!, deviceSignIn: true }];
  await show({ kind: "notConnected", ended: null });
  await click("Sign in to GitHub");
  expect(button("Sign in as @octo").className).toBe("button primary");
  await click("Sign in with a browser instead");
  expect(text()).not.toContain("Sign in as @octo");
  await click("Cancel");
  expect(dialog()).toBeNull();
  expect(sent.slice(-2)).toEqual([
    { op: "deviceStart", host: "github.com" },
    { op: "deviceCancel", host: "github.com", session: "s1" },
  ]);
});

it("does not mention the GitHub CLI when disconnecting a browser sign-in", async () => {
  await show(connected("private", "device"));
  await click("Disconnect");
  expect(dialog()?.textContent).toContain(
    "L1 Git will delete its sign-in for @octo from the system keychain.",
  );
  expect(dialog()?.textContent).not.toContain("GitHub CLI");
});

it("adds a GitHub Enterprise Server with its client ID, and lists it", async () => {
  await show(connected());
  await click("Add GitHub Enterprise Server");
  expect(dialog()?.textContent).toContain("Add GitHub Enterprise Server");
  await type("Server address", " https://ghe.example.com ");
  await type("OAuth app client ID (optional)", " Ov23liFAKEFAKEFAKE00 ");
  await click("Add server");
  expect(sent.at(-1)).toEqual({
    op: "addHost",
    url: "https://ghe.example.com",
    clientId: "Ov23liFAKEFAKEFAKE00",
  });
  expect(dialog()).toBeNull();
  expect(rows()).toEqual([
    "@octogithub.com · Private and public repositories.Check connectionDisconnect",
    "ghe.example.comNot signed in.Sign inRemove",
  ]);
});

it("keeps the form open with Rust's words when it refuses a server", async () => {
  failures.set("addHost", {
    kind: "invalidHost",
    message:
      "Enter the server's address alone, without a path. Enter the server's address, such as https://github.example.com.",
  });
  await showHosts();
  await click("Add GitHub Enterprise Server");
  await type("Server address", "https://ghe.example.com/api/v3");
  await click("Add server");
  expect(sent.at(-1)).toEqual({
    op: "addHost",
    url: "https://ghe.example.com/api/v3",
    clientId: null,
  });
  expect(dialog()?.querySelector("[role='alert']")?.textContent).toBe(
    "Enter the server's address alone, without a path. Enter the server's address, such as https://github.example.com.",
  );
  await click("Cancel");
  expect(dialog()).toBeNull();
  expect(rows()).toEqual([]);
});

it("shows each server's own sign-in", async () => {
  hosts = [
    githubComHost(),
    server("ghe.example.com", { github: connected("publicOnly") }),
    server("code.acme.test", {
      github: {
        kind: "notConnected",
        ended: { login: "octo", reason: "revoked" },
      },
    }),
    server("git.corp.test", { deviceSignIn: true, deviceCode: prompt }),
    server("new.corp.test"),
  ];
  await showHosts();
  expect(rows()).toEqual([
    "@octoghe.example.com · Public repositories only.Check connectionDisconnectRemove",
    "code.acme.testGitHub no longer accepts L1 Git's sign-in for @octo.Sign inRemove",
    "git.corp.testWaiting for the code to be entered on git.corp.test.Sign inRemove",
    "new.corp.testNot signed in.Sign inRemove",
  ]);
  expect(text()).toContain("Connect a host to see pull requests");
});

it("signs in to a server with gh by its host name, and offers no browser without its client ID", async () => {
  hosts = [githubComHost(), server("ghe.example.com")];
  probe = { kind: "signedOut" };
  await showHosts();
  await clickIn("ghe.example.com", "Sign in");
  expect(dialogTitle()).toBe("Sign in to ghe.example.com");
  expect(sent.at(-1)).toEqual({ op: "probeGh", host: "ghe.example.com" });
  expect(dialog()?.textContent?.replace(/\s+/g, " ")).toContain(
    "The GitHub CLI isn't signed in to ghe.example.com. Run gh auth login --hostname ghe.example.com in a terminal, then check again.",
  );
  expect(dialog()?.textContent).not.toMatch(/browser/i);
  probe = {
    kind: "ready",
    login: "octo",
    access: "private",
    path: "/opt/homebrew/bin/gh",
  };
  await click("Check again");
  await click("Sign in as @octo");
  expect(sent.at(-1)).toEqual({
    op: "connectGh",
    host: "ghe.example.com",
    login: "octo",
  });
  expect(dialog()).toBeNull();
  expect(rows()[0]).toBe(
    "@octoghe.example.com · Private and public repositories.GitHub accepted this sign-in just now.Check connectionDisconnectRemove",
  );
  expect(text(), "github.com stays signed out").toContain(
    "Connect a host to see pull requests",
  );
});

it("offers a browser sign-in on a server with a client ID", async () => {
  hosts = [
    githubComHost(),
    server("ghe.example.com", {
      deviceSignIn: true,
      web: "https://ghe.example.com:8443/",
    }),
  ];
  probe = { kind: "missing" };
  await showHosts();
  await clickIn("ghe.example.com", "Sign in");
  expect(dialog()?.textContent).toContain(
    "gh auth login --hostname ghe.example.com:8443",
  );
  await click("Sign in with a browser");
  expect(sent.at(-1)).toEqual({ op: "deviceStart", host: "ghe.example.com" });
  const open = [...(dialog()?.querySelectorAll("a") ?? [])].find(
    (link) => link.textContent === "Open ghe.example.com",
  );
  expect(open?.getAttribute("href")).toBe("https://github.com/login/device");
  await click("Cancel");
  expect(sent.at(-1)).toEqual({
    op: "deviceCancel",
    host: "ghe.example.com",
    session: "s1",
  });
});

it("removes a server only after confirming", async () => {
  hosts = [githubComHost(), server("ghe.example.com", { github: connected() })];
  await showHosts();
  await clickIn("ghe.example.com", "Remove");
  expect(dialog()?.textContent?.replace(/\s+/g, " ")).toContain(
    "L1 Git will sign out of ghe.example.com, delete its sign-in from the system keychain, and forget the drafts you wrote there.",
  );
  await click("Cancel");
  expect(ops()).toEqual(["status"]);
  await clickIn("ghe.example.com", "Remove");
  await act(async () =>
    dialog()?.querySelector<HTMLButtonElement>(".button.danger")?.click(),
  );
  expect(sent.at(-1)).toEqual({ op: "removeHost", host: "ghe.example.com" });
  expect(rows()).toEqual([]);
  expect(text()).not.toContain("ghe.example.com");
});
