use std::collections::HashMap;
use std::fs;
use std::path::Path;
use std::sync::{Arc, Mutex};

use serde_json::{Value, json};

use crate::github::{ApiBase, ApiError, Verified};
use crate::support::{FakeGh, FakeGitHub, Reply};
use crate::vault::{Token, Vault};
use crate::wire::Failure;
use crate::*;

type Hook = Box<dyn FnOnce() + Send>;

#[derive(Default)]
struct RecordingVault {
    items: Mutex<HashMap<String, String>>,
    calls: Mutex<Vec<&'static str>>,
    failing: Mutex<HashMap<&'static str, KeychainProblem>>,
    during_replace: Mutex<Option<Hook>>,
}

impl RecordingVault {
    fn call(&self, name: &'static str) -> Result<(), KeychainProblem> {
        self.calls.lock().unwrap().push(name);
        self.failing
            .lock()
            .unwrap()
            .get(name)
            .copied()
            .map_or(Ok(()), Err)
    }

    fn fail(&self, name: &'static str, problem: KeychainProblem) {
        self.failing.lock().unwrap().insert(name, problem);
    }

    fn heal(&self) {
        self.failing.lock().unwrap().clear();
    }

    fn during_replace(&self, hook: impl FnOnce() + Send + 'static) {
        *self.during_replace.lock().unwrap() = Some(Box::new(hook));
    }

    fn tokens(&self) -> Vec<String> {
        self.items.lock().unwrap().values().cloned().collect()
    }

    fn calls(&self) -> Vec<&'static str> {
        self.calls.lock().unwrap().clone()
    }
}

impl Vault for Arc<RecordingVault> {
    fn open(&self) -> Result<(), KeychainProblem> {
        self.call("open")
    }

    fn read(&self, api: &ApiBase) -> Result<Option<Token>, KeychainProblem> {
        self.call("read")?;
        Ok(self
            .items
            .lock()
            .unwrap()
            .get(api.as_str())
            .and_then(|secret| Token::parse(secret)))
    }

    fn replace(&self, api: &ApiBase, token: &Token) -> Result<(), KeychainProblem> {
        self.call("replace")?;
        if let Some(hook) = self.during_replace.lock().unwrap().take() {
            hook();
        }
        self.items
            .lock()
            .unwrap()
            .insert(api.as_str().to_owned(), token.expose().to_owned());
        Ok(())
    }

    fn delete_if_present(&self, api: &ApiBase) -> Result<(), KeychainProblem> {
        self.call("delete")?;
        self.items.lock().unwrap().remove(api.as_str());
        Ok(())
    }
}

struct Fixture {
    dir: tempfile::TempDir,
    vault: Arc<RecordingVault>,
    gh: FakeGh,
    github: FakeGitHub,
    hosts: Hosts,
    /// github.com's, in `hosts`.
    host: Arc<Host>,
}

impl Fixture {
    fn new() -> Fixture {
        let dir = tempfile::tempdir().unwrap();
        let vault = Arc::new(RecordingVault::default());
        let gh = FakeGh::new("signed-in");
        let github = FakeGitHub::start();
        let hosts = open(dir.path(), &vault, &gh, &github);
        let host = hosts.get(&HostName::github_com()).unwrap();
        Fixture {
            dir,
            vault,
            gh,
            github,
            hosts,
            host,
        }
    }

    fn restart(&self) -> Hosts {
        open(self.dir.path(), &self.vault, &self.gh, &self.github)
    }

    fn connect(&self, token: &str, login: &str) -> Result<(), Failure> {
        let host = &self.host;
        host.commit(
            &host.lock_writes(),
            Verified::assume(token, login, 1, Access::Private),
        )
    }

    fn file(&self) -> Value {
        file(self.dir.path())
    }
}

fn open(dir: &Path, vault: &Arc<RecordingVault>, gh: &FakeGh, github: &FakeGitHub) -> Hosts {
    Hosts::with_vault(
        dir.to_owned(),
        Endpoints::loopback(&github.url()).unwrap(),
        GhChoice::At(gh.path()),
        Arc::new(Arc::clone(vault)),
        None,
    )
}

