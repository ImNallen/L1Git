//! L1 Git's side of GitHub. Build one `Hosts` and send it `Request`s with
//! `run`. Every reply, error or not, carries the current `Status`, so a screen
//! that mirrors it is always current. Tokens never leave this crate.

mod connect;
mod device;
mod drafts;
mod gh;
mod github;
mod graphql;
mod hosts;
mod process;
mod pulls;
mod state;
mod vault;
mod wire;
mod writes;

#[cfg(all(test, unix))]
#[path = "../tests/support/mod.rs"]
#[allow(dead_code)]
mod support;
#[cfg(all(test, unix))]
mod tests;

use std::path::PathBuf;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use drafts::BookKey;
use gh::Gh;
use github::Http;
use state::{Revision, Saved, State, Unreadable};
use vault::Vault;
use wire::Failure;

pub use device::ClientId;
pub use github::{Endpoints, HostName, Login};
pub use hosts::Hosts;
pub use wire::{
    Access, Answer, ConnectionView, DevicePrompt, EndReason, Ended, ErrorKind, GhProbe,
    GitHubStatus, HostError, HostStatus, KeychainProblem, Method, Request, Response, Status,
};

pub struct HostConfig {
    /// Where `host.json` and `enterprise.json` live.
    pub dir: PathBuf,
    pub vault: VaultChoice,
    pub gh: GhChoice,
    /// github.com's. A loopback fixture here lets GitHub Enterprise Servers
    /// be loopback fixtures too.
    pub github: Endpoints,
    /// github.com's OAuth app.
    pub client_id: Option<ClientId>,
}

pub enum VaultChoice {
    /// The macOS login keychain, Windows Credential Manager, or a Secret
    /// Service elsewhere. Give each binary its own `service`, so two binaries
    /// never share one item.
    System { service: String },
    /// Process memory, for tests.
    Memory,
}

#[derive(Clone)]
pub enum GhChoice {
    /// PATH, then the install directories a desktop launch leaves off PATH.
    Search,
    At(PathBuf),
}

/// What every GitHub's `Host` shares: one keychain, one gh, one count of
/// changes.
#[derive(Clone)]
pub(crate) struct Shared {
    vault: Arc<dyn Vault>,
    gh: GhChoice,
    revision: Arc<Revision>,
}

/// Where one GitHub lives, and what L1 Git calls it.
pub(crate) struct Place {
    name: HostName,
    enterprise: bool,
    /// Holds its `host.json` and `drafts.json`.
    dir: PathBuf,
    endpoints: Endpoints,
    /// The name gh keeps its sign-in under.
    gh_hostname: String,
    client_id: Option<ClientId>,
}

/// Owns one GitHub's connection, its token, and every call to it.
pub(crate) struct Host {
    name: HostName,
    enterprise: bool,
    file: PathBuf,
    endpoints: Endpoints,
    gh: Gh,
    vault: Arc<dyn Vault>,
    http: Http,
    client_id: Option<ClientId>,
    revision: Arc<Revision>,
    writer: Mutex<()>,
    state: Mutex<State>,
}

impl Host {
    /// Reads `host.json` and nothing else, so opening a host never prompts
    /// for the keychain or waits on the network.
    fn open(place: Place, shared: &Shared) -> Host {
        let file = place.dir.join("host.json");
        let (saved, ended) = match Saved::load(&file) {
            Ok(saved) => (saved, None),
            Err(Unreadable) => (
                Saved::default(),
                Some(Ended {
                    login: None,
                    reason: EndReason::Unreadable,
                }),
            ),
        };
        Host {
            name: place.name,
            enterprise: place.enterprise,
            http: Http::new(!place.endpoints.api().is_loopback()),
            file,
            endpoints: place.endpoints,
            gh: Gh::new(shared.gh.clone(), place.gh_hostname),
            vault: Arc::clone(&shared.vault),
            client_id: place.client_id,
            revision: Arc::clone(&shared.revision),
            writer: Mutex::new(()),
            state: Mutex::new(State {
                saved,
                ended,
                device: None,
                retired: false,
            }),
        }
    }

    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// Synchronous, like `l1_git_core::run`, so call it off any async runtime.
#[allow(
    clippy::result_large_err,
    reason = "a HostError is built once per request, here, and never propagated"
)]
pub fn run(hosts: &Hosts, request: Request) -> Result<Response, HostError> {
    let outcome = answer(hosts, request);
    let status = hosts.status();
    match outcome {
        Ok(answer) => Ok(Response { answer, status }),
        Err(failure) => Err(failure.with(status)),
    }
}

