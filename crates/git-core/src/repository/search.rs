use super::{Tags, head, history_walk, root, worktrees};
use crate::{
    HistoryMatch, HistoryMatches, Oid, RepositoryError,
    git::{self, Deadline, LocalRead},
};
use icu_normalizer::ComposingNormalizerBorrowed;
use std::io::{self, BufRead, BufReader};

/// The most matches a search returns. A search that finds more stops there.
pub const HISTORY_MATCH_LIMIT: usize = 10_000;

const COMPOSE: ComposingNormalizerBorrowed<'static> = ComposingNormalizerBorrowed::new_nfc();

/// Finds the commits in the whole history whose ID starts with `query`, or
/// whose author, email or full message contains it, ignoring case and Unicode
/// composition. A blank query matches nothing.
pub fn search_history(path: &str, query: &str) -> Result<HistoryMatches, RepositoryError> {
    search_history_within(path, query, Deadline::of(LocalRead::HistorySearch))
}

pub(crate) fn search_history_within(
    path: &str,
    query: &str,
    deadline: Deadline,
) -> Result<HistoryMatches, RepositoryError> {
    let needle = fold(query.trim());
    if needle.is_empty() {
        return Ok(HistoryMatches {
            matches: Vec::new(),
            more: false,
        });
    }
    let root = root(path, deadline)?;
    let head = head(&root, deadline)?;
    let worktrees = worktrees(&root, deadline)?;
    let mut args = vec!["log", "-z", "--format=%H%x00%an%x00%ae%x00%B"];
    args.extend(history_walk(&head, &worktrees, Tags::All, true));
    args.push("--");
    let (found, succeeded) = git::run_objects_reading(&root, &args, deadline, move |stdout| {
        Ok(matches_in(&mut BufReader::new(stdout), &needle))
    })?;
    match found {
        // Reading stops at the limit, which stops Git before it finishes.
        Ok(found) if succeeded || found.more => Ok(found),
        Ok(_) => Err(git::read_failed()),
        Err(_) => Err(git::malformed()),
    }
}

/// Lowercase NFC, as `normalizeSearch` folds text in the app.
fn fold(text: &str) -> String {
    if text.is_ascii() {
        text.to_ascii_lowercase()
    } else {
        COMPOSE.normalize(text).to_lowercase()
    }
}

/// Reads `oid`, author, email and message records, each field ended by NUL.
fn matches_in(log: &mut impl BufRead, needle: &str) -> io::Result<HistoryMatches> {
    let mut matches = Vec::new();
    let mut fields: [Vec<u8>; 4] = Default::default();
    for position in 0usize.. {
        for (index, field) in fields.iter_mut().enumerate() {
            field.clear();
            if log.read_until(0, field)? == 0 && index == 0 {
                return Ok(HistoryMatches {
                    matches,
                    more: false,
                });
            }
            if field.pop() != Some(0) {
                return Err(io::ErrorKind::InvalidData.into());
            }
        }
        let [oid, author, email, message] = &fields;
        let oid = std::str::from_utf8(oid).map_err(|_| io::ErrorKind::InvalidData)?;
        let found = oid.starts_with(needle)
            || [author, email, message]
                .iter()
                .any(|text| fold(&String::from_utf8_lossy(text)).contains(needle));
        if !found {
            continue;
        }
        if matches.len() == HISTORY_MATCH_LIMIT {
            return Ok(HistoryMatches {
                matches,
                more: true,
            });
        }
        matches.push(HistoryMatch {
            oid: Oid::try_from(oid.to_owned()).map_err(|_| io::ErrorKind::InvalidData)?,
            position,
        });
    }
    unreachable!("a history has fewer than usize::MAX commits")
}
