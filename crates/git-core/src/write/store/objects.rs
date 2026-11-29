use super::unwritable;
use crate::write::{EntryId, txn::Runner};
use crate::{ErrorKind, Oid, RepositoryError};
use std::{
    collections::BTreeSet,
    fs,
    path::{Path, PathBuf},
};

#[derive(Debug, Default)]
pub(in crate::write) struct Objects {
    pub(in crate::write) tips: Vec<Oid>,
    pub(in crate::write) not: Vec<Oid>,
}

impl Objects {
    pub(in crate::write) fn exact(tips: Vec<Oid>) -> Self {
        Self {
            tips,
            not: Vec::new(),
        }
    }

    fn revs(&self, tips: &[Oid]) -> Vec<u8> {
        let mut revs = lines(tips);
        if !self.not.is_empty() {
            revs.extend(b"--not\n");
            revs.extend(lines(&self.not));
        }
        revs
    }
}

pub(in crate::write) struct EntryObjects {
    pub(super) id: EntryId,
    pub(super) objects: PathBuf,
}

impl EntryObjects {
    pub(in crate::write) fn for_merge(dir: &Path, id: EntryId) -> Self {
        Self {
            id,
            objects: dir.join("objects"),
        }
    }

    pub(in crate::write) const fn id(&self) -> EntryId {
        self.id
    }

    pub(in crate::write) fn files(&self) -> PathBuf {
        self.objects.with_file_name("files")
    }

    pub(in crate::write) fn keep(
        &self,
        runner: &impl Runner,
        objects: &Objects,
    ) -> Result<(), RepositoryError> {
        let tips = if self.objects.exists() {
            missing(runner, Some(&self.objects), &objects.tips)?
        } else {
            objects.tips.clone()
        };
        if tips.is_empty() {
            return Ok(());
        }
        fs::create_dir_all(self.objects.join("pack")).map_err(unwritable)?;
        let base = pack_base(&self.objects);
        runner
            .git(&["pack-objects", "--revs", "-q", &base])
            .object_directory(&self.objects)
            .alternate_object_directory(&runner.repo().objects)
            .input(objects.revs(&tips))
            .run(runner.deadline())?
            .succeeded()?;
        Ok(())
    }

    /// `update-index --index-info` accepts an object that does not exist, so
    /// this copies back whichever tips the repository lacks, as after a
    /// `gc --prune=now` there.
    pub(in crate::write) fn bring_back(
        &self,
        runner: &impl Runner,
        objects: &Objects,
    ) -> Result<(), RepositoryError> {
        let missing = missing(runner, None, &objects.tips)?;
        if missing.is_empty() {
            return Ok(());
        }
        let base = pack_base(&runner.repo().objects);
        runner
            .git(&["pack-objects", "--revs", "-q", &base])
            .alternate_object_directory(&self.objects)
            .input(objects.revs(&missing))
            .run(runner.deadline())?
            .succeeded()?;
        Ok(())
    }

    pub(in crate::write) fn keep_branch(
        &self,
        runner: &impl Runner,
        tip: &Oid,
        name: &str,
    ) -> Result<(), RepositoryError> {
        let exclude = format!("--exclude={name}");
        self.keep_unique(runner, tip, &[&exclude, LASTING_REFS[0], LASTING_REFS[1]])
    }

    pub(in crate::write) fn keep_left_behind(
        &self,
        runner: &impl Runner,
        tip: &Oid,
        except_branch: Option<&str>,
    ) -> Result<(), RepositoryError> {
        let exclude = except_branch.map(|name| format!("--exclude={name}"));
        let mut not: Vec<&str> = exclude.iter().map(String::as_str).collect();
        not.extend(CHECKOUT_TRUSTED_REFS);
        self.keep_unique(runner, tip, &not)
    }

    fn keep_unique(
        &self,
        runner: &impl Runner,
        tip: &Oid,
        not: &[&str],
    ) -> Result<(), RepositoryError> {
        let tips = std::slice::from_ref(tip);
        if self.objects.exists() && missing(runner, Some(&self.objects), tips)?.is_empty() {
            return Ok(());
        }
        let mut args = vec![
            "rev-list",
            "--objects",
            "--missing=allow-promisor",
            tip.as_str(),
            "--not",
        ];
        args.extend(not);
        let listed = runner
            .git(&args)
            .uncapped()
            .run(runner.deadline())?
            .succeeded()?;
        if listed.is_empty() {
            return Ok(());
        }
        fs::create_dir_all(self.objects.join("pack")).map_err(unwritable)?;
        let base = pack_base(&self.objects);
        runner
            .git(&["pack-objects", "-q", &base])
            .object_directory(&self.objects)
            .alternate_object_directory(&runner.repo().objects)
            .input(listed)
            .run(runner.deadline())?
            .succeeded()?;
        Ok(())
    }

