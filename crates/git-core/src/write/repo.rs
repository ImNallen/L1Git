use super::Expect;
use crate::{
    ErrorKind, Head, RepositoryError, StaleReason,
    git::{self, Deadline, WriteDeadline},
    repository,
};
use std::path::PathBuf;

pub(super) struct Repo {
    pub(super) root: PathBuf,
    pub(super) common_dir: PathBuf,
    pub(super) git_dir: PathBuf,
    pub(super) index: PathBuf,
    pub(super) objects: PathBuf,
    /// Where Git looks for the `post-index-change` hook, after
    /// `core.hooksPath`. Relative, because an absolute form fails when
    /// `core.hooksPath` is `/dev/null`.
    pub(super) hook: PathBuf,
    pub(super) null_oid: String,
}

impl Repo {
    pub(super) fn open(path: &str, deadline: Deadline) -> Result<Self, RepositoryError> {
        let root = repository::root(path, deadline)?;
        let output = git::read(
            &root,
            &[
                "rev-parse",
                "--path-format=absolute",
                "--git-common-dir",
                "--absolute-git-dir",
                "--git-path",
                "index",
                "--git-path",
                "objects",
                "--path-format=relative",
                "--git-path",
                "hooks/post-index-change",
                "--show-object-format",
            ],
            deadline,
        )?;
        let text = String::from_utf8(output).map_err(|_| repository::non_utf8_path())?;
        let [common_dir, git_dir, index, objects, hook, format] =
            text.lines().collect::<Vec<_>>()[..]
        else {
            return Err(git::malformed());
        };
        let null_oid = match format {
            "sha1" => "0".repeat(40),
            "sha256" => "0".repeat(64),
            _ => return Err(git::malformed()),
        };
        Ok(Self {
            common_dir: repository::canonical(common_dir)?,
            git_dir: git_dir.into(),
            index: index.into(),
            objects: objects.into(),
            hook: root.join(hook),
            null_oid,
            root,
        })
    }

    pub(super) fn root(&self) -> String {
        self.root.to_string_lossy().into_owned()
    }

    pub(super) fn head(&self, deadline: WriteDeadline) -> Result<Head, RepositoryError> {
        repository::head(&self.root, deadline.reads())
    }

    pub(super) fn head_as_seen(
        &self,
        expect: &Expect,
        deadline: WriteDeadline,
    ) -> Result<Head, RepositoryError> {
        let head = self.head(deadline)?;
        if head != expect.head {
            return Err(RepositoryError::stale(
                StaleReason::HeadMoved,
                "HEAD moved since L1 Git read this worktree. Refresh and try again.",
            ));
        }
        Ok(head)
    }

    pub(super) fn worktree(&self, root: &str, deadline: Deadline) -> Result<Self, RepositoryError> {
        match Self::open(root, deadline) {
            Ok(repo) if repo.common_dir == self.common_dir => Ok(repo),
            Ok(_)
            | Err(RepositoryError {
                kind: ErrorKind::MissingPath | ErrorKind::NotRepository,
                ..
            }) => Err(RepositoryError::new(
                ErrorKind::MissingPath,
                format!(
                    "{root} is no longer a worktree of this repository, so L1 Git cannot change it."
                ),
            )),
            Err(error) => Err(error),
        }
    }
}