fn answer(hosts: &Hosts, request: Request) -> Result<Answer, Failure> {
    Ok(match request {
        Request::Status {} => Answer::Status,
        Request::AddHost { url, client_id } => {
            hosts.add(&url, client_id.as_deref())?;
            Answer::AddHost
        }
        Request::RemoveHost { host } => {
            hosts.remove(&host)?;
            Answer::RemoveHost
        }
        Request::ProbeGh { host } => Answer::ProbeGh(hosts.get(&host)?.probe_gh()),
        Request::ConnectGh { host, login } => {
            hosts.get(&host)?.connect_gh(login)?;
            Answer::ConnectGh
        }
        Request::Disconnect { host } => {
            hosts.get(&host)?.disconnect()?;
            Answer::Disconnect
        }
        Request::Verify { host } => {
            hosts.get(&host)?.verify()?;
            Answer::Verify
        }
        Request::DeviceStart { host } => {
            hosts.get(&host)?.device_start()?;
            Answer::DeviceStart
        }
        Request::DevicePoll { host, session } => {
            hosts.get(&host)?.device_poll(&session)?;
            Answer::DevicePoll
        }
        Request::DeviceCancel { host, session } => {
            hosts.get(&host)?.device_cancel(&session)?;
            Answer::DeviceCancel
        }
        Request::PullRequests { repository, list } => {
            let (host, repository) = repository.split();
            let read = hosts
                .get(&host)?
                .with_github(|github| github.pull_requests(&repository, list))?;
            Answer::PullRequests(read.value)
        }
        Request::PullRequest { repository, number } => {
            let (host, repository) = repository.split();
            let read = hosts
                .get(&host)?
                .with_github(|github| github.pull_request(&repository, number))?;
            Answer::PullRequest(Box::new(read.value))
        }
        Request::Drafts {
            login,
            repository,
            number,
            change,
        } => {
            let (host, repository) = repository.split();
            let key = BookKey {
                login,
                repository,
                number,
            };
            Answer::Drafts(hosts.get(&host)?.drafts(&key, change)?)
        }
        Request::Write {
            as_login,
            repository,
            number,
            attempt,
            write,
            drafts,
        } => {
            let (host, repository) = repository.split();
            let key = BookKey {
                login: as_login,
                repository,
                number,
            };
            Answer::Write(hosts.get(&host)?.write(&key, attempt, write, &drafts))
        }
        Request::SendAgain {
            as_login,
            repository,
            number,
            attempt,
        } => {
            let (host, repository) = repository.split();
            let key = BookKey {
                login: as_login,
                repository,
                number,
            };
            Answer::SendAgain(hosts.get(&host)?.send_again(&key, &attempt))
        }
        Request::Check {
            as_login,
            repository,
            number,
        } => {
            let (host, repository) = repository.split();
            let key = BookKey {
                login: as_login,
                repository,
                number,
            };
            Answer::Check(hosts.get(&host)?.check(&key)?)
        }
        Request::OpenPullContext { repository, head } => {
            let (host, repository) = repository.split();
            Answer::OpenPullContext(hosts.get(&host)?.open_context(&repository, &head)?)
        }
        Request::OpenPull {
            as_login,
            repository,
            open,
        } => {
            let (host, repository) = repository.split();
            Answer::OpenPull(hosts.get(&host)?.open_pull(&as_login, &repository, &open))
        }
    })
}
