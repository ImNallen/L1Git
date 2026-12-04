use crate::{
    GitHubRepository, Remote, RepositoryError,
    git::{self, Deadline},
    repository::joined,
};
use std::{collections::HashMap, path::Path, thread};
use url::Url;

pub(crate) fn names(path: &Path, deadline: Deadline) -> Result<Vec<String>, RepositoryError> {
    let names = git::read(path, &["remote"], deadline)?;
    Ok(git::text(&names).lines().map(str::to_owned).collect())
}

pub(crate) fn read(path: &Path, deadline: Deadline) -> Result<Vec<Remote>, RepositoryError> {
    let (names, urls) = thread::scope(|scope| {
        let urls = scope.spawn(|| {
            git::run(
                path,
                &["config", "--null", "--get-regexp", r"^remote\..*\.url$"],
                deadline,
            )
        });
        (names(path, deadline), joined(urls))
    });
    let (names, urls) = (names?, urls?);
    // Each record is `remote.<name>.url`, a newline and the value. The last
    // value wins, as with `git config --get`.
    let mut by_name = HashMap::new();
    for record in urls.stdout.split(|byte| *byte == 0) {
        let (key, value) = match record.iter().position(|byte| *byte == b'\n') {
            Some(end) => (&record[..end], &record[end + 1..]),
            None => (record, [].as_slice()),
        };
        if let Some(name) = key
            .strip_prefix(b"remote.")
            .and_then(|key| key.strip_suffix(b".url"))
        {
            by_name.insert(name, value);
        }
    }
    Ok(names
        .into_iter()
        .map(|name| {
            let raw = git::text(by_name.get(name.as_bytes()).copied().unwrap_or_default());
            let (url, github) = display_url(&raw);
            Remote { name, url, github }
        })
        .collect())
}

pub(crate) fn raw_url(
    path: &Path,
    name: &str,
    deadline: Deadline,
) -> Result<String, RepositoryError> {
    let output = git::run(
        path,
        &["config", "--null", "--get", &format!("remote.{name}.url")],
        deadline,
    )?;
    Ok(git::text(
        output.stdout.strip_suffix(&[0]).unwrap_or(&output.stdout),
    ))
}

/// The remote that is `github`: `upstream`, then `origin`, then any other, as
/// the webview picks the repository a pull request opens in.
pub(crate) fn of_github(remotes: Vec<Remote>, github: &GitHubRepository) -> Option<String> {
    remotes
        .into_iter()
        .filter(|remote| remote.github.as_ref().is_some_and(|found| found.is(github)))
        .min_by_key(|remote| match remote.name.as_str() {
            "upstream" => 0,
            "origin" => 1,
            _ => 2,
        })
        .map(|remote| remote.name)
}

/// `owner/repo` on whatever host the remote names, over https, ssh or scp-like
/// ssh, on any port.
pub(crate) fn display_url(raw: &str) -> (String, Option<GitHubRepository>) {
    if !raw.contains("://") {
        if let Some((host, path)) = raw.split_once(':') {
            let hostname = host.rsplit('@').next().unwrap_or(host);
            if !hostname.is_empty()
                && hostname
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b".-_".contains(&b))
            {
                return (
                    format!("{hostname}:{path}"),
                    github_path(&hostname.to_ascii_lowercase(), path),
                );
            }
        }
        return ("Local or unrecognized remote".into(), None);
    }
    if let Ok(mut url) = Url::parse(raw) {
        let github = match (url.scheme(), url.host_str()) {
            ("https" | "ssh", Some(host)) if !host.starts_with('[') => {
                github_path(&host.to_ascii_lowercase(), url.path())
            }
            _ => None,
        };
        let _ = url.set_username("");
        let _ = url.set_password(None);
        url.set_query(None);
        url.set_fragment(None);
        return (url.to_string(), github);
    }
    ("Local or unrecognized remote".into(), None)
}

pub(crate) fn sibling_url(raw: &str, repository: &GitHubRepository) -> Option<String> {
    display_url(raw).1?;
    let path = |git: bool| {
        let suffix = if git { ".git" } else { "" };
        format!("{}/{}{suffix}", repository.owner, repository.repo)
    };
    if !raw.contains("://") {
        let (host, old) = raw.split_once(':')?;
        return Some(format!("{host}:{}", path(old.ends_with(".git"))));
    }
    let mut url = Url::parse(raw).ok()?;
    if url.scheme() == "https" {
        url.set_username("").ok()?;
    }
    url.set_password(None).ok()?;
    url.set_query(None);
    url.set_fragment(None);
    let git = url.path().trim_end_matches('/').ends_with(".git");
    url.set_path(&format!("/{}", path(git)));
    Some(url.to_string())
}

