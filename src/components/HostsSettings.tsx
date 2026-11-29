import { useState } from "react";
import { LoaderCircle, Server, Unplug } from "lucide-react";
import { githubCom } from "../domain/host";
import type { Access, GitHubHost } from "../domain/host";
import { signInTo } from "../host";
import type { Host, SignIn } from "../host";
import { settingsDestinations } from "../settingsSearch";
import { AddServerDialog } from "./AddServerDialog";
import { ConfirmDialog } from "./ConfirmDialog";
import { GitHubSignInDialog } from "./GitHubSignInDialog";
import { githubPromise } from "./githubPromise";
import { NoHost, endedText } from "./NoHost";

const access: Record<Access, string> = {
  private: "Private and public repositories.",
  publicOnly: "Public repositories only.",
  perRepository: "The repositories this token allows.",
};

/** How a server that isn't signed in to stands. */
function signedOutText({ github, deviceCode, host }: GitHubHost) {
  if (deviceCode) return `Waiting for the code to be entered on ${host}.`;
  if (github.kind === "notConnected" && github.ended)
    return endedText(github.ended);
  return "Not signed in.";
}

/** One GitHub's sign-in: who L1 Git is signed in as there, and the steps to
 * change it. A server can be removed too. */
function HostSignIn({ signIn }: { signIn: SignIn }) {
  const [signingIn, setSigningIn] = useState(false);
  const [disconnecting, setDisconnecting] = useState(false);
  const [removing, setRemoving] = useState(false);
  const [accepted, setAccepted] = useState(false);
  const { status } = signIn;
  const github = status?.github;
  const server = status?.enterprise === true;
  const remove = server && (
    <button
      type="button"
      className="button secondary"
      disabled={signIn.busy !== null}
      onClick={() => setRemoving(true)}
    >
      Remove
    </button>
  );
  return (
    <>
      {github === undefined ? (
        <p className="settings-description" role="status">
          Checking the GitHub connection…
        </p>
      ) : github.kind === "notConnected" && !server ? (
        <NoHost ended={github.ended} onSignIn={() => setSigningIn(true)} />
      ) : github.kind === "notConnected" && status ? (
        <div className="settings-row-group">
          <div className="settings-row">
            <div>
              <h3>{signIn.host}</h3>
              <p>{signedOutText(status)}</p>
            </div>
            <div className="update-actions">
              <button
                type="button"
                className="button primary"
                disabled={signIn.busy !== null}
                onClick={() => setSigningIn(true)}
              >
                Sign in
              </button>
              {remove}
            </div>
          </div>
        </div>
      ) : github.kind === "connected" ? (
        <div className="settings-row-group">
          <div className="settings-row">
            <div>
              <h3 className="hosts-login">@{github.login}</h3>
              <p>
                {signIn.host} · {access[github.access]}
              </p>
              {accepted && (
                <p role="status">GitHub accepted this sign-in just now.</p>
              )}
            </div>
            <div className="update-actions">
              <button
                type="button"
                className="button secondary"
                disabled={signIn.busy !== null}
                onClick={() => {
                  setAccepted(false);
                  void signIn.verify().then(setAccepted);
                }}
              >
                {signIn.busy === "verify" && (
                  <LoaderCircle size={14} className="spin" />
                )}
                Check connection
              </button>
              <button
                type="button"
                className="button secondary"
                disabled={signIn.busy !== null}
                onClick={() => setDisconnecting(true)}
              >
                Disconnect
              </button>
              {remove}
            </div>
          </div>
        </div>
      ) : null}
      {signIn.problem && !signingIn && (
        <p className="settings-error" role="alert">
          {signIn.problem}
        </p>
      )}
      {signingIn && (
        <GitHubSignInDialog
          signIn={signIn}
          onClose={() => {
            setSigningIn(false);
            setAccepted(github?.kind === "connected");
          }}
        />
      )}
      {disconnecting && github?.kind === "connected" && (
        <ConfirmDialog
          icon={Unplug}
          title={`Disconnect ${signIn.status?.enterprise ? signIn.host : "GitHub"}?`}
          closeLabel="Close disconnect"
          confirm="Disconnect"
          onConfirm={() => void signIn.disconnect()}
          onClose={() => setDisconnecting(false)}
        >
          {github.method === "gh" ? (
            <p>
              L1 Git will delete its copy of the sign-in for @{github.login}{" "}
              from the system keychain. The GitHub CLI stays signed in.
            </p>
          ) : (
            <p>
              L1 Git will delete its sign-in for @{github.login} from the system
              keychain.
            </p>
          )}
        </ConfirmDialog>
      )}
      {removing && (
        <ConfirmDialog
          icon={Server}
          title={`Remove ${signIn.host}?`}
          closeLabel="Close remove server"
          confirm="Remove"
          onConfirm={() => void signIn.remove()}
          onClose={() => setRemoving(false)}
        >
          <p>
            L1 Git will sign out of {signIn.host}, delete its sign-in from the
            system keychain, and forget the drafts you wrote there. The GitHub
            CLI stays signed in.
          </p>
        </ConfirmDialog>
      )}
    </>
  );
}

export function HostsSettings({ host }: { host: Host }) {
  const [adding, setAdding] = useState(false);
  const servers = host.status?.hosts.filter(({ enterprise }) => enterprise);
  return (
    <section className="settings-page" aria-labelledby="hosts-heading">
      <div className="settings-content">
        <div className="settings-page-heading">
          <h1 id="hosts-heading" tabIndex={-1}>
            Hosts
          </h1>
          <p>Connect the services that host your pull requests.</p>
        </div>
        <section
          className="general-settings-group"
          aria-labelledby="hosts-github-heading"
        >
          <h2 id="hosts-github-heading" className="general-settings-title">
            GitHub
          </h2>
          <div id={settingsDestinations.github.targetId} tabIndex={-1}>
            <HostSignIn signIn={signInTo(host, githubCom)} />
          </div>
          <p className="settings-description">{githubPromise}</p>
        </section>
        {servers && (
          <section
            className="general-settings-group"
            aria-labelledby="hosts-servers-heading"
          >
            <h2 id="hosts-servers-heading" className="general-settings-title">
              GitHub Enterprise Server
            </h2>
            {servers.map(({ host: name }) => (
              <HostSignIn key={name} signIn={signInTo(host, name)} />
            ))}
            <div className="update-actions">
              <button
                type="button"
                className="button secondary"
                onClick={() => setAdding(true)}
              >
                Add GitHub Enterprise Server
              </button>
            </div>
          </section>
        )}
      </div>
      {adding && (
        <AddServerDialog
          onAdd={host.addHost}
          onClose={() => setAdding(false)}
        />
      )}
    </section>
  );
}