fn github_com(hosts: &Hosts) -> Arc<Host> {
    hosts.get(&HostName::github_com()).unwrap()
}

fn disconnect() -> Request {
    Request::Disconnect {
        host: HostName::github_com(),
    }
}

fn verify() -> Request {
    Request::Verify {
        host: HostName::github_com(),
    }
}

fn file(dir: &Path) -> Value {
    fs::read(dir.join("host.json"))
        .map(|bytes| serde_json::from_slice(&bytes).unwrap())
        .unwrap_or(Value::Null)
}

fn saved_logins(file: &Value) -> Vec<String> {
    file["connections"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|connection| connection["login"].as_str().unwrap().to_owned())
        .collect()
}

fn github(hosts: &Hosts) -> Value {
    serde_json::to_value(&hosts.status().hosts[0].github).unwrap()
}

fn connected_as(hosts: &Hosts) -> Option<String> {
    match hosts.status().hosts.remove(0).github {
        GitHubStatus::Connected(view) => Some(view.login),
        GitHubStatus::NotConnected { .. } => None,
    }
}

fn kind(result: Result<Response, HostError>) -> ErrorKind {
    result.expect_err("the request fails").kind
}

#[test]
fn status_never_touches_vault_gh_or_network() {
    let fixture = Fixture::new();
    fixture.connect("gho_one", "octo").unwrap();
    let host = fixture.restart();
    let before = fixture.vault.calls().len();
    for _ in 0..3 {
        let status = run(&host, Request::Status {}).unwrap().status;
        assert!(matches!(status.hosts[0].github, GitHubStatus::Connected(_)));
    }
    assert_eq!(
        fixture.vault.calls().len(),
        before,
        "status read the keychain"
    );
    assert!(fixture.gh.calls().is_empty(), "status ran gh");
    assert!(fixture.github.seen().is_empty(), "status called GitHub");

    let _ = run(&host, verify());
    assert!(
        fixture.vault.calls().len() > before,
        "verify reads the keychain"
    );
    assert_eq!(fixture.github.seen().len(), 1, "verify calls GitHub");
}

#[test]
fn unusable_keychain_fails_before_gh_hands_over_a_token() {
    let fixture = Fixture::new();
    fixture.gh.token("octo", "gho_one");
    fixture.vault.fail("open", KeychainProblem::Unavailable);
    let request =
        serde_json::from_value(json!({"op": "connectGh", "host": "github.com", "login": "octo"}))
            .unwrap();
    assert_eq!(
        kind(run(&fixture.hosts, request)),
        ErrorKind::Keychain {
            problem: KeychainProblem::Unavailable
        }
    );
    assert!(
        !fixture
            .gh
            .calls()
            .iter()
            .any(|call| call.starts_with("auth token")),
        "{:?}",
        fixture.gh.calls()
    );
    assert!(fixture.github.seen().is_empty());
    assert_eq!(fixture.file(), Value::Null, "nothing was saved");
}

#[test]
fn reconnect_writes_the_slot_only_while_no_record_names_it() {
    let fixture = Fixture::new();
    fixture.connect("gho_one", "octo").unwrap();
    let seen = Arc::new(Mutex::new(None));
    let dir = fixture.dir.path().to_owned();
    let during = Arc::clone(&seen);
    fixture
        .vault
        .during_replace(move || *during.lock().unwrap() = Some(saved_logins(&file(&dir))));
    fixture.connect("gho_two", "hubot").unwrap();
    assert_eq!(*seen.lock().unwrap(), Some(Vec::<String>::new()));
    assert_eq!(saved_logins(&fixture.file()), ["hubot"]);
    assert_eq!(fixture.vault.tokens(), ["gho_two"]);
}

