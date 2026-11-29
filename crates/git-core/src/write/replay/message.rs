use crate::{
    RepositoryError,
    git::{self, WriteDeadline},
    write::Repo,
};

/// What Git started each `Conflicts:` line with. `auto` only changes what `git
/// commit` picks for its own template, so a stopped replay still wrote `#`.
pub(super) fn comment_string(
    repo: &Repo,
    deadline: WriteDeadline,
) -> Result<String, RepositoryError> {
    let ran = git::run(
        &repo.root,
        &[
            "config",
            "-z",
            "--get-regexp",
            r"^core\.comment(char|string)$",
        ],
        deadline.reads(),
    )?;
    if !matches!(ran.status.code(), Some(0 | 1)) {
        return Err(git::read_failed());
    }
    let text = git::text(&ran.stdout);
    let last = text
        .split('\0')
        .rfind(|record| !record.is_empty())
        .and_then(|record| record.split_once('\n'))
        .map(|(_, value)| value);
    Ok(match last {
        Some(value) if !value.eq_ignore_ascii_case("auto") => value.to_owned(),
        Some(_) | None => "#".to_owned(),
    })
}

/// Cuts the hint Git appends to `MERGE_MSG` when a replay stops: a `Conflicts:`
/// heading and its paths, all comments, at the very end. Other comment lines stay,
/// because a commit's body can hold a real `# ...` line. Under `commit.cleanup =
/// scissors`, Git writes its cut line and notes before the hint.
pub(super) fn cut_conflicts_block(merge_msg: &str, comment: &str) -> String {
    fn bare(line: &str) -> &str {
        line.trim_end_matches('\n')
    }
    let lines: Vec<_> = merge_msg.split_inclusive('\n').collect();
    let path = format!("{comment}\t");
    let heading = format!("{comment} Conflicts:");
    let mut keep = lines.len();
    while keep > 0 && lines[keep - 1].starts_with(&path) {
        keep -= 1;
    }
    if keep == lines.len() || keep == 0 || bare(lines[keep - 1]) != heading {
        return merge_msg.to_owned();
    }
    keep -= 1;
    let cut_line = format!("{comment} ------------------------ >8 ------------------------");
    if let Some(cut) = lines[..keep]
        .iter()
        .rposition(|line| bare(line) == cut_line)
        && lines[cut..keep]
            .iter()
            .all(|line| line.starts_with(comment))
    {
        keep = cut;
    }
    while keep > 0 && bare(lines[keep - 1]).is_empty() {
        keep -= 1;
    }
    lines[..keep].concat()
}
