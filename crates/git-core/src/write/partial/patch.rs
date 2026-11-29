use super::{Apply, LinePick, LineSide, Picks};
use crate::Mode;
use std::{collections::BTreeSet, num::NonZeroU32};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Refusal {
    SecondSection,
    Mode(Mode),
    Copy,
    /// `git apply` accepts a line after a `\ No newline at end of file`
    /// marker and joins the two lines into one.
    NoNewlineSuccessor {
        unended: LinePick,
    },
    NoHunk {
        index: u32,
        hunks: usize,
    },
    NotInDiff(LinePick),
    Malformed,
}

pub(super) fn partial_patch(
    patch: &[u8],
    picks: Picks<'_>,
    apply: Apply,
) -> Result<Option<Vec<u8>>, Refusal> {
    let parsed = Parsed::read(patch)?;
    let chosen = parsed.chosen(picks)?;
    let mut body = Vec::new();
    let (mut delta, mut old_total, mut new_total) = (0, 0, 0);
    for hunk in &parsed.hunks {
        let kept: Vec<(Marker, &Line<'_>)> = split_view_order(&hunk.lines)
            .into_iter()
            .filter_map(|line| Some((line.row.kept(&chosen, apply)?, line)))
            .collect();
        if kept.iter().all(|(marker, _)| *marker == Marker::Context) {
            continue;
        }
        let old_count = lines_on(&kept, LineSide::Deletions)?;
        let new_count = lines_on(&kept, LineSide::Additions)?;
        let (old_at, new_at) = match apply {
            Apply::Forward => {
                let old_at = hunk.old.first();
                (old_at, old_at + delta)
            }
            Apply::Reverse => {
                let new_at = hunk.new.first();
                (new_at - delta, new_at)
            }
        };
        delta += new_count - old_count;
        old_total += old_count;
        new_total += new_count;
        body.extend_from_slice(
            format!(
                "@@ -{},{old_count} +{},{new_count} @@",
                start(old_at, old_count),
                start(new_at, new_count)
            )
            .as_bytes(),
        );
        body.extend_from_slice(hunk.tail);
        for (marker, line) in kept {
            body.push(marker.byte());
            body.extend_from_slice(line.body);
            if line.no_newline {
                body.extend_from_slice(NO_NEWLINE);
            }
        }
    }
    if body.is_empty() {
        return Ok(None);
    }
    let mut built = rewrite_header(&parsed.header, old_total, new_total)?;
    built.extend(body);
    Ok(Some(built))
}

const SECTION: &[u8] = b"diff --git ";
const NO_NEWLINE: &[u8] = b"\\ No newline at end of file\n";
const DEV_NULL: &[u8] = b"/dev/null\n";
/// `diff.suppressBlankEmpty` drops the space before a blank context line.
const BLANK_CONTEXT: &[u8] = b"\n";

struct Parsed<'b> {
    header: Vec<&'b [u8]>,
    hunks: Vec<Hunk<'b>>,
}

struct Hunk<'b> {
    old: Span,
    new: Span,
    tail: &'b [u8],
    lines: Vec<Line<'b>>,
}

#[derive(Clone, Copy)]
struct Span {
    start: u32,
    count: u32,
}

impl Span {
    /// Git writes the line before an empty span.
    fn first(self) -> i64 {
        i64::from(self.start) + i64::from(self.count == 0)
    }
}

const fn start(first: i64, count: i64) -> i64 {
    if count == 0 { first - 1 } else { first }
}

struct Line<'b> {
    row: Row,
    body: &'b [u8],
    no_newline: bool,
}

#[derive(Clone, Copy)]
enum Row {
    Context { old: NonZeroU32, new: NonZeroU32 },
    Change(LinePick),
}

