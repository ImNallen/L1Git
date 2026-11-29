import { useEffect, useEffectEvent, useId, useState } from "react";
import { GitPullRequest, LoaderCircle } from "lucide-react";
import type { GhProbe, GitHubHost } from "../domain/host";
import type { SignIn } from "../host";
import { DialogHeader, PathList, useModalDialog } from "./Dialog";
import { githubPromise } from "./githubPromise";

/** The name gh keeps a server's sign-in under: its host, and a port that is
 * not 443. github.com is gh's own default. */
function ghHostname(status: Pick<GitHubHost, "host" | "web">) {
  return status.host === "github.com" ? null : new URL(status.web).host;
}

const flag = (hostname: string | null) =>
  hostname === null ? "" : ` --hostname ${hostname}`;

function Guidance({
  probe,
  hostname,
  name,
}: {
  probe: Exclude<GhProbe, { kind: "ready" }>;
  hostname: string | null;
  name: string;
}) {
  const login = <code>gh auth login{flag(hostname)}</code>;
  switch (probe.kind) {
    case "missing":
      return (
        <p>
          L1 Git can't find the GitHub CLI. Install it from{" "}
          <a href="https://cli.github.com" target="_blank" rel="noreferrer">
            cli.github.com
          </a>
          , run {login} in a terminal, then check again.
        </p>
      );
    case "outdated":
      return (
        <p>
          This GitHub CLI is too old for L1 Git to read its sign-in. Update gh,
          then check again.
        </p>
      );
    case "signedOut":
      return (
        <p>
          The GitHub CLI isn't signed in to {name}. Run {login} in a terminal,
          then check again.
        </p>
      );
    case "broken":
      return (
        <p>
          The GitHub CLI's sign-in for @{probe.login} no longer works. Run{" "}
          {login} in a terminal to sign in again, then check again.
        </p>
      );
    case "failed":
      return (
        <p>L1 Git could not read the GitHub CLI's sign-in. {probe.detail}</p>
      );
    default: {
      const exhaustive: never = probe;
      return exhaustive;
    }
  }
}

type Prompt = NonNullable<GitHubHost["deviceCode"]>;

function expiresIn(ms: number) {
  const minutes = Math.ceil(ms / 60_000);
  return minutes > 1
    ? `The code expires in ${minutes} minutes.`
    : "The code expires in less than a minute.";
}

function DeviceCode({ prompt }: { prompt: Prompt }) {
  const [copied, setCopied] = useState<"copied" | "failed" | null>(null);
  return (
    <>
      <p>
        Enter this code on GitHub to connect L1 Git. L1 Git keeps the sign-in in
        the system keychain. {githubPromise}
      </p>
      <div className="device-code">
        <output aria-label="Sign-in code">{prompt.userCode}</output>
        <button
          type="button"
          className="button secondary"
          onClick={() =>
            navigator.clipboard.writeText(prompt.userCode).then(
              () => setCopied("copied"),
              () => setCopied("failed"),
            )
          }
        >
          {copied === "copied"
            ? "Copied"
            : copied === "failed"
              ? "Could not copy"
              : "Copy code"}
        </button>
      </div>
      <p role="status">
        <LoaderCircle size={14} className="spin" /> Waiting for GitHub.{" "}
        {expiresIn(prompt.expiresInMs)}
      </p>
    </>
  );
}

export function GitHubSignInDialog({
  signIn,
  onClose,
}: {
  signIn: SignIn;
  onClose: () => void;
}) {
  const titleId = useId();
  const { ref, close, onCancel } = useModalDialog(
    () => {
      signIn.dismiss();
      onClose();
    },
    () => void signIn.probeGh(),
  );
  const { status } = signIn;
  const connected = status?.github.kind === "connected";
  const closeConnected = useEffectEvent(close);
  useEffect(() => {
    if (connected) closeConnected();
  }, [connected]);
  const { cancelDevice } = signIn;
  useEffect(() => () => void cancelDevice(), [cancelDevice]);
  const looking = signIn.busy === "probeGh";
  const probe = looking ? null : signIn.probe;
  const connecting = signIn.busy === "connectGh";
  const prompt = status?.deviceCode ?? null;
  const hostname = status && ghHostname(status);
  const name = status?.enterprise ? signIn.host : "GitHub";
  const browser =
    status?.deviceSignIn === true &&
    (probe !== null || signIn.problem !== null);
  const startBrowser = (className: string, label: string) => (
    <button
      type="button"
      className={className}
      disabled={signIn.busy === "deviceStart"}
      onClick={() => void signIn.startDevice()}
    >
      {signIn.busy === "deviceStart" && (
        <LoaderCircle size={14} className="spin" />
      )}
      {label}
    </button>
  );

  return (
    <dialog
      ref={ref}
      className="add-dialog"
      aria-labelledby={titleId}
      onCancel={onCancel}
      onClick={(event) => {
        if (event.target === event.currentTarget) close();
      }}
    >
      <DialogHeader
        icon={<GitPullRequest size={20} />}
        titleId={titleId}
        title={`Sign in to ${name}`}
        closeLabel={`Close ${name} sign-in`}
        onClose={close}
      />
      {prompt ? (
        <DeviceCode prompt={prompt} />
      ) : probe === null ? (
        !signIn.problem && (
          <p role="status">
            <LoaderCircle size={14} className="spin" /> Looking for the GitHub
            CLI…
          </p>
        )
      ) : probe.kind === "ready" ? (
        <>
          <p>
            L1 Git will copy the GitHub CLI's sign-in for @{probe.login} into
            the system keychain. {githubPromise} Disconnecting later does not
            sign the GitHub CLI out.
          </p>
          <PathList paths={[probe.path]} label="GitHub CLI" />
          {probe.access === "publicOnly" && (
            <p>
              This sign-in covers public repositories only. To add private ones,
              cancel, run{" "}
              <code>gh auth refresh -h {hostname ?? "github.com"} -s repo</code>{" "}
              in a terminal, then sign in again.
            </p>
          )}
        </>
      ) : (
        <Guidance
          probe={probe}
          hostname={hostname ?? null}
          name={signIn.host}
        />
      )}
      {signIn.problem && (
        <p className="error-message" role="alert">
          {signIn.problem}
        </p>
      )}
      <div className="dialog-actions">
        {browser &&
          !prompt &&
          probe?.kind === "ready" &&
          startBrowser(
            "button ghost dialog-aside",
            "Sign in with a browser instead",
          )}
        <button type="button" className="button secondary" onClick={close}>
          Cancel
        </button>
        {prompt ? (
          <a
            className="button primary"
            href={prompt.verificationUri}
            target="_blank"
            rel="noreferrer"
          >
            Open {name}
          </a>
        ) : probe?.kind === "ready" ? (
          <button
            type="button"
            className="button primary"
            disabled={connecting}
            onClick={() => void signIn.connectGh(probe.login)}
          >
            {connecting && <LoaderCircle size={14} className="spin" />}
            Sign in as @{probe.login}
          </button>
        ) : (
          <>
            <button
              type="button"
              className={`button ${browser ? "secondary" : "primary"}`}
              disabled={looking}
              onClick={() => void signIn.probeGh()}
            >
              Check again
            </button>
            {browser &&
              startBrowser("button primary", "Sign in with a browser")}
          </>
        )}
      </div>
    </dialog>
  );
}
