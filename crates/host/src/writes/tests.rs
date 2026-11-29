use serde_json::json;

use super::{Write, Written};
use crate::drafts::{AttemptId, BookKey};
use std::sync::Arc;

use crate::github::{Endpoints, HostName, Verified};
use crate::support::{FakeGh, FakeGitHub};
use crate::vault::MemoryVault;
use crate::wire::Access;
use crate::{GhChoice, Host, Hosts, Request, run};

fn signed_in(api: &str, gh: &FakeGh) -> (tempfile::TempDir, Hosts, Arc<Host>) {
    let dir = tempfile::tempdir().unwrap();
    let hosts = Hosts::with_vault(
        dir.path().to_owned(),
        Endpoints::loopback(api).unwrap(),
        GhChoice::At(gh.path()),
        Arc::new(MemoryVault::default()),
        None,
    );
    let host = hosts.get(&HostName::github_com()).unwrap();
    host.commit(
        &host.lock_writes(),
        Verified::assume("gho_one", "octo", 1, Access::Private),
    )
    .unwrap();
    (dir, hosts, host)
}

fn comment() -> Write {
    serde_json::from_value(json!({"kind": "comment", "pull": "PR_1", "body": "Hi"})).unwrap()
}

#[test]
fn a_write_never_leaves_once_its_connection_ended() {
    let github = FakeGitHub::start();
    let gh = FakeGh::new("signed-in");
    let (_dir, hosts, host) = signed_in(&github.url(), &gh);
    let (generation, _) = host.connection().unwrap();
    let written = host
        .as_connection(generation, |github| {
            let disconnect = Request::Disconnect {
                host: HostName::github_com(),
            };
            drop(run(&hosts, disconnect).unwrap());
            github.write(&comment())
        })
        .unwrap();
    assert!(matches!(written, Written::NotSent { .. }), "{written:?}");
    assert!(github.questions().is_empty());
}

#[test]
fn a_github_nobody_listens_on_is_not_sent() {
    let port = std::net::TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port();
    let gh = FakeGh::new("signed-in");
    let (_dir, _hosts, host) = signed_in(&format!("http://127.0.0.1:{port}/"), &gh);
    let key = BookKey {
        login: host.connection().unwrap().1,
        repository: serde_json::from_value(json!({"owner": "octo", "repo": "app"})).unwrap(),
        number: 1,
    };
    let attempt = AttemptId::try_from("a".to_owned()).unwrap();
    assert!(matches!(
        host.write(&key, attempt, comment(), &[]).written,
        Written::NotSent { .. }
    ));
}
