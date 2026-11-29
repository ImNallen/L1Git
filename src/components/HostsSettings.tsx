import { useState } from "react";
import { LoaderCircle, Unplug } from "lucide-react";
import { githubCom } from "../domain/host";
import type { Access } from "../domain/host";
import { signInTo } from "../host";
import type { Host, SignIn } from "../host";
import { settingsDestinations } from "../settingsSearch";
import { ConfirmDialog } from "./ConfirmDialog";
import { GitHubSignInDialog } from "./GitHubSignInDialog";
import { githubPromise } from "./githubPromise";
import { NoHost } from "./NoHost";

const access: Record<Access, string> = {
  private: "Private and public repositories.",
  publicOnly: "Public repositories only.",
  perRepository: "The repositories this token allows.",
};

/** One GitHub's sign-in: who L1 Git is signed in as there, and the steps to
 * change it. */
function HostSignIn({ signIn }: { signIn: SignIn }) {
  const [signingIn, setSigningIn] = useState(false);
  const [disconnecting, setDisconnecting] = useState(false);
  const [accepted, setAccepted] = useState(false);
  const github = signIn.status?.github;
  return (
    <>
      {github === undefined ? (
        <p className="settings-description" role="status">
          Checking the GitHub connection…
        </p>
      ) : github.kind === "notConnected" ? (
        <NoHost ended={github.ended} onSignIn={() => setSigningIn(true)} />
      ) : (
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
            </div>
          </div>
        </div>
      )}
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
    </>
  );
}

export function HostsSettings({ host }: { host: Host }) {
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
      </div>
    </section>
  );
}