#[test]
fn crash_after_vault_write_is_not_connected() {
    let fixture = Fixture::new();
    fixture.connect("gho_one", "octo").unwrap();
    let blocker = fixture.dir.path().join("host.tmp");
    let block = blocker.clone();
    fixture
        .vault
        .during_replace(move || fs::create_dir(block).unwrap());
    let failed = fixture.connect("gho_two", "hubot").unwrap_err();
    assert_eq!(failed.kind, ErrorKind::Storage);
    assert_eq!(connected_as(&fixture.hosts), None);
    assert_eq!(connected_as(&fixture.restart()), None, "a restart agrees");
    assert!(saved_logins(&fixture.file()).is_empty());
    assert_eq!(
        fixture.vault.tokens(),
        ["gho_two"],
        "the orphan sits in the one slot"
    );

    fs::remove_dir(blocker).unwrap();
    fixture.connect("gho_three", "octo").unwrap();
    assert_eq!(connected_as(&fixture.hosts).as_deref(), Some("octo"));
    assert_eq!(
        fixture.vault.tokens(),
        ["gho_three"],
        "the next connect overwrites it"
    );
}

#[test]
fn failed_vault_write_keeps_nothing() {
    let fixture = Fixture::new();
    fixture.connect("gho_one", "octo").unwrap();
    let before = fixture.hosts.status().revision;
    fixture.vault.fail("replace", KeychainProblem::Locked);
    let failed = fixture.connect("gho_two", "octo").unwrap_err();
    assert_eq!(
        failed.kind,
        ErrorKind::Keychain {
            problem: KeychainProblem::Locked
        }
    );
    assert_eq!(connected_as(&fixture.hosts), None);
    assert!(saved_logins(&fixture.file()).is_empty());
    assert!(fixture.hosts.status().revision > before);
}

#[test]
fn disconnect_is_idempotent_and_clears_orphans() {
    let fixture = Fixture::new();
    let api = Endpoints::loopback(&fixture.github.url()).unwrap();
    fixture
        .vault
        .replace(api.api(), &Token::parse("gho_orphan").unwrap())
        .unwrap();
    run(&fixture.hosts, disconnect()).unwrap();
    assert!(fixture.vault.tokens().is_empty());
    run(&fixture.hosts, disconnect()).unwrap();
    assert_eq!(connected_as(&fixture.hosts), None);
}

#[test]
fn disconnect_keychain_failure_still_disconnects() {
    let fixture = Fixture::new();
    fixture.connect("gho_one", "octo").unwrap();
    fixture.vault.fail("delete", KeychainProblem::Locked);
    let failed = run(&fixture.hosts, disconnect()).unwrap_err();
    assert_eq!(
        failed.kind,
        ErrorKind::Keychain {
            problem: KeychainProblem::Locked
        }
    );
    assert_eq!(
        serde_json::to_value(&failed.status.hosts[0].github).unwrap(),
        json!({"kind": "notConnected", "ended": null})
    );
    assert!(saved_logins(&fixture.file()).is_empty());

    fixture.vault.heal();
    run(&fixture.hosts, disconnect()).unwrap();
    assert!(
        fixture.vault.tokens().is_empty(),
        "disconnecting again removes it"
    );
}

#[test]
fn stale_401_cannot_sign_out_a_newer_connection() {
    let fixture = Fixture::new();
    fixture.connect("gho_one", "octo").unwrap();
    let host = &fixture.host;
    let stale = host.with_github(|_| {
        fixture.connect("gho_two", "octo").unwrap();
        Err::<(), _>(ApiError::Unauthorized)
    });
    assert_eq!(stale.unwrap_err().kind, ErrorKind::SignedOut);
    assert_eq!(connected_as(&fixture.hosts).as_deref(), Some("octo"));
    assert_eq!(saved_logins(&fixture.file()), ["octo"]);
    assert_eq!(fixture.vault.tokens(), ["gho_two"]);
}