    pub(in crate::write) fn keep_stash(
        &self,
        runner: &impl Runner,
        tip: &Oid,
    ) -> Result<(), RepositoryError> {
        self.keep_unique(runner, tip, &LASTING_REFS)
    }

    pub(in crate::write) fn keep_tag(
        &self,
        runner: &impl Runner,
        tip: &Oid,
        name: &str,
    ) -> Result<(), RepositoryError> {
        let exclude = format!("--exclude={name}");
        self.keep_unique(runner, tip, &[LASTING_REFS[0], &exclude, LASTING_REFS[1]])
    }

    pub(in crate::write) fn bring_back_tip(
        &self,
        runner: &impl Runner,
        tip: &Oid,
        noun: &str,
    ) -> Result<(), RepositoryError> {
        let mut present = runner.git(&["cat-file", "-e", tip.as_str()]);
        let mut list = runner.git(&[
            "rev-list",
            "--objects",
            "--missing=allow-promisor",
            tip.as_str(),
            "--not",
            "--all",
        ]);
        if self.objects.exists() {
            present = present.alternate_object_directory(&self.objects);
            list = list.alternate_object_directory(&self.objects);
        }
        let lost = || {
            RepositoryError::new(
                ErrorKind::GitFailed,
                format!(
                    "Git no longer has some of this {noun}'s commits, and L1 Git's undo store does not hold them, so nothing changed. A branch, tag, or remote-tracking branch that shared them was likely deleted outside L1 Git and its commits pruned."
                ),
            )
        };
        // rev-list skips a missing tip under --missing=allow-promisor.
        if present.run(runner.deadline())?.code() != Some(0) {
            return Err(lost());
        }
        let listed = list.uncapped().run(runner.deadline())?;
        if listed.code() != Some(0) {
            return Err(lost());
        }
        let reached = listed
            .stdout()
            .split(|byte| *byte == b'\n')
            .filter_map(|line| line.split(|byte| *byte == b' ').next())
            .filter(|oid| !oid.is_empty())
            .map(|oid| Oid::try_from(String::from_utf8_lossy(oid).into_owned()))
            .collect::<Result<Vec<_>, _>>()
            .map_err(|_| crate::git::malformed())?;
        let lacking = missing(runner, None, &reached)?;
        if lacking.is_empty() {
            return Ok(());
        }
        let base = pack_base(&runner.repo().objects);
        runner
            .git(&["pack-objects", "-q", &base])
            .alternate_object_directory(&self.objects)
            .input(lines(&lacking))
            .run(runner.deadline())?
            .succeeded()?;
        Ok(())
    }
}

/// The refs whose objects a branch's undo entry need not keep. A fetch with
/// `--prune` drops remote-tracking refs, and a checkout moves HEAD.
const LASTING_REFS: [&str; 2] = ["--branches", "--tags"];

const CHECKOUT_TRUSTED_REFS: [&str; 3] = ["--branches", "--tags", "--remotes"];

/// What `pack-objects` names its pack after in an object directory.
fn pack_base(objects: &Path) -> String {
    objects
        .join("pack")
        .join("pack")
        .to_string_lossy()
        .into_owned()
}

fn missing(
    runner: &impl Runner,
    store: Option<&Path>,
    oids: &[Oid],
) -> Result<Vec<Oid>, RepositoryError> {
    if oids.is_empty() {
        return Ok(Vec::new());
    }
    let mut check = runner.git(&["cat-file", "--batch-check=%(objectname)"]);
    if let Some(store) = store {
        check = check.object_directory(store);
    }
    let found = check
        .input(lines(oids))
        .uncapped()
        .run(runner.deadline())?
        .succeeded()?;
    let named: BTreeSet<&[u8]> = found
        .split(|byte| *byte == b'\n')
        .filter_map(|answer| answer.strip_suffix(b" missing"))
        .collect();
    Ok(oids
        .iter()
        .filter(|oid| named.contains(oid.as_str().as_bytes()))
        .cloned()
        .collect())
}

fn lines(oids: &[Oid]) -> Vec<u8> {
    oids.iter()
        .flat_map(|oid| oid.as_str().bytes().chain([b'\n']))
        .collect()
}