fn github_path(host: &str, path: &str) -> Option<GitHubRepository> {
    let mut parts = path
        .trim_start_matches('/')
        .trim_end_matches('/')
        .split('/');
    let owner = parts.next()?;
    let repo = parts.next()?;
    let repo = repo.strip_suffix(".git").unwrap_or(repo);
    let valid = |part: &str| {
        !part.is_empty()
            && part != "."
            && part != ".."
            && part
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"-_.".contains(&b))
    };
    if parts.next().is_some() || !valid(owner) || !valid(repo) {
        return None;
    }
    Some(GitHubRepository {
        host: host.into(),
        owner: owner.into(),
        repo: repo.into(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn place(raw: &str) -> Option<(String, String, String)> {
        display_url(raw)
            .1
            .map(|found| (found.host, found.owner, found.repo))
    }

    #[test]
    fn recognizes_github_and_redacts_credentials() {
        for raw in [
            "https://token:secret@github.com/alice/project.git?token=secret",
            "ssh://git@github.com/alice/project.git",
            "ssh://git@github.com:22/alice/project.git",
            "github.com:alice/project.git",
            "git@github.com:alice/project.git",
        ] {
            let (display, github) = display_url(raw);
            let github = github.unwrap();
            assert_eq!(github.host, "github.com");
            assert_eq!(github.owner, "alice");
            assert_eq!(github.repo, "project");
            assert!(!display.contains("secret"));
            assert!(!display.contains("token"));
            assert!(!display.contains("@"));
        }
    }

    #[test]
    fn names_the_host_of_every_remote() {
        let at = |host: &str, owner: &str, repo: &str| {
            Some((host.to_owned(), owner.to_owned(), repo.to_owned()))
        };
        for (raw, found) in [
            (
                "https://github.com/octo/app",
                at("github.com", "octo", "app"),
            ),
            (
                "https://github.com/octo/app.git/",
                at("github.com", "octo", "app"),
            ),
            (
                "https://GitHub.com/Octo/App.git",
                at("github.com", "Octo", "App"),
            ),
            (
                "https://ghe.example.com/octo/app.git",
                at("ghe.example.com", "octo", "app"),
            ),
            (
                "https://ghe.example.com:8443/octo/app",
                at("ghe.example.com", "octo", "app"),
            ),
            ("https://10.0.0.5/octo/app", at("10.0.0.5", "octo", "app")),
            (
                "ssh://git@GHE.example.com/octo/app.git",
                at("ghe.example.com", "octo", "app"),
            ),
            (
                "ssh://git@ghe.example.com:2222/octo/app.git",
                at("ghe.example.com", "octo", "app"),
            ),
            (
                "git@ghe.example.com:octo/app.git",
                at("ghe.example.com", "octo", "app"),
            ),
            (
                "git@GHE.Example.com:octo/app",
                at("ghe.example.com", "octo", "app"),
            ),
            (
                "git@gitlab.com:octo/app.git",
                at("gitlab.com", "octo", "app"),
            ),
            (
                "https://github.com.evil/alice/project",
                at("github.com.evil", "alice", "project"),
            ),
        ] {
            assert_eq!(place(raw), found, "{raw}");
        }
        for raw in [
            "http://github.com/a/b",
            "git://github.com/a/b",
            "https://[::1]/a/b",
            "git@github.com:a/b/c",
            "https://gitlab.com/group/sub/repo",
            "https://github.com/a/b%2fc",
            "https://github.com/a",
            "/srv/octo/app.git",
        ] {
            assert_eq!(place(raw), None, "{raw}");
        }
    }

    #[test]
    fn a_sibling_url_keeps_the_transport_and_drops_credentials() {
        let fork = GitHubRepository {
            host: "github.com".into(),
            owner: "maja".into(),
            repo: "app".into(),
        };
        for (raw, sibling) in [
            (
                "git@github.com:octo/l1git.git",
                "git@github.com:maja/app.git",
            ),
            ("github.com:octo/l1git", "github.com:maja/app"),
            (
                "ssh://git@github.com/octo/l1git.git",
                "ssh://git@github.com/maja/app.git",
            ),
            (
                "https://token:secret@github.com/octo/l1git.git?x=1#y",
                "https://github.com/maja/app.git",
            ),
            (
                "https://github.com/octo/l1git/",
                "https://github.com/maja/app",
            ),
        ] {
            assert_eq!(sibling_url(raw, &fork).as_deref(), Some(sibling), "{raw}");
        }
        assert_eq!(
            sibling_url("git@ghe.example.com:octo/l1git.git", &fork).as_deref(),
            Some("git@ghe.example.com:maja/app.git"),
            "a fork lives on its base's server"
        );
        assert_eq!(sibling_url("/srv/octo/l1git.git", &fork), None);
        assert_eq!(sibling_url("https://example.com/octo", &fork), None);
    }
}
