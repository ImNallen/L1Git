//! Every GitHub L1 Git signs in to: github.com, and each GitHub Enterprise
//! Server the user added. Each is a `Host` of its own, with its own folder and
//! keychain item, so this only keeps the list and routes requests by name.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::{fs, io};

use serde::{Deserialize, Serialize};

use crate::github::EnterpriseUrl;
use crate::state::Revision;
use crate::vault::{MemoryVault, SystemVault, Vault};
use crate::wire::{ErrorKind, Failure, HostError, Status};
use crate::{ClientId, Endpoints, Host, HostConfig, HostName, Place, Shared, VaultChoice};

const VERSION: u8 = 1;

pub struct Hosts {
    dir: PathBuf,
    shared: Shared,
    /// Whether github.com is a loopback fixture, which lets a GitHub
    /// Enterprise Server be one too.
    fixture: bool,
    github: Arc<Host>,
    enterprise: Mutex<Vec<Enterprise>>,
    /// Held while the list changes, so two changes in this process never save
    /// over each other. `enterprise.lock` does the same across processes.
    changing: Mutex<()>,
}

#[derive(Clone)]
struct Enterprise {
    url: EnterpriseUrl,
    client_id: Option<ClientId>,
    host: Arc<Host>,
}

/// `enterprise.json`: what the user typed to add each server, in order.
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct File {
    version: u8,
    hosts: Vec<Entry>,
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Entry {
    url: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    client_id: Option<String>,
}

impl Hosts {
    /// Reads `host.json` and `enterprise.json` and nothing else, so building
    /// hosts never prompts for the keychain or waits on the network.
    pub fn new(config: HostConfig) -> Hosts {
        let vault: Arc<dyn Vault> = match config.vault {
            VaultChoice::System { service } => Arc::new(SystemVault::new(service)),
            VaultChoice::Memory => Arc::new(MemoryVault::default()),
        };
        Hosts::with_vault(
            config.dir,
            config.github,
            config.gh,
            vault,
            config.client_id,
        )
    }

    pub(crate) fn with_vault(
        dir: PathBuf,
        github: Endpoints,
        gh: crate::GhChoice,
        vault: Arc<dyn Vault>,
        client_id: Option<ClientId>,
    ) -> Hosts {
        let shared = Shared {
            vault,
            gh,
            revision: Arc::new(Revision::new()),
        };
        let fixture = github.api().is_loopback();
        let github = Arc::new(Host::open(
            Place {
                name: HostName::github_com(),
                enterprise: false,
                dir: dir.clone(),
                endpoints: github,
                gh_hostname: "github.com".to_owned(),
                client_id,
            },
            &shared,
        ));
        let enterprise = load(&dir, fixture)
            .into_iter()
            .map(|(url, client_id)| Enterprise {
                host: Arc::new(open(&dir, &url, client_id.clone(), &shared)),
                url,
                client_id,
            })
            .collect();
        Hosts {
            dir,
            shared,
            fixture,
            github,
            enterprise: Mutex::new(enterprise),
            changing: Mutex::new(()),
        }
    }

    /// For a transport whose blocking task died before `run` answered.
    pub fn interrupted(&self) -> HostError {
        Failure::new(
            ErrorKind::Interrupted,
            "L1 Git stopped before GitHub answered. Try again.",
        )
        .with(self.status())
    }

    fn list(&self) -> MutexGuard<'_, Vec<Enterprise>> {
        self.enterprise
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }

    /// The revision is read first, so whatever the hosts say is at least as
    /// new as it.
    pub(crate) fn status(&self) -> Status {
        let revision = self.shared.revision.get();
        let enterprise: Vec<Arc<Host>> = self
            .list()
            .iter()
            .map(|entry| Arc::clone(&entry.host))
            .collect();
        Status {
            revision,
            hosts: std::iter::once(&self.github)
                .chain(&enterprise)
                .map(|host| host.status())
                .collect(),
        }
    }

    pub(crate) fn get(&self, name: &HostName) -> Result<Arc<Host>, Failure> {
        if *name == HostName::github_com() {
            return Ok(Arc::clone(&self.github));
        }
        self.list()
            .iter()
            .find(|entry| entry.url.name() == *name)
            .map(|entry| Arc::clone(&entry.host))
            .ok_or_else(|| {
                Failure::new(
                    ErrorKind::UnknownHost,
                    format!("{name} is not in Hosts. Add it in Settings › Hosts."),
                )
            })
    }

    /// Another copy of L1 Git may share this folder, so a change takes
    /// `enterprise.lock` and starts from the list on disk, keeping the other
    /// copy's servers rather than saving over them.
    fn change(&self) -> Result<(MutexGuard<'_, ()>, fs::File), Failure> {
        let changing = lock(&self.changing);
        let held = (|| {
            fs::create_dir_all(&self.dir)?;
            let file = fs::OpenOptions::new()
                .create(true)
                .truncate(false)
                .write(true)
                .open(self.dir.join("enterprise.lock"))?;
            file.lock()?;
            Ok::<_, io::Error>(file)
        })()
        .map_err(|_| unsaved())?;
        let mut list = self.list();
        let next: Vec<Enterprise> = load(&self.dir, self.fixture)
            .into_iter()
            .map(|(url, client_id)| {
                list.iter()
                    .find(|entry| entry.url.name() == url.name())
                    .cloned()
                    .unwrap_or_else(|| Enterprise {
                        host: Arc::new(open(&self.dir, &url, client_id.clone(), &self.shared)),
                        url,
                        client_id,
                    })
            })
            .collect();
        let names = |list: &[Enterprise]| {
            list.iter()
                .map(|entry| entry.url.name())
                .collect::<Vec<_>>()
        };
        if names(&next) != names(&list) {
            *list = next;
            self.shared.revision.bump();
        }
        Ok((changing, held))
    }

    pub(crate) fn add(&self, url: &str, client_id: Option<&str>) -> Result<(), Failure> {
        let _changing = self.change()?;
        let invalid = |message: String| Failure::new(ErrorKind::InvalidHost, message);
        let url = EnterpriseUrl::parse(url, self.fixture).map_err(invalid)?;
        let name = url.name();
        if self.get(&name).is_ok() {
            return Err(invalid(format!("{name} is already in Hosts.")));
        }
        let client_id = client_id
            .map(ClientId::parse)
            .transpose()
            .map_err(invalid)?;
        let mut next = self.list().clone();
        next.push(Enterprise {
            host: Arc::new(open(&self.dir, &url, client_id.clone(), &self.shared)),
            url,
            client_id,
        });
        self.save(&next)?;
        *self.list() = next;
        self.shared.revision.bump();
        Ok(())
    }

    /// Signs out first, so a token is never left behind for a host that is
    /// gone. Its folder goes last, and a folder that stays is harmless.
    pub(crate) fn remove(&self, name: &HostName) -> Result<(), Failure> {
        if *name == HostName::github_com() {
            return Err(Failure::new(
                ErrorKind::InvalidHost,
                "github.com is always in Hosts. Disconnect it instead.",
            ));
        }
        let _changing = self.change()?;
        let mut next = self.list().clone();
        let Some(index) = next.iter().position(|entry| entry.url.name() == *name) else {
            return Ok(());
        };
        let removed = next.remove(index);
        removed.host.retire(|| self.save(&next))?;
        *self.list() = next;
        self.shared.revision.bump();
        let _ = fs::remove_dir_all(folder(&self.dir, name));
        Ok(())
    }

    fn save(&self, list: &[Enterprise]) -> Result<(), Failure> {
        let file = File {
            version: VERSION,
            hosts: list
                .iter()
                .map(|entry| Entry {
                    url: entry.url.display(),
                    client_id: entry.client_id.as_ref().map(|id| id.as_str().to_owned()),
                })
                .collect(),
        };
        write(&self.dir.join("enterprise.json"), &file).map_err(|_| unsaved())
    }
}

