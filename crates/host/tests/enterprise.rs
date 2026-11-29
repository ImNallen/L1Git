#![cfg(unix)]

#[allow(dead_code)]
mod support;

use std::path::Path;

use l1_git_host::{ClientId, Endpoints, GhChoice, HostConfig, Hosts, Request, VaultChoice, run};
use serde_json::{Value, json};
use support::{DEVICE_CODE, FakeGh, FakeGitHub, Form, Reply, Seen};

const CLIENT_ID: &str = "Ov23liFAKEFAKEFAKE00";

/// github.com is one loopback fixture and the GitHub Enterprise Server
/// another, so every request shows which of them it reached.
struct World {
    dir: tempfile::TempDir,
    gh: FakeGh,
    github: FakeGitHub,
    server: FakeGitHub,
    hosts: Hosts,
}

impl World {
    fn new() -> World {
        let dir = tempfile::tempdir().unwrap();
        let gh = FakeGh::new("signed-in");
        let github = FakeGitHub::start();
        let server = FakeGitHub::start();
        let hosts = open(dir.path(), &github, &gh);
        World {
            dir,
            gh,
            github,
            server,
            hosts,
        }
    }

    fn restarted(&self) -> Hosts {
        open(self.dir.path(), &self.github, &self.gh)
    }

    fn send(&self, request: Value) -> Result<Value, Value> {
        send(&self.hosts, request)
    }

    /// The server's name, as remotes and requests give it.
    fn name(&self) -> &'static str {
        "127.0.0.1"
    }

    fn add(&self, client_id: Option<&str>) -> Value {
        self.send(json!({"op": "addHost", "url": self.server.url(), "clientId": client_id}))
            .unwrap()["status"]
            .clone()
    }
}

fn open(dir: &Path, github: &FakeGitHub, gh: &FakeGh) -> Hosts {
    Hosts::new(HostConfig {
        dir: dir.to_owned(),
        vault: VaultChoice::Memory,
        gh: GhChoice::At(gh.path()),
        github: Endpoints::loopback(&github.url()).unwrap(),
        client_id: Some(ClientId::new("Ov23liGITHUBCOMFAKE00")),
    })
}

fn send(hosts: &Hosts, request: Value) -> Result<Value, Value> {
    let request: Request = serde_json::from_value(request).unwrap();
    let reply = match run(hosts, request) {
        Ok(response) => Ok(serde_json::to_value(response).unwrap()),
        Err(error) => Err(serde_json::to_value(error).unwrap()),
    };
    let (Ok(value) | Err(value)) = &reply;
    let text = value.to_string();
    assert!(
        !text.contains(DEVICE_CODE) && !text.contains("gho_"),
        "a secret escaped: {text}"
    );
    reply
}

fn status_of(hosts: &Hosts) -> Value {
    send(hosts, json!({"op": "status"})).unwrap()["status"].clone()
}

fn names(status: &Value) -> Vec<String> {
    status["hosts"]
        .as_array()
        .unwrap()
        .iter()
        .map(|host| host["host"].as_str().unwrap().to_owned())
        .collect()
}

#[test]
fn browser_sign_in_reaches_the_server_and_reads_go_there() {
    let world = World::new();
    let status = world.add(Some(CLIENT_ID));
    assert_eq!(names(&status), ["github.com", world.name()]);
    let server = &status["hosts"][1];
    assert_eq!(server["web"], world.server.url());
    assert_eq!(server["enterprise"], true);
    assert_eq!(server["deviceSignIn"], true);
    assert_eq!(
        server["github"],
        json!({"kind": "notConnected", "ended": null})
    );

    world.server.device_code(Reply::device_code(
        &format!("{}login/device", world.server.url()),
        0,
    ));
    world
        .server
        .polls_then_pending([Reply::access_token("gho_enterprise")]);
    world
        .server
        .answer("gho_enterprise", Reply::user("octo", 7, Some("repo")));
    let started = world
        .send(json!({"op": "deviceStart", "host": world.name()}))
        .unwrap();
    let prompt = started["status"]["hosts"][1]["deviceCode"].clone();
    assert_eq!(
        prompt["verificationUri"],
        format!("{}login/device", world.server.url())
    );
    assert_eq!(started["status"]["hosts"][0]["deviceCode"], Value::Null);
    let connected = world
        .send(json!({"op": "devicePoll", "host": world.name(), "session": prompt["session"]}))
        .unwrap()["status"]["hosts"][1]
        .clone();
    assert_eq!(connected["github"]["kind"], "connected");
    assert_eq!(connected["github"]["login"], "octo");
    assert_eq!(
        connected["github"]["api"],
        format!("{}api/v3/", world.server.url())
    );
    assert_eq!(
        world.server.forms(),
        [
            Form {
                path: "/login/device/code".to_owned(),
                body: format!("client_id={CLIENT_ID}&scope=repo"),
            },
            Form {
                path: "/login/oauth/access_token".to_owned(),
                body: format!(
                    "client_id={CLIENT_ID}&device_code={DEVICE_CODE}&grant_type=urn%3Aietf%3Aparams%3Aoauth%3Agrant-type%3Adevice_code"
                ),
            },
        ]
    );
    assert_eq!(
        world.server.seen(),
        [Seen {
            path: "/api/v3/user".to_owned(),
            authorization: Some("Bearer gho_enterprise".to_owned()),
        }]
    );

    world.server.graphql([Reply::graphql(json!({"data": {
        "repository": {"nameWithOwner": "octo/app", "pullRequests": {"totalCount": 0, "nodes": []}},
        "requested": {"nodes": []},
    }}))]);
    let listed = world
        .send(json!({"op": "pullRequests", "repository": {"host": world.name(), "owner": "octo", "repo": "app"}, "list": "open"}))
        .unwrap();
    assert_eq!(listed["data"]["items"], json!([]));
    assert_eq!(world.server.questions().len(), 1);
    assert_eq!(
        world.server.seen()[1].path,
        "/api/graphql",
        "GraphQL is under /api, not /api/v3"
    );
    assert!(
        world.github.seen().is_empty() && world.github.forms().is_empty(),
        "github.com heard nothing"
    );
    assert_eq!(
        status_of(&world.restarted())["hosts"][0]["github"]["kind"],
        "notConnected",
        "github.com stays signed out"
    );
}

