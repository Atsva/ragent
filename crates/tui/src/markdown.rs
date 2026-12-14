//! Commit complete logical lines once. Keep the unfinished line editable.
use pulldown_cmark::{Event, Parser, Tag};
use ratatui::prelude::{Color, Line, Span, Style};
use std::sync::LazyLock;
use syntect::{easy::HighlightLines, highlighting::ThemeSet, parsing::SyntaxSet};

static SYNTAX: LazyLock<SyntaxSet> = LazyLock::new(SyntaxSet::load_defaults_newlines);
static THEMES: LazyLock<ThemeSet> = LazyLock::new(ThemeSet::load_defaults);

struct Fence {
    marker: char,
    count: usize,
    highlighter: Option<HighlightLines<'static>>,
}

#[derive(Default)]
pub(super) struct Stream {
    fence: Option<Fence>,
    offset: usize,
    pub lines: Vec<Line<'static>>,
}

impl Stream {
    pub fn advance(&mut self, body: &str, mint: Style) {
        while let Some((line, _)) = body[self.offset..].split_once('\n') {
            self.commit(line, mint);
            self.offset += line.len() + 1;
        }
    }
    pub fn finish(&mut self, body: &str, mint: Style) {
        self.advance(body, mint);
        let last = &body[self.offset..];
        if !last.is_empty() || self.lines.is_empty() {
            self.commit(last, mint);
        }
    }
    fn commit(&mut self, text: &str, mint: Style) {
        let mut line = self.parse(text, mint);
        if self.lines.is_empty() {
            line.spans.insert(0, Span::styled("● ", mint));
        }
        self.lines.push(line);
    }
    pub fn preview(&self, body: &str, mint: Style) -> Line<'static> {
        let text = &body[self.offset..];
        let mut line = if self.fence.is_some() || fence(text).is_some() {
            Line::raw(text.to_owned())
        } else {
            prose(text, mint)
        };
        if self.lines.is_empty() {
            line.spans.insert(0, Span::styled("● ", mint));
        }
        line
    }
    fn parse(&mut self, text: &str, mint: Style) -> Line<'static> {
        if let Some(active) = &mut self.fence {
            let trimmed = text.trim();
            if trimmed.len() >= active.count && trimmed.chars().all(|c| c == active.marker) {
                self.fence = None;
                return Line::styled("─", Style::default().dim());
            }
            if text.len() <= 4096
                && let Some(h) = &mut active.highlighter
            {
                let input = format!("{text}\n");
                if let Ok(parts) = h.highlight_line(&input, &SYNTAX) {
                    return Line::from(
                        parts
                            .into_iter()
                            .map(|(style, s)| {
                                let c = style.foreground;
                                Span::styled(
                                    s.trim_end_matches('\n').to_owned(),
                                    Style::default().fg(Color::Rgb(c.r, c.g, c.b)),
                                )
                            })
                            .collect::<Vec<_>>(),
                    );
                }
            }
            return Line::raw(text.to_owned());
        }
        if let Some((marker, count, lang)) = fence(text) {
            let highlighter = if mint.fg.is_some() && !lang.is_empty() {
                SYNTAX
                    .find_syntax_by_token(lang)
                    .map(|syn| HighlightLines::new(syn, &THEMES.themes["base16-ocean.dark"]))
            } else {
                None
            };
            self.fence = Some(Fence {
                marker,
                count,
                highlighter,
            });
            return Line::styled(
                format!("─ {}", if lang.is_empty() { "code" } else { lang }),
                mint,
            );
        }
        prose(text, mint)
    }
}

fn fence(text: &str) -> Option<(char, usize, &str)> {
    let trimmed = text.trim_start();
    let marker = trimmed.chars().next()?;
    if !matches!(marker, '`' | '~') {
        return None;
    }
    let count = trimmed.chars().take_while(|c| *c == marker).count();
    let rest = &trimmed[count..];
    if count < 3 || rest.contains(marker) {
        return None;
    }
    Some((marker, count, rest.split_whitespace().next().unwrap_or("")))
}