fn unsaved() -> Failure {
    Failure::new(
        ErrorKind::Storage,
        "L1 Git could not save its list of hosts. Check that its configuration folder is writable, then try again.",
    )
}

fn lock(mutex: &Mutex<()>) -> MutexGuard<'_, ()> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// A server's own `host.json` and `drafts.json`, apart from github.com's.
fn folder(dir: &Path, name: &HostName) -> PathBuf {
    dir.join("hosts").join(name.as_str())
}

fn open(dir: &Path, url: &EnterpriseUrl, client_id: Option<ClientId>, shared: &Shared) -> Host {
    let name = url.name();
    Host::open(
        Place {
            dir: folder(dir, &name),
            name,
            enterprise: true,
            endpoints: Endpoints::enterprise(url),
            gh_hostname: url.authority(),
            client_id,
        },
        shared,
    )
}

/// An unreadable list starts empty. The servers' folders and keychain items
/// stay, so adding a server again picks its sign-in back up.
fn load(dir: &Path, fixture: bool) -> Vec<(EnterpriseUrl, Option<ClientId>)> {
    fs::read(dir.join("enterprise.json"))
        .ok()
        .and_then(|bytes| serde_json::from_slice::<File>(&bytes).ok())
        .filter(|file| file.version == VERSION)
        .map(|file| file.hosts)
        .unwrap_or_default()
        .into_iter()
        .filter_map(|entry| {
            let url = EnterpriseUrl::parse(&entry.url, fixture).ok()?;
            let client_id = match entry.client_id {
                Some(id) => Some(ClientId::parse(&id).ok()?),
                None => None,
            };
            Some((url, client_id))
        })
        .collect()
}

fn write(path: &Path, file: &File) -> io::Result<()> {
    if let Some(dir) = path.parent() {
        fs::create_dir_all(dir)?;
    }
    let temporary = path.with_extension("tmp");
    fs::write(&temporary, serde_json::to_vec(file)?)?;
    fs::rename(temporary, path)
}
