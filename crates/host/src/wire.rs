use serde::{Deserialize, Serialize};

use crate::drafts::{AttemptId, Carried, Change, PullDrafts};
use crate::pulls::{HostedRepository, PullRequest, PullRequestList, PullRequests};
use crate::writes::{Checked, OpenContext, Opened, Opening, Write, Wrote};
use crate::{HostName, Login};

/// Variants without fields are empty structs, because serde ignores unknown
/// fields on an internally tagged unit variant.
#[derive(Debug, Deserialize)]
#[serde(tag = "op", rename_all = "camelCase", deny_unknown_fields)]
pub enum Request {
    /// Reads memory only, so it is safe on every app mount.
    Status {},
    /// Adds a GitHub Enterprise Server at `url`. `clientId` is its OAuth
    /// app's, for browser sign-in, and public by OAuth's design.
    #[serde(rename_all = "camelCase")]
    AddHost {
        url: String,
        client_id: Option<String>,
    },
    /// Disconnects a GitHub Enterprise Server and forgets it, its drafts
    /// included. Removing one that is gone is done.
    RemoveHost {
        host: HostName,
    },
    /// Runs `gh auth status`. Reads no token.
    ProbeGh {
        host: HostName,
    },
    /// Copies gh's token for the account the consent dialog named.
    ConnectGh {
        host: HostName,
        login: Login,
    },
    Disconnect {
        host: HostName,
    },
    /// Reads the token and asks GitHub who it belongs to.
    Verify {
        host: HostName,
    },
    /// Asks GitHub for a code to enter in the browser, replacing any running
    /// browser sign-in.
    DeviceStart {
        host: HostName,
    },
    /// Asks GitHub at most once whether the code was entered, and not before
    /// `pollAfterMs`.
    DevicePoll {
        host: HostName,
        session: String,
    },
    DeviceCancel {
        host: HostName,
        session: String,
    },
    /// Asks GitHub for one repository's pull requests.
    PullRequests {
        repository: HostedRepository,
        list: PullRequestList,
    },
    PullRequest {
        repository: HostedRepository,
        number: u32,
    },
    /// Reads or changes the drafts on this computer for one pull request of
    /// `login`'s. It never asks GitHub, so it works signed out and offline.
    /// Every change replaces a whole draft, so sending one twice is safe.
    Drafts {
        login: Login,
        repository: HostedRepository,
        number: u32,
        change: Change,
    },
    /// Changes GitHub as `asLogin` only, at most once and never merged, kept in
    /// drafts.json as `attempt` with its `drafts` until its outcome is known.
    #[serde(rename_all = "camelCase")]
    Write {
        as_login: Login,
        repository: HostedRepository,
        number: u32,
        attempt: AttemptId,
        write: Write,
        drafts: Vec<Carried>,
    },
    /// Send anyway: `attempt`'s write again, unless a read shows it landed.
    #[serde(rename_all = "camelCase")]
    SendAgain {
        as_login: Login,
        repository: HostedRepository,
        number: u32,
        attempt: AttemptId,
    },
    /// Reads what happened to the writes whose outcome is unknown.
    #[serde(rename_all = "camelCase")]
    Check {
        as_login: Login,
        repository: HostedRepository,
        number: u32,
    },
    /// What opening a pull request from `head` needs: the repository's id,
    /// its default branch, and the pull requests already open from `head`.
    /// Read again after an unknown opening, it tells whether it landed.
    OpenPullContext {
        repository: HostedRepository,
        head: String,
    },
    /// Opens a pull request as `asLogin` only, at most once. It keeps no
    /// record in drafts.json, because GitHub keeps one open pull request per
    /// head and base.
    #[serde(rename_all = "camelCase")]
    OpenPull {
        as_login: Login,
        repository: HostedRepository,
        open: Opening,
    },
}

/// `{op, data?, status}`.
#[derive(Debug, Serialize)]
pub struct Response {
    #[serde(flatten)]
    pub answer: Answer,
    pub status: Status,
}

#[derive(Debug, Serialize)]
#[serde(tag = "op", content = "data", rename_all = "camelCase")]
pub enum Answer {
    Status,
    AddHost,
    RemoveHost,
    ProbeGh(GhProbe),
    ConnectGh,
    Disconnect,
    Verify,
    DeviceStart,
    DevicePoll,
    DeviceCancel,
    PullRequests(PullRequests),
    PullRequest(Box<PullRequest>),
    Drafts(PullDrafts),
    Write(Wrote),
    SendAgain(Wrote),
    Check(Checked),
    OpenPullContext(OpenContext),
    OpenPull(Opened),
}