#[test]
fn gh_is_asked_about_the_server_by_its_name() {
    let world = World::new();
    world.add(None);
    let authority = world.server.url()["http://".len()..]
        .trim_end_matches('/')
        .to_owned();
    world.gh.signed_in_at(&authority, "octo");
    world.gh.token("octo", "gho_octo");
    world
        .server
        .answer("gho_octo", Reply::user("octo", 7, Some("repo")));
    let probe = world
        .send(json!({"op": "probeGh", "host": world.name()}))
        .unwrap();
    assert_eq!(probe["data"]["kind"], "ready");
    assert_eq!(probe["status"]["hosts"][1]["deviceSignIn"], false);
    let probed = world
        .send(json!({"op": "probeGh", "host": "github.com"}))
        .unwrap();
    assert_eq!(
        probed["data"]["kind"], "signedOut",
        "gh's server account is not github.com's"
    );
    let connected = world
        .send(json!({"op": "connectGh", "host": world.name(), "login": "octo"}))
        .unwrap();
    assert_eq!(connected["status"]["hosts"][1]["github"]["method"], "gh");
    assert_eq!(
        world.gh.calls(),
        [
            format!("auth status --hostname {authority} --json hosts"),
            "auth status --hostname github.com --json hosts".to_owned(),
            format!("auth token --hostname {authority} --user octo"),
        ]
    );
    let browser = world
        .send(json!({"op": "deviceStart", "host": world.name()}))
        .unwrap_err();
    assert_eq!(browser["kind"], "deviceUnavailable");
    assert!(world.server.forms().is_empty());
}

#[test]
fn adding_refuses_what_is_not_a_new_server() {
    let world = World::new();
    let refused = |url: &str, client_id: Option<&str>, kept: &[&str]| {
        let error = world
            .send(json!({"op": "addHost", "url": url, "clientId": client_id}))
            .unwrap_err();
        assert_eq!(error["kind"], "invalidHost", "{url}");
        assert_eq!(names(&error["status"]), kept, "{url}");
        error["message"].as_str().unwrap().to_owned()
    };
    let alone = ["github.com"];
    assert!(refused("https://github.com", None, &alone).contains("github.com is always in Hosts"));
    assert!(refused("https://ghe.example.com/api/v3", None, &alone).contains("without a path"));
    assert!(refused("http://ghe.example.com", None, &alone).contains("must use https"));
    assert!(refused("https://ghe.example.com", Some("not an id!"), &alone).contains("client ID"));
    assert!(!world.dir.path().join("enterprise.json").exists());

    world.add(None);
    let twice = refused(
        &world.server.url().to_uppercase(),
        None,
        &["github.com", world.name()],
    );
    assert_eq!(twice, format!("{} is already in Hosts.", world.name()));
}

#[test]
fn a_server_stays_after_a_restart_until_it_is_removed() {
    let world = World::new();
    let before = status_of(&world.hosts)["revision"].as_u64().unwrap();
    let added = world.add(Some(CLIENT_ID));
    assert!(added["revision"].as_u64().unwrap() > before);
    let restarted = status_of(&world.restarted());
    assert_eq!(names(&restarted), ["github.com", world.name()]);
    assert_eq!(restarted["hosts"][1]["deviceSignIn"], true);

    let folder = world.dir.path().join("hosts").join(world.name());
    world
        .send(json!({"op": "drafts", "login": "octo", "repository": {"host": world.name(), "owner": "octo", "repo": "app"}, "number": 1, "change": {
            "kind": "put", "anchor": {"kind": "conversation"}, "head": "1".repeat(40), "text": "Draft", "at": null,
        }}))
        .unwrap();
    assert!(folder.join("drafts.json").exists());
    assert!(
        !world.dir.path().join("drafts.json").exists(),
        "github.com's drafts stay apart"
    );

    let removed = world
        .send(json!({"op": "removeHost", "host": world.name()}))
        .unwrap()["status"]
        .clone();
    assert_eq!(names(&removed), ["github.com"]);
    assert!(removed["revision"].as_u64() > added["revision"].as_u64());
    assert!(!folder.exists(), "its drafts and host.json are gone");
    assert_eq!(names(&status_of(&world.restarted())), ["github.com"]);
    assert!(
        world
            .send(json!({"op": "removeHost", "host": world.name()}))
            .is_ok(),
        "removing it again is done"
    );
    let gone = world
        .send(json!({"op": "verify", "host": world.name()}))
        .unwrap_err();
    assert_eq!(gone["kind"], "unknownHost");
    let github = world
        .send(json!({"op": "removeHost", "host": "github.com"}))
        .unwrap_err();
    assert_eq!(github["kind"], "invalidHost");
}