#[test]
fn a_read_asks_nothing_more_once_its_connection_ended() {
    let fixture = Fixture::new();
    for end in [
        |fixture: &Fixture| drop(run(&fixture.hosts, disconnect()).unwrap()),
        |fixture: &Fixture| fixture.connect("gho_two", "hubot").unwrap(),
    ] {
        fixture.connect("gho_one", "octo").unwrap();
        let seen = std::cell::Cell::new(0);
        let read = fixture.host.with_github(|github| {
            end(&fixture);
            seen.set(fixture.github.seen().len());
            github.user().map(drop)
        });
        assert_eq!(read.unwrap_err().kind, ErrorKind::Interrupted);
        assert_eq!(fixture.github.seen().len(), seen.get());
    }
}

#[test]
fn a_question_is_never_sent_once_its_connection_ended() {
    let fixture = Fixture::new();
    fixture.connect("gho_one", "octo").unwrap();
    let read = fixture.host.with_github(|github| {
        drop(run(&fixture.hosts, disconnect()).unwrap());
        github
            .graphql::<Value>("{ viewer { login } }", json!({}))
            .map(drop)
    });
    assert_eq!(read.unwrap_err().kind, ErrorKind::Interrupted);
    assert!(fixture.github.questions().is_empty());
}

fn open_pull_requests(host: &Hosts) -> ErrorKind {
    let request = json!({"op": "pullRequests", "repository": {"host": "github.com", "owner": "octo", "repo": "app"}, "list": "open"});
    kind(run(host, serde_json::from_value(request).unwrap()))
}

#[test]
fn a_port_nobody_listens_on_is_unreachable() {
    let port = std::net::TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port();
    let fixture = Fixture::new();
    let hosts = Hosts::with_vault(
        fixture.dir.path().to_owned(),
        Endpoints::loopback(&format!("http://127.0.0.1:{port}/")).unwrap(),
        GhChoice::At(fixture.gh.path()),
        Arc::new(Arc::clone(&fixture.vault)),
        None,
    );
    let host = github_com(&hosts);
    host.commit(
        &host.lock_writes(),
        Verified::assume("gho_one", "octo", 1, Access::Private),
    )
    .unwrap();
    assert_eq!(open_pull_requests(&hosts), ErrorKind::Unreachable);
}

#[test]
fn a_question_github_heard_and_never_answered_is_unanswered() {
    let fixture = Fixture::new();
    fixture.connect("gho_one", "octo").unwrap();
    fixture.github.silence();
    assert_eq!(open_pull_requests(&fixture.hosts), ErrorKind::Unanswered);
    assert_eq!(fixture.github.questions().len(), 1, "it was sent once");
}

#[test]
fn missing_token_forgets_with_ended_token_missing() {
    let fixture = Fixture::new();
    fixture.connect("gho_one", "octo").unwrap();
    fixture.vault.items.lock().unwrap().clear();
    let failed = run(&fixture.hosts, verify()).unwrap_err();
    assert_eq!(failed.kind, ErrorKind::SignedOut);
    assert_eq!(
        serde_json::to_value(&failed.status.hosts[0].github).unwrap(),
        json!({"kind": "notConnected", "ended": {"login": "octo", "reason": "tokenMissing"}})
    );
    assert!(saved_logins(&fixture.file()).is_empty());
    assert!(fixture.github.seen().is_empty());
}

#[test]
fn locked_keychain_on_use_keeps_connection() {
    let fixture = Fixture::new();
    fixture.connect("gho_one", "octo").unwrap();
    fixture.vault.fail("read", KeychainProblem::Locked);
    assert_eq!(
        kind(run(&fixture.hosts, verify())),
        ErrorKind::Keychain {
            problem: KeychainProblem::Locked
        }
    );
    assert_eq!(connected_as(&fixture.hosts).as_deref(), Some("octo"));
    assert_eq!(saved_logins(&fixture.file()), ["octo"]);
}