impl Row {
    fn names(self) -> impl Iterator<Item = LinePick> {
        let (old, new) = match self {
            Self::Context { old, new } => (Some(old), Some(new)),
            Self::Change(LinePick {
                side: LineSide::Deletions,
                line,
            }) => (Some(line), None),
            Self::Change(LinePick {
                side: LineSide::Additions,
                line,
            }) => (None, Some(line)),
        };
        [
            old.map(|line| LinePick {
                side: LineSide::Deletions,
                line,
            }),
            new.map(|line| LinePick {
                side: LineSide::Additions,
                line,
            }),
        ]
        .into_iter()
        .flatten()
    }

    fn kept(self, chosen: &BTreeSet<LinePick>, apply: Apply) -> Option<Marker> {
        let Self::Change(pick) = self else {
            return Some(Marker::Context);
        };
        if chosen.contains(&pick) {
            Some(Marker::Change(pick.side))
        } else if pick.side == apply.applies_to() {
            Some(Marker::Context)
        } else {
            None
        }
    }

    fn pick(self) -> LinePick {
        match self {
            Self::Context { old, .. } => LinePick {
                side: LineSide::Deletions,
                line: old,
            },
            Self::Change(pick) => pick,
        }
    }

    fn changes(self, side: LineSide) -> bool {
        matches!(self, Self::Change(pick) if pick.side == side)
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Marker {
    Context,
    Change(LineSide),
}

impl Marker {
    const fn byte(self) -> u8 {
        match self {
            Self::Context => b' ',
            Self::Change(LineSide::Deletions) => b'-',
            Self::Change(LineSide::Additions) => b'+',
        }
    }

    fn on(self, side: LineSide) -> bool {
        self == Self::Context || self == Self::Change(side)
    }
}

impl<'b> Parsed<'b> {
    fn read(patch: &'b [u8]) -> Result<Self, Refusal> {
        if !patch.ends_with(b"\n") {
            return Err(Refusal::Malformed);
        }
        let mut lines = patch.split_inclusive(|byte| *byte == b'\n').peekable();
        let first = lines
            .next()
            .filter(|line| line.starts_with(SECTION))
            .ok_or(Refusal::Malformed)?;
        if lines.clone().any(|line| line.starts_with(SECTION)) {
            return Err(Refusal::SecondSection);
        }
        let mut header = vec![first];
        while let Some(line) = lines.next_if(|line| !line.starts_with(b"@@ ")) {
            refuse_kind(line)?;
            header.push(line);
        }
        let mut hunks = Vec::new();
        while let Some(line) = lines.next() {
            let (old, new, tail) = hunk_header(line).ok_or(Refusal::Malformed)?;
            let mut hunk = Hunk {
                old,
                new,
                tail,
                lines: Vec::new(),
            };
            let (mut at_old, mut at_new) = (old.start, new.start);
            let (mut old_left, mut new_left) = (old.count, new.count);
            while old_left > 0
                || new_left > 0
                || lines.peek().is_some_and(|line| line.starts_with(b"\\"))
            {
                let line = lines.next().ok_or(Refusal::Malformed)?;
                let (marker, body) = match line {
                    BLANK_CONTEXT => (b' ', line),
                    _ => line
                        .split_first()
                        .map(|(marker, body)| (*marker, body))
                        .ok_or(Refusal::Malformed)?,
                };
                let row = match marker {
                    b'\\' => {
                        hunk.lines.last_mut().ok_or(Refusal::Malformed)?.no_newline = true;
                        continue;
                    }
                    b' ' => Row::Context {
                        old: take(&mut at_old, &mut old_left)?,
                        new: take(&mut at_new, &mut new_left)?,
                    },
                    b'-' => Row::Change(LinePick {
                        side: LineSide::Deletions,
                        line: take(&mut at_old, &mut old_left)?,
                    }),
                    b'+' => Row::Change(LinePick {
                        side: LineSide::Additions,
                        line: take(&mut at_new, &mut new_left)?,
                    }),
                    _ => return Err(Refusal::Malformed),
                };
                hunk.lines.push(Line {
                    row,
                    body,
                    no_newline: false,
                });
            }
            hunks.push(hunk);
        }
        Ok(Self { header, hunks })
    }

    fn chosen(&self, picks: Picks<'_>) -> Result<BTreeSet<LinePick>, Refusal> {
        match picks {
            Picks::Hunk(index) => {
                let hunk = usize::try_from(index)
                    .ok()
                    .and_then(|at| self.hunks.get(at))
                    .ok_or(Refusal::NoHunk {
                        index,
                        hunks: self.hunks.len(),
                    })?;
                Ok(hunk
                    .lines
                    .iter()
                    .filter_map(|line| match line.row {
                        Row::Change(pick) => Some(pick),
                        Row::Context { .. } => None,
                    })
                    .collect())
            }
            Picks::Lines(picks) => {
                let named: BTreeSet<LinePick> = self
                    .hunks
                    .iter()
                    .flat_map(|hunk| &hunk.lines)
                    .flat_map(|line| line.row.names())
                    .collect();
                match picks.iter().find(|pick| !named.contains(pick)) {
                    Some(pick) => Err(Refusal::NotInDiff(*pick)),
                    None => Ok(picks.iter().copied().collect()),
                }
            }
        }
    }
}

fn take(next: &mut u32, left: &mut u32) -> Result<NonZeroU32, Refusal> {
    *left = left.checked_sub(1).ok_or(Refusal::Malformed)?;
    let line = NonZeroU32::new(*next).ok_or(Refusal::Malformed)?;
    *next = next.checked_add(1).ok_or(Refusal::Malformed)?;
    Ok(line)
}

fn refuse_kind(line: &[u8]) -> Result<(), Refusal> {
    const MODES: [&[u8]; 4] = [
        b"old mode ",
        b"new mode ",
        b"deleted file mode ",
        b"new file mode ",
    ];
    if line.starts_with(b"copy from ") || line.starts_with(b"copy to ") {
        return Err(Refusal::Copy);
    }
    let octal = MODES
        .iter()
        .find_map(|prefix| line.strip_prefix(*prefix))
        .or_else(|| {
            let ids = line.strip_prefix(b"index ")?;
            Some(&ids[ids.iter().position(|byte| *byte == b' ')? + 1..])
        });
    match octal.map(|octal| Mode::parse(octal.strip_suffix(b"\n").unwrap_or(octal))) {
        None | Some(Some(Mode::File | Mode::Executable)) => Ok(()),
        Some(Some(mode)) => Err(Refusal::Mode(mode)),
        Some(None) => Err(Refusal::Malformed),
    }
}

/// `@@ -<start>[,<count>] +<start>[,<count>] @@<tail>`. A missing count is 1.
fn hunk_header(line: &[u8]) -> Option<(Span, Span, &[u8])> {
    let (old, rest) = span(line.strip_prefix(b"@@ -")?)?;
    let (new, rest) = span(rest.strip_prefix(b"+")?)?;
    Some((old, new, rest.strip_prefix(b"@@")?))
}

fn span(bytes: &[u8]) -> Option<(Span, &[u8])> {
    let end = bytes.iter().position(|byte| *byte == b' ')?;
    let number = |digits: &[u8]| {
        if digits.is_empty() || !digits.iter().all(u8::is_ascii_digit) {
            return None;
        }
        str::from_utf8(digits).ok()?.parse().ok()
    };
    let spec = &bytes[..end];
    let span = match spec.iter().position(|byte| *byte == b',') {
        Some(comma) => Span {
            start: number(&spec[..comma])?,
            count: number(&spec[comma + 1..])?,
        },
        None => Span {
            start: number(spec)?,
            count: 1,
        },
    };
    Some((span, &bytes[end + 1..]))
}

fn split_view_order<'h, 'b>(lines: &'h [Line<'b>]) -> Vec<&'h Line<'b>> {
    let mut out = Vec::with_capacity(lines.len());
    let mut rest = lines;
    while let Some(first) = rest.first() {
        if matches!(first.row, Row::Context { .. }) {
            out.push(first);
            rest = &rest[1..];
            continue;
        }
        let removed = rest
            .iter()
            .take_while(|line| line.row.changes(LineSide::Deletions))
            .count();
        let added = rest[removed..]
            .iter()
            .take_while(|line| line.row.changes(LineSide::Additions))
            .count();
        let (deletions, additions) = (&rest[..removed], &rest[removed..removed + added]);
        for row in 0..removed.max(added) {
            out.extend(deletions.get(row));
            out.extend(additions.get(row));
        }
        rest = &rest[removed + added..];
    }
    out
}

fn lines_on(kept: &[(Marker, &Line<'_>)], side: LineSide) -> Result<i64, Refusal> {
    let mut count = 0;
    let mut unended = None;
    for (_, line) in kept.iter().filter(|(marker, _)| marker.on(side)) {
        if let Some(last) = unended {
            return Err(Refusal::NoNewlineSuccessor { unended: last });
        }
        unended = line.no_newline.then(|| line.row.pick());
        count += 1;
    }
    Ok(count)
}

/// Git ends a `---` or `+++` line with a tab when the name holds a space.
struct Name<'b> {
    quoted: bool,
    rest: &'b [u8],
}

impl<'b> Name<'b> {
    fn of(label: &'b [u8], prefix: &[u8]) -> Option<Self> {
        let (quoted, label) = match label.strip_prefix(b"\"") {
            Some(inside) => (true, inside),
            None => (false, label),
        };
        Some(Self {
            quoted,
            rest: label.strip_prefix(prefix)?,
        })
    }

    fn with(&self, prefix: &[u8], rest: &[u8]) -> Vec<u8> {
        let quote: &[u8] = if self.quoted { b"\"" } else { b"" };
        [quote, prefix, rest].concat()
    }

    fn label(&self, prefix: &[u8]) -> Vec<u8> {
        self.with(prefix, self.rest)
    }

    fn bare(&self, prefix: &[u8]) -> Vec<u8> {
        let rest = self.rest.strip_suffix(b"\n").unwrap_or(self.rest);
        self.with(prefix, rest.strip_suffix(b"\t").unwrap_or(rest))
    }
}

fn rewrite_header(header: &[&[u8]], old_total: i64, new_total: i64) -> Result<Vec<u8>, Refusal> {
    const DROPPED: [&[u8]; 6] = [
        b"old mode ",
        b"new mode ",
        b"similarity index ",
        b"dissimilarity index ",
        b"rename from ",
        b"rename to ",
    ];
    let label = |prefix: &[u8]| {
        header
            .iter()
            .find_map(|line| line.strip_prefix(prefix))
            .ok_or(Refusal::Malformed)
    };
    let (minus, plus) = (label(b"--- ")?, label(b"+++ ")?);
    let keeps_creation = minus == DEV_NULL && old_total == 0;
    let keeps_deletion = plus == DEV_NULL && new_total == 0;
    let name = if plus == DEV_NULL {
        Name::of(minus, b"a/")
    } else {
        Name::of(plus, b"b/")
    }
    .ok_or(Refusal::Malformed)?;
    let keeps = |line: &[u8]| {
        if DROPPED.iter().any(|prefix| line.starts_with(prefix)) {
            false
        } else if line.starts_with(b"new file mode ") {
            keeps_creation
        } else if line.starts_with(b"deleted file mode ") {
            keeps_deletion
        } else if line.starts_with(b"index ") {
            keeps_creation || keeps_deletion
        } else {
            true
        }
    };
    let mut out = Vec::new();
    for line in header {
        if line.starts_with(SECTION) {
            out.extend_from_slice(SECTION);
            out.extend(name.bare(b"a/"));
            out.push(b' ');
            out.extend(name.bare(b"b/"));
            out.push(b'\n');
        } else if line.starts_with(b"--- ") && !keeps_creation {
            out.extend_from_slice(b"--- ");
            out.extend(name.label(b"a/"));
        } else if line.starts_with(b"+++ ") && !keeps_deletion {
            out.extend_from_slice(b"+++ ");
            out.extend(name.label(b"b/"));
        } else if keeps(line) {
            out.extend_from_slice(line);
        }
    }
    Ok(out)
}

#[cfg(test)]
pub(super) mod tests;