/// Everything the webview knows about the host side. No field can hold a
/// token or a device code.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Status {
    /// Grows with every change. A client keeps the status with the highest
    /// revision it has seen.
    pub revision: u64,
    /// github.com first, then each GitHub Enterprise Server in the order it
    /// was added.
    pub hosts: Vec<HostStatus>,
}

/// One GitHub and L1 Git's sign-in to it.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct HostStatus {
    /// The name remotes and requests use for it.
    pub host: String,
    /// Where its pages are, with a trailing slash.
    pub web: String,
    /// A GitHub Enterprise Server, which the user added and can remove.
    pub enterprise: bool,
    pub github: GitHubStatus,
    /// Whether L1 Git can sign in to it through a browser.
    pub device_sign_in: bool,
    /// Present while a browser sign-in waits for the user.
    pub device_code: Option<DevicePrompt>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DevicePrompt {
    pub session: String,
    pub user_code: String,
    pub verification_uri: String,
    pub expires_in_ms: u64,
    /// Rust asks GitHub no sooner, so an earlier `devicePoll` only answers
    /// with the status.
    pub poll_after_ms: u64,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum GitHubStatus {
    /// `ended` says why the last connection ended without the user
    /// disconnecting. It lives in memory until the next connect or disconnect.
    NotConnected {
        ended: Option<Ended>,
    },
    Connected(ConnectionView),
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ConnectionView {
    pub login: String,
    pub api: String,
    pub method: Method,
    pub access: Access,
    /// Unix seconds.
    pub connected_at: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Method {
    Gh,
    Device,
}

/// What the token can read.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Access {
    /// A classic or OAuth token with the `repo` scope.
    Private,
    /// A classic or OAuth token without `repo`: public repositories only.
    PublicOnly,
    /// No scope list, as for fine-grained tokens: the token's own settings
    /// decide per repository.
    PerRepository,
}

impl Access {
    pub(crate) fn from_scopes(scopes: Option<&str>) -> Access {
        match scopes.map(str::trim) {
            None | Some("") => Access::PerRepository,
            Some(list) if list.split(',').any(|scope| scope.trim() == "repo") => Access::Private,
            Some(_) => Access::PublicOnly,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Ended {
    pub login: Option<String>,
    pub reason: EndReason,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum EndReason {
    /// GitHub answered 401 to the saved token.
    Revoked,
    /// The keychain no longer holds the token `host.json` names.
    TokenMissing,
    /// `host.json` could not be read at startup.
    Unreadable,
}

/// Every state the GitHub CLI can be in. The consent dialog renders each.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum GhProbe {
    /// Neither on PATH nor in a known install directory.
    Missing,
    /// gh predates `auth status --json`.
    Outdated,
    /// gh has no stored account for this host. An account that gh reads from
    /// an environment variable does not count.
    SignedOut,
    /// gh's active account has a token GitHub refuses.
    Broken {
        login: Login,
    },
    Failed {
        detail: String,
    },
    /// `path` is the gh L1 Git will ask, shown in the consent dialog.
    Ready {
        login: Login,
        access: Access,
        path: String,
    },
}

/// `{kind, ...fields, message, status}`.
#[derive(Debug, Serialize)]
pub struct HostError {
    #[serde(flatten)]
    pub kind: ErrorKind,
    pub message: String,
    pub status: Status,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum ErrorKind {
    GhMissing,
    GhOutdated,
    GhSignedOut,
    /// GitHub says the token belongs to someone other than the account the
    /// user consented to.
    GhAccountChanged {
        expected: String,
        found: String,
    },
    GhFailed,
    /// GitHub refused the token being connected.
    Rejected,
    /// A saved token stopped working, so the connection is gone and
    /// `status.github.ended` says why.
    SignedOut,
    NotConnected,
    RateLimited {
        /// Unix seconds.
        reset_at: Option<u64>,
    },
    Unreachable,
    /// The request left this machine and no answer came back, so GitHub may
    /// or may not have acted on it.
    Unanswered,
    GitHubFailed {
        http_status: u16,
    },
    Keychain {
        problem: KeychainProblem,
    },
    /// GitHub answers the same for something that is gone and something this
    /// sign-in cannot read.
    NotFound,
    /// The token works, but not for this organization until the user
    /// authorizes it at `url`.
    SsoRequired {
        url: String,
    },
    /// `host.json` could not be written, or `drafts.json` could not be read
    /// or written.
    Storage,
    /// The task running the request died, or its sign-in ended, before GitHub
    /// answered.
    Interrupted,
    /// No OAuth client ID for this host, so it cannot sign in through a
    /// browser.
    DeviceUnavailable,
    DeviceExpired,
    /// The user declined the sign-in on GitHub.
    DeviceDenied,
    /// The address or client ID given to add a host can't be used, or the
    /// host is already in Hosts.
    InvalidHost,
    /// No GitHub by that name is in Hosts, so nothing was sent.
    UnknownHost,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum KeychainProblem {
    /// Locked, or the user denied L1 Git at the system prompt.
    Locked,
    /// No usable store, such as a Linux session without a Secret Service.
    Unavailable,
}

#[derive(Debug)]
pub(crate) struct Failure {
    pub(crate) kind: ErrorKind,
    pub(crate) message: String,
}

impl Failure {
    pub(crate) fn new(kind: ErrorKind, message: impl Into<String>) -> Failure {
        Failure {
            kind,
            message: message.into(),
        }
    }

    pub(crate) fn with(self, status: Status) -> HostError {
        HostError {
            kind: self.kind,
            message: self.message,
            status,
        }
    }
}

#[cfg(test)]
mod tests {
    use serde_json::{Value, json};

    use super::*;

    fn login(raw: &str) -> Login {
        Login::try_from(raw.to_owned()).unwrap()
    }

    fn json(value: impl Serialize) -> Value {
        serde_json::to_value(value).unwrap()
    }

    fn github_com(github: GitHubStatus, device_code: Option<DevicePrompt>) -> HostStatus {
        HostStatus {
            host: "github.com".to_owned(),
            web: "https://github.com/".to_owned(),
            enterprise: false,
            github,
            device_sign_in: device_code.is_some(),
            device_code,
        }
    }

    #[test]
    fn response_shapes() {
        let signed_out = Status {
            revision: 7,
            hosts: vec![github_com(
                GitHubStatus::NotConnected { ended: None },
                Some(DevicePrompt {
                    session: "1".to_owned(),
                    user_code: "WDJB-MJHT".to_owned(),
                    verification_uri: "https://github.com/login/device".to_owned(),
                    expires_in_ms: 899_000,
                    poll_after_ms: 5_000,
                }),
            )],
        };
        let connected = Status {
            revision: 8,
            hosts: vec![
                github_com(GitHubStatus::NotConnected { ended: None }, None),
                HostStatus {
                    host: "ghe.example.com".to_owned(),
                    web: "https://ghe.example.com/".to_owned(),
                    enterprise: true,
                    github: GitHubStatus::Connected(ConnectionView {
                        login: "octo".to_owned(),
                        api: "https://ghe.example.com/api/v3/".to_owned(),
                        method: Method::Device,
                        access: Access::PublicOnly,
                        connected_at: 1,
                    }),
                    device_sign_in: false,
                    device_code: None,
                },
            ],
        };
        assert_eq!(
            json(Response {
                answer: Answer::ProbeGh(GhProbe::Ready {
                    login: login("octo"),
                    access: Access::Private,
                    path: "/opt/homebrew/bin/gh".to_owned(),
                }),
                status: signed_out,
            }),
            json!({
                "op": "probeGh",
                "data": {"kind": "ready", "login": "octo", "access": "private", "path": "/opt/homebrew/bin/gh"},
                "status": {"revision": 7, "hosts": [{
                    "host": "github.com", "web": "https://github.com/", "enterprise": false,
                    "github": {"kind": "notConnected", "ended": null}, "deviceSignIn": true, "deviceCode": {
                        "session": "1", "userCode": "WDJB-MJHT", "verificationUri": "https://github.com/login/device",
                        "expiresInMs": 899_000, "pollAfterMs": 5_000,
                    },
                }]},
            })
        );
        assert_eq!(
            json(Response {
                answer: Answer::Disconnect,
                status: connected,
            }),
            json!({
                "op": "disconnect",
                "status": {"revision": 8, "hosts": [
                    {"host": "github.com", "web": "https://github.com/", "enterprise": false,
                     "github": {"kind": "notConnected", "ended": null}, "deviceSignIn": false, "deviceCode": null},
                    {"host": "ghe.example.com", "web": "https://ghe.example.com/", "enterprise": true, "github": {
                        "kind": "connected", "login": "octo", "api": "https://ghe.example.com/api/v3/",
                        "method": "device", "access": "publicOnly", "connectedAt": 1,
                    }, "deviceSignIn": false, "deviceCode": null},
                ]},
            })
        );
        let error = |kind: ErrorKind| {
            json(HostError {
                kind,
                message: "Sentence.".to_owned(),
                status: Status {
                    revision: 9,
                    hosts: vec![github_com(
                        GitHubStatus::NotConnected {
                            ended: Some(Ended {
                                login: Some("octo".to_owned()),
                                reason: EndReason::TokenMissing,
                            }),
                        },
                        None,
                    )],
                },
            })
        };
        let status = json!({"revision": 9, "hosts": [{
            "host": "github.com", "web": "https://github.com/", "enterprise": false,
            "github": {"kind": "notConnected", "ended": {"login": "octo", "reason": "tokenMissing"}},
            "deviceSignIn": false, "deviceCode": null,
        }]});
        assert_eq!(
            error(ErrorKind::GhAccountChanged {
                expected: "octo".to_owned(),
                found: "hubot".to_owned()
            }),
            json!({"kind": "ghAccountChanged", "expected": "octo", "found": "hubot", "message": "Sentence.", "status": status})
        );
        assert_eq!(
            error(ErrorKind::RateLimited { reset_at: Some(5) }),
            json!({"kind": "rateLimited", "resetAt": 5, "message": "Sentence.", "status": status})
        );
        assert_eq!(
            error(ErrorKind::GitHubFailed { http_status: 502 }),
            json!({"kind": "gitHubFailed", "httpStatus": 502, "message": "Sentence.", "status": status})
        );
        assert_eq!(
            error(ErrorKind::Keychain {
                problem: KeychainProblem::Locked
            }),
            json!({"kind": "keychain", "problem": "locked", "message": "Sentence.", "status": status})
        );
        assert_eq!(
            error(ErrorKind::SignedOut),
            json!({"kind": "signedOut", "message": "Sentence.", "status": status})
        );
        assert_eq!(
            error(ErrorKind::DeviceExpired),
            json!({"kind": "deviceExpired", "message": "Sentence.", "status": status})
        );
        assert_eq!(
            error(ErrorKind::UnknownHost),
            json!({"kind": "unknownHost", "message": "Sentence.", "status": status})
        );
    }

    #[test]
    fn requests_reject_unknown_ops_and_fields() {
        let parse = |value: Value| serde_json::from_value::<Request>(value);
        let repository =
            |owner: &str, repo: &str| json!({"host": "github.com", "owner": owner, "repo": repo});
        let app = repository("octo", "app");
        let pulls = |owner: &str, repo: &str, list: &str| json!({"op": "pullRequests", "repository": repository(owner, repo), "list": list});
        assert!(matches!(
            parse(json!({"op": "status"})),
            Ok(Request::Status {})
        ));
        assert!(matches!(
            parse(json!({"op": "connectGh", "host": "github.com", "login": "octo"})),
            Ok(Request::ConnectGh { host, login }) if login.as_str() == "octo" && host.as_str() == "github.com"
        ));
        assert!(matches!(
            parse(json!({"op": "devicePoll", "host": "GHE.Example.com", "session": "1"})),
            Ok(Request::DevicePoll { host, session }) if session == "1" && host.as_str() == "ghe.example.com"
        ));
        assert!(matches!(
            parse(json!({"op": "addHost", "url": "https://ghe.example.com"})),
            Ok(Request::AddHost { url, client_id: None }) if url == "https://ghe.example.com"
        ));
        assert!(matches!(
            parse(json!({"op": "addHost", "url": "https://ghe.example.com", "clientId": "Ov23liFAKEFAKEFAKE00"})),
            Ok(Request::AddHost { client_id: Some(id), .. }) if id == "Ov23liFAKEFAKEFAKE00"
        ));
        assert!(matches!(
            parse(json!({"op": "removeHost", "host": "ghe.example.com"})),
            Ok(Request::RemoveHost { host }) if host.as_str() == "ghe.example.com"
        ));
        assert!(parse(pulls("octo", "app-2.x_y", "recentlyMerged")).is_ok());
        assert!(matches!(
            parse(json!({"op": "write", "asLogin": "octo", "repository": app, "number": 1, "attempt": "a-1", "write": {"kind": "unresolve", "thread": "T_1"}, "drafts": []})),
            Ok(Request::Write { as_login, .. }) if as_login.as_str() == "octo"
        ));
        assert!(matches!(
            parse(json!({"op": "openPullContext", "repository": app, "head": "fix"})),
            Ok(Request::OpenPullContext { head, .. }) if head == "fix"
        ));
        assert!(matches!(
            parse(json!({"op": "openPull", "asLogin": "octo", "repository": app, "open": {
                "repositoryId": "R_1", "base": "main", "head": "fix", "title": "Fix", "body": "", "draft": true,
            }})),
            Ok(Request::OpenPull { as_login, .. }) if as_login.as_str() == "octo"
        ));
        for refused in [
            json!({"op": "status", "extra": 1}),
            json!({"op": "connectGh", "host": "github.com", "login": "-x"}),
            json!({"op": "connectGh", "host": "github.com"}),
            json!({"op": "connectGh", "login": "octo"}),
            json!({"op": "connectGh", "host": "github.com", "login": "octo", "token": "gho_x"}),
            json!({"op": "probeGh"}),
            json!({"op": "probeGh", "host": "github.com:443"}),
            json!({"op": "probeGh", "host": "https://github.com"}),
            json!({"op": "probeGh", "host": ""}),
            json!({"op": "verify", "host": "github.com", "extra": 1}),
            json!({"op": "deviceStart", "host": "github.com", "clientId": "x"}),
            json!({"op": "devicePoll", "host": "github.com"}),
            json!({"op": "deviceCancel", "host": "github.com", "session": 1}),
            json!({"op": "addHost"}),
            json!({"op": "addHost", "url": "https://ghe.example.com", "client_id": "x"}),
            json!({"op": "removeHost"}),
            pulls("octo", "app", "closed"),
            pulls("octo", "app extra", "open"),
            pulls("octo\"", "app", "open"),
            pulls("octo", "..", "open"),
            pulls("", "app", "open"),
            json!({"op": "pullRequests", "repository": {"owner": "octo", "repo": "app"}, "list": "open"}),
            json!({"op": "pullRequests", "repository": {"host": "a b", "owner": "octo", "repo": "app"}, "list": "open"}),
            json!({"op": "pullRequest", "repository": app, "number": -1}),
            json!({"op": "pullRequest", "repository": app, "number": "1"}),
            json!({"op": "pullRequests", "repository": {"host": "github.com", "owner": "octo", "repo": "app", "extra": 1}, "list": "open"}),
            json!({"op": "write", "as_login": "octo", "repository": app, "number": 1, "attempt": "a-1", "write": {"kind": "resolve", "thread": "T_1"}, "drafts": []}),
            json!({"op": "write", "asLogin": "octo", "repository": app, "number": 1, "attempt": "a-1", "write": {"kind": "resolve", "thread": "T_1", "extra": 1}, "drafts": []}),
            json!({"op": "write", "asLogin": "octo", "repository": app, "number": 1, "attempt": "a-1", "write": {"kind": "mutation", "query": "mutation { x }"}, "drafts": []}),
            json!({"op": "write", "asLogin": "octo", "repository": app, "number": 1, "attempt": "a-1", "write": {"kind": "merge", "pull": "PR_1", "expectedHead": "main", "method": "squash", "headline": null, "body": null}, "drafts": []}),
            json!({"op": "write", "asLogin": "octo", "repository": app, "number": 1, "attempt": "a 1", "write": {"kind": "resolve", "thread": "T_1"}, "drafts": []}),
            json!({"op": "check", "asLogin": "octo", "repository": app, "number": 1, "attempt": "a-1"}),
            json!({"op": "openPullContext", "repository": app}),
            json!({"op": "openPull", "asLogin": "octo", "repository": app, "open": {
                "repositoryId": "R 1", "base": "main", "head": "fix", "title": "Fix", "body": "", "draft": false,
            }}),
            json!({"op": "openPull", "asLogin": "octo", "repository": app, "open": {
                "repositoryId": "R_1", "base": "main", "head": "fix", "title": "Fix", "body": "", "draft": false, "maintainerCanModify": true,
            }}),
        ] {
            assert!(parse(refused.clone()).is_err(), "{refused}");
        }
    }
}