#[test]
fn revoked_token_forgets_the_connection() {
    let fixture = Fixture::new();
    fixture.connect("gho_one", "octo").unwrap();
    fixture.github.answer("gho_one", Reply::bad_credentials());
    assert_eq!(kind(run(&fixture.hosts, verify())), ErrorKind::SignedOut);
    assert_eq!(
        github(&fixture.hosts),
        json!({"kind": "notConnected", "ended": {"login": "octo", "reason": "revoked"}})
    );
    assert!(
        fixture.vault.tokens().is_empty(),
        "the dead token is deleted"
    );
    assert_eq!(connected_as(&fixture.restart()), None);
}

#[test]
fn unreadable_file_is_rewritten_by_connect_and_dismissed_by_disconnect() {
    let fixture = Fixture::new();
    fs::write(fixture.dir.path().join("host.json"), "not json").unwrap();
    let hosts = fixture.restart();
    assert_eq!(
        github(&hosts),
        json!({"kind": "notConnected", "ended": {"login": null, "reason": "unreadable"}})
    );
    let host = github_com(&hosts);
    host.commit(
        &host.lock_writes(),
        Verified::assume("gho_one", "octo", 1, Access::Private),
    )
    .unwrap();
    assert_eq!(connected_as(&fixture.restart()).as_deref(), Some("octo"));

    let fixture = Fixture::new();
    fs::write(fixture.dir.path().join("host.json"), "not json").unwrap();
    run(&fixture.restart(), disconnect()).unwrap();
    assert_eq!(
        github(&fixture.restart()),
        json!({"kind": "notConnected", "ended": null}),
        "disconnect dismisses the notice for good"
    );
}

fn keys(vault: &RecordingVault) -> Vec<String> {
    let mut keys: Vec<String> = vault.items.lock().unwrap().keys().cloned().collect();
    keys.sort();
    keys
}

#[test]
fn each_github_keeps_its_own_keychain_item() {
    let fixture = Fixture::new();
    let server = FakeGitHub::start();
    fixture.hosts.add(&server.url(), None).unwrap();
    let name = HostName::try_from("127.0.0.1".to_owned()).unwrap();
    let enterprise = fixture.hosts.get(&name).unwrap();
    fixture.connect("gho_github", "octo").unwrap();
    enterprise
        .commit(
            &enterprise.lock_writes(),
            Verified::assume("gho_server", "octo", 7, Access::Private),
        )
        .unwrap();
    let github_api = fixture.github.url();
    let server_api = format!("{}api/v3/", server.url());
    let mut both = vec![github_api.clone(), server_api.clone()];
    both.sort();
    assert_eq!(keys(&fixture.vault), both);
    assert_eq!(
        fixture.vault.items.lock().unwrap()[&server_api],
        "gho_server"
    );

    run(&fixture.hosts, Request::Disconnect { host: name.clone() }).unwrap();
    assert_eq!(keys(&fixture.vault), std::slice::from_ref(&github_api));
    assert_eq!(connected_as(&fixture.hosts).as_deref(), Some("octo"));

    enterprise
        .commit(
            &enterprise.lock_writes(),
            Verified::assume("gho_server", "octo", 7, Access::Private),
        )
        .unwrap();
    run(&fixture.hosts, Request::RemoveHost { host: name.clone() }).unwrap();
    assert_eq!(
        keys(&fixture.vault),
        [github_api],
        "removing a server deletes its sign-in"
    );
    let late = enterprise.commit(
        &enterprise.lock_writes(),
        Verified::assume("gho_late", "octo", 7, Access::Private),
    );
    assert_eq!(late.unwrap_err().kind, ErrorKind::UnknownHost);
    assert!(
        !fixture.vault.tokens().contains(&"gho_late".to_owned()),
        "a sign-in that lands after removal keeps nothing"
    );
}