fn prose(text: &str, mint: Style) -> Line<'static> {
    let mut spans = Vec::new();
    let mut body = text.trim_start();
    let indent = &text[..text.len() - body.len()];
    if !indent.is_empty() {
        spans.push(Span::raw(indent.to_owned()));
    }
    let mut base = Style::default();
    let hashes = body.chars().take_while(|c| *c == '#').count();
    if (1..=6).contains(&hashes) && body[hashes..].starts_with(' ') {
        body = &body[hashes + 1..];
        base = mint.bold();
    } else if ["- ", "* ", "+ "].iter().any(|p| body.starts_with(p)) {
        spans.push(Span::styled("• ", mint));
        body = &body[2..];
    } else if let Some(rest) = body.strip_prefix("> ") {
        spans.push(Span::styled("│ ", mint));
        body = rest;
        base = base.dim();
    }
    // A prefix keeps the parser in inline mode, preserving ordered-list numbers.
    if body.is_empty() {
        return Line::from(spans);
    }
    let source = format!("x {body}");
    let mut destination = None;
    let mut styles = vec![base];
    let mut prefix = true;
    // CommonMark leaves both delimiters literal when closing punctuation
    // touches a Han character. Only pair unescaped, literal text events.
    let mut opening: Option<usize> = None;
    let mut events = Parser::new(&source).into_offset_iter().peekable();
    while let Some((event, range)) = events.next() {
        let style = *styles.last().unwrap();
        if matches!(&event,Event::Text(t) if t.as_ref()=="*")
            && source[range.start..].starts_with("**")
            && !source[..range.start].ends_with(['\\', '*'])
            && !source[range.start + 2..].starts_with('*')
            && events
                .next_if(|(e, r)| {
                    r.start == range.end && matches!(e,Event::Text(t) if t.as_ref()=="*")
                })
                .is_some()
        {
            let before = &source[..range.start];
            let after = &source[range.start + 2..];
            if before.ends_with([
                '）', ')', '】', '》', '」', '』', '”', '：', '。', '！', '？',
            ]) && after.starts_with(|c: char| ('一'..='鿿').contains(&c))
                && let Some(index) = opening.take()
            {
                spans.remove(index);
                for span in &mut spans[index..] {
                    span.style = span.style.bold();
                }
                continue;
            }
            opening = (!after.is_empty() && !after.starts_with(char::is_whitespace))
                .then_some(spans.len());
            spans.push(Span::styled("**", style));
            continue;
        }
        match event {
            Event::Start(tag) => styles.push(match tag {
                Tag::Strong => style.bold(),
                Tag::Emphasis => style.italic(),
                Tag::Link { dest_url, .. } | Tag::Image { dest_url, .. } => {
                    destination = Some(super::clean(&dest_url).replace('\n', " "));
                    mint.underlined()
                }
                _ => style,
            }),
            Event::End(tag) => {
                if matches!(
                    tag,
                    pulldown_cmark::TagEnd::Link | pulldown_cmark::TagEnd::Image
                ) && let Some(url) = destination.take()
                    && !url.is_empty()
                    && spans.last().is_none_or(|s| s.content != url)
                {
                    spans.push(Span::styled(format!(" ({url})"), Style::default().dim()));
                }
                styles.pop();
            }
            Event::Text(s) | Event::InlineHtml(s) => {
                let value = if prefix {
                    s.strip_prefix("x ").unwrap_or(&s)
                } else {
                    &s
                };
                prefix = false;
                let value = super::clean(value).replace('\n', " ");
                if !value.is_empty() {
                    spans.push(Span::styled(value, style));
                }
            }
            Event::Code(s) => spans.push(Span::styled(s.into_string(), mint.bold())),
            _ => {}
        }
    }
    Line::from(spans)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn chinese_strong_after_parenthesis() {
        let style = Style::default();
        let line = prose("Rust 的**所有权（Ownership）**机制", style);
        assert_eq!(line.to_string(), "Rust 的所有权（Ownership）机制");
        assert!(
            line.spans
                .iter()
                .any(|s| s.content == "所有权（Ownership）" && s.style == style.bold())
        );
        assert_eq!(
            prose("看`**原文）**机制`", style).to_string(),
            "看**原文）**机制"
        );
        for literal in [
            "**未完成）",
            "a ** b",
            "没有开头）**机制",
            r"\**转义）**机制",
        ] {
            assert_eq!(
                prose(literal, style).to_string(),
                literal.trim_start_matches('\\')
            );
        }
    }

    #[test]
    fn inline_markup() {
        let mint = Style::default().cyan();
        assert_eq!(prose("# 标题", mint).to_string(), "标题");
        assert_eq!(prose("1. **你：** 你好", mint).to_string(), "1. 你： 你好");
        assert_eq!(
            prose("- `name` 和 *描述*", mint).to_string(),
            "• name 和 描述"
        );
        assert_eq!(
            prose("[文档](https://example.org)", mint).to_string(),
            "文档 (https://example.org)"
        );
        assert_eq!(prose("", mint).to_string(), "");
    }
    #[test]
    fn code_keeps_indent_and_literal_markers() {
        for (lang, code) in [
            ("python", "    print('**你好**')"),
            ("c", "    return 42;"),
            ("rust", "fn main() {}"),
        ] {
            let mut s = Stream::default();
            s.finish(&format!("```{lang}\n{code}\n```"), Style::default().cyan());
            assert_eq!(s.lines[1].to_string(), code);
            assert!(s.lines[1].spans.iter().any(|s| s.style.fg.is_some()));
        }
    }
    #[test]
    fn partial_fence_and_unknown_language() {
        let mut s = Stream::default();
        let style = Style::default();
        s.advance("``", style);
        assert!(s.lines.is_empty());
        s.finish("```unknown\n  **literal**", style);
        assert_eq!(s.lines[1].to_string(), "  **literal**");
    }
}
