use super::Result;

const MAX_LINES: usize = 8192;
const MAX_DISPLAY: usize = 1024 * 1024;

#[derive(Debug, PartialEq, Eq)]
pub enum Kind {
    Context,
    Removed,
    Added,
}

pub struct Line {
    pub kind: Kind,
    pub text: String,
}

/// A single contiguous hunk. Both sides start at the same one-based line.
pub struct Diff {
    pub path: String,
    pub creating: bool,
    pub start: usize,
    pub removed: usize,
    pub added: usize,
    pub lines: Vec<Line>,
}

fn literal(s: &str) -> String {
    let mut out = String::new();
    for c in s.chars() {
        match c {
            '"' | '\'' => out.push(c),
            _ => out.extend(c.escape_debug()),
        }
    }
    out
}
fn display(line: &str) -> String {
    let (body, end) = if let Some(s) = line.strip_suffix("\r\n") {
        (s, "\\r\\n")
    } else if let Some(s) = line.strip_suffix('\n') {
        (s, "\\n")
    } else {
        (line, "\\EOF")
    };
    let trimmed = body.trim_end_matches(' ');
    let mut out = literal(trimmed);
    for _ in trimmed.len()..body.len() {
        out.push_str("\\x20")
    }
    out.push_str(end);
    out
}

// A unique replacement can be shown as one removed/added region.
// Trim common edges in linear time without allocating an LCS matrix.
pub(super) fn build(path: &str, old: &str, new: &str, creating: bool) -> Result<Diff> {
    let mut a = old.split_inclusive('\n').peekable();
    let mut b = new.split_inclusive('\n').peekable();
    let mut prefix = 0usize;
    while a.peek().is_some() && a.peek() == b.peek() {
        a.next();
        b.next();
        prefix += 1;
    }
    let left = a.count();
    let right = b.count();
    let suffix = old
        .split_inclusive('\n')
        .rev()
        .zip(new.split_inclusive('\n').rev())
        .take(left.min(right))
        .take_while(|(a, b)| a == b)
        .count();
    let removed = left - suffix;
    let added = right - suffix;
    let skip = prefix.saturating_sub(3);
    let mut lines = Vec::new();
    let mut remaining = MAX_DISPLAY;
    let mut push = |kind, text| {
        let text = display(text);
        remaining = remaining
            .checked_sub(text.len())
            .ok_or("preview too large")?;
        if lines.len() == MAX_LINES {
            return Err("too many preview lines");
        }
        lines.push(Line { kind, text });
        Ok::<_, &'static str>(())
    };
    let mut before = old.split_inclusive('\n').skip(skip);
    for s in before.by_ref().take(prefix - skip) {
        push(Kind::Context, s)?
    }
    for s in before.by_ref().take(removed) {
        push(Kind::Removed, s)?
    }
    for s in new.split_inclusive('\n').skip(prefix).take(added) {
        push(Kind::Added, s)?
    }
    for s in before.take(3) {
        push(Kind::Context, s)?
    }
    Ok(Diff {
        path: literal(path),
        creating,
        start: skip + 1,
        removed,
        added,
        lines,
    })
}