#[test]
fn removing_a_server_keeps_it_while_its_sign_in_stays_in_the_keychain() {
    let fixture = Fixture::new();
    let server = FakeGitHub::start();
    fixture.hosts.add(&server.url(), None).unwrap();
    let name = HostName::try_from("127.0.0.1".to_owned()).unwrap();
    let enterprise = fixture.hosts.get(&name).unwrap();
    enterprise
        .commit(
            &enterprise.lock_writes(),
            Verified::assume("gho_server", "octo", 7, Access::Private),
        )
        .unwrap();
    fixture.vault.fail("delete", KeychainProblem::Locked);
    let failed = run(&fixture.hosts, Request::RemoveHost { host: name.clone() }).unwrap_err();
    assert_eq!(
        failed.kind,
        ErrorKind::Keychain {
            problem: KeychainProblem::Locked
        }
    );
    assert_eq!(
        failed.status.hosts.len(),
        2,
        "it stays, so removing can be tried again"
    );
    fixture.vault.heal();
    run(&fixture.hosts, Request::RemoveHost { host: name }).unwrap();
    assert_eq!(fixture.hosts.status().hosts.len(), 1);
    assert!(fixture.vault.tokens().is_empty());
}

#[test]
fn a_server_never_signed_in_is_removed_when_the_keychain_cannot_open() {
    let fixture = Fixture::new();
    let server = FakeGitHub::start();
    fixture.hosts.add(&server.url(), None).unwrap();
    let name = HostName::try_from("127.0.0.1".to_owned()).unwrap();
    fixture.vault.fail("delete", KeychainProblem::Unavailable);
    run(&fixture.hosts, Request::RemoveHost { host: name }).unwrap();
    assert_eq!(fixture.hosts.status().hosts.len(), 1);
}

#[test]
fn two_copies_sharing_a_folder_keep_each_others_servers() {
    let fixture = Fixture::new();
    let other = fixture.restart();
    let names = |hosts: &Hosts| -> Vec<String> {
        hosts
            .status()
            .hosts
            .into_iter()
            .map(|host| host.host)
            .collect()
    };
    fixture.hosts.add("http://127.0.0.1:1/", None).unwrap();
    other.add("http://localhost:1/", None).unwrap();
    assert_eq!(names(&other), ["github.com", "127.0.0.1", "localhost"]);
    assert_eq!(
        names(&fixture.restart()),
        ["github.com", "127.0.0.1", "localhost"],
        "neither copy saved over the other's server"
    );
    let localhost = HostName::try_from("localhost".to_owned()).unwrap();
    fixture.hosts.remove(&localhost).unwrap();
    assert_eq!(names(&fixture.hosts), ["github.com", "127.0.0.1"]);
    assert_eq!(names(&fixture.restart()), ["github.com", "127.0.0.1"]);
}

/// An install from before GitHub Enterprise Server: github.com's `host.json`
/// at version 1 and its keychain item under `https://api.github.com/`.
#[test]
fn a_github_com_sign_in_from_before_stays_connected() {
    let dir = tempfile::tempdir().unwrap();
    fs::write(
        dir.path().join("host.json"),
        r#"{"version":1,"connections":[{"api":"https://api.github.com/","login":"octo","userId":1,"method":"device","access":"private","connectedAt":1,"generation":1}]}"#,
    )
    .unwrap();
    let vault = Arc::new(RecordingVault::default());
    vault.items.lock().unwrap().insert(
        "https://api.github.com/".to_owned(),
        "gho_before".to_owned(),
    );
    let gh = FakeGh::new("signed-in");
    let hosts = Hosts::with_vault(
        dir.path().to_owned(),
        Endpoints::github_com(),
        GhChoice::At(gh.path()),
        Arc::new(Arc::clone(&vault)),
        None,
    );
    let status = hosts.status();
    assert_eq!(status.hosts.len(), 1);
    assert_eq!(status.hosts[0].host, "github.com");
    assert_eq!(status.hosts[0].web, "https://github.com/");
    assert_eq!(connected_as(&hosts).as_deref(), Some("octo"));
    let host = github_com(&hosts);
    let (generation, _) = host.connection().unwrap();
    assert!(
        host.as_connection(generation, |_| ()).is_ok(),
        "the token is read where it was kept"
    );
    assert_eq!(connected_as(&hosts).as_deref(), Some("octo"));
    assert_eq!(keys(&vault), ["https://api.github.com/"]);
}
