mod activity;
mod editor;
mod markdown;
use crossterm::{cursor, queue, style, terminal};
use crossterm::{
    event::{
        self, DisableBracketedPaste, EnableBracketedPaste, Event, KeyCode::*, KeyEventKind,
        KeyModifiers as M,
    },
    execute,
    terminal::{disable_raw_mode, enable_raw_mode},
};
use editor::Editor;
use ragent_core::chat::{Chat, Update};
use ragent_core::{Command, State};
use ratatui::prelude::{Color, Line, Modifier, Rect, Span, Style};
use std::io::Write;
use std::{
    env,
    io::{self, IsTerminal, stdout},
    time::{Duration, Instant},
};

const UNKNOWN_COMMAND: &str = "Unknown command · /help";
const HELP: &str = "Enter send · Ctrl+J newline · Esc stop · Ctrl+D exit\n↑↓ history · Ctrl+R search · Tab complete · @ files\nCtrl+A/E home/end · Ctrl+U/K erase · Ctrl+W delete word\n/tools available tools · /trace last turn · /usage tokens";
fn clean(s: &str) -> String {
    s.replace("\r\n", "\n")
        .replace('\r', "\n")
        .replace('\t', "    ")
        .chars()
        .filter(|c| *c == '\n' || !c.is_control())
        .collect()
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Diagnostic {
    Trace,
    Usage,
}

#[derive(Default)]
struct App {
    chat: Option<Chat>,
    model: String,
    partial: String,
    trace: Vec<ragent_core::chat::Activity>,
    committed: usize,
    diagnostic: Option<Diagnostic>,
    usage: String,
    edit: Editor,
    state: State,
    start: Option<Instant>,
    history: Vec<String>,
    index: usize,
    draft: String,
    menu: Vec<String>,
    selected: usize,
    search: bool,
    log: Vec<String>,
    transcript: Vec<String>,
    clear: bool,
    visible_from: usize,
}
impl App {
    fn refresh(&mut self) {
        self.selected = 0;
        self.menu.clear();
        let s = &self.edit.text;
        self.menu = if self.search {
            self.history
                .iter()
                .rev()
                .filter(|h| h.contains(s))
                .take(4)
                .cloned()
                .collect()
        } else if s.starts_with('/') {
            [
                "/help", "/new", "/history", "/clear", "/exit", "/tools", "/trace", "/usage",
            ]
            .into_iter()
            .filter(|c| c.starts_with(s))
            .map(String::from)
            .collect()
        } else if let Some(path) = s
            .split_whitespace()
            .last()
            .and_then(|w| w.strip_prefix('@'))
            .filter(|_| !s.ends_with(char::is_whitespace))
        {
            let dir = path.rsplit_once('/').map_or("", |(d, _)| d);
            if dir.starts_with('/') || dir.contains("..") {
                return;
            }
            let mut files: Vec<_> = std::fs::read_dir(if dir.is_empty() { "." } else { dir })
                .into_iter()
                .flatten()
                .flatten()
                .take(500)
                .filter_map(|f| {
                    let name = f.file_name().into_string().ok()?;
                    if name.starts_with('.') || name.chars().any(char::is_control) {
                        return None;
                    }
                    let p = format!(
                        "{}{}{}",
                        if dir.is_empty() {
                            String::new()
                        } else {
                            format!("{dir}/")
                        },
                        name,
                        if f.path().is_dir() { "/" } else { "" }
                    );
                    p.starts_with(path).then_some(format!("@{p}"))
                })
                .collect();
            files.sort();
            files.truncate(4);
            files
        } else {
            vec![]
        };
    }
    fn complete(&mut self) {
        if let Some(item) = self.menu.get(self.selected).cloned() {
            if !self.search && item.starts_with('@') {
                self.edit.text.truncate(self.edit.text.rfind('@').unwrap());
                self.edit.pos = self.edit.text.len();
                self.edit.insert(&item);
            } else {
                self.edit.set(item);
            }
            self.menu.clear();
            self.search = false;
        }
    }
    fn navigate(&mut self, down: bool) {
        if !self.menu.is_empty() {
            let n = self.menu.len();
            self.selected = (self.selected + if down { 1 } else { n - 1 }) % n;
            return;
        }
        if self.edit.vertical(down) {
            return;
        }
        if self.index == self.history.len() {
            self.draft = self.edit.text.clone();
        }
        self.index = if down {
            (self.index + 1).min(self.history.len())
        } else {
            self.index.saturating_sub(1)
        };
        self.edit
            .set(self.history.get(self.index).unwrap_or(&self.draft).clone());
    }
    fn tick(&mut self) {
        for _ in 0..128 {
            match self.chat.as_mut().and_then(Chat::poll) {
                Some(Update::Activity(a)) => self.activity(a),
                Some(Update::Cancelled) => {
                    self.finish(true);
                    break;
                }
                Some(Update::Text(delta)) => {
                    let delta = clean(&delta);
                    if !delta.is_empty() {
                        self.flush_activity();
                        self.partial.push_str(&delta);
                    }
                }
                Some(Update::Done(usage)) => {
                    self.usage = usage
                        .map(|u| format!(" · {} in / {} out", u.prompt_tokens, u.completion_tokens))
                        .unwrap_or_default();
                    self.stop(false);
                    break;
                }
                Some(Update::Error(error)) => {
                    self.partial.push_str(&format!(" ✗ {}", clean(&error)));
                    self.stop(false);
                    break;
                }
                None => break,
            }
        }
    }
    fn stop(&mut self, cancel: bool) {
        if cancel && let Some(chat) = &mut self.chat {
            // Drain through Finished, even if completion won the race.
            chat.cancel();
            self.tick();
            return;
        }
        self.finish(cancel);
    }
    fn finish(&mut self, cancel: bool) {
        self.flush_activity();
        if self
            .state
            .handle(if cancel {
                Command::Cancel
            } else {
                Command::Finish
            })
            .is_some()
        {
            self.log.push(format!(
                "● {}{}",
                std::mem::take(&mut self.partial),
                if cancel { " ■ Interrupted" } else { "" }
            ));
            self.start = None;
        }
    }
    fn submit(&mut self) -> bool {
        if self.search || (!self.menu.is_empty() && !self.edit.text.starts_with('/')) {
            self.complete();
            return false;
        }
        if !self.menu.is_empty() {
            self.complete();
        }
        if self.start.is_some() || self.edit.text.trim().is_empty() {
            return false;
        }
        let s = std::mem::take(&mut self.edit).text;
        self.index = self.history.len();
        self.draft.clear();
        self.diagnostic = match s.trim() {
            "/trace" => Some(Diagnostic::Trace),
            "/usage" => Some(Diagnostic::Usage),
            _ => None,
        };
        match s.trim() {
            "/exit" => return true,
            "/help" => self.log.push(HELP.into()),
            "/tools" => {
                let names = self.chat.as_ref().map(Chat::tool_names).unwrap_or_default();
                self.log.push(if names.is_empty() {
                    "No tools enabled".into()
                } else {
                    format!("Available tools · {}", names.join(", "))
                });
            }
            "/trace" | "/usage" => {}
            "/history" => {
                self.clear = true;
                self.transcript.append(&mut self.log);
                self.log = std::mem::take(&mut self.transcript);
            }
            "/clear" => self.clear = true,
            "/new" => {
                if let Some(chat) = &mut self.chat {
                    chat.reset();
                }
                self.trace.clear();
                self.committed = 0;
                self.usage.clear();
                self.history.clear();
                self.log.clear();
                self.visible_from = 0;
                self.transcript.clear();
                self.index = 0;
                self.log.push("New session".into());
            }
            _ if s.starts_with('/') => self.log.push(UNKNOWN_COMMAND.into()),
            _ => {
                self.log.push(format!("❯ {s}"));
                if let Some(chat) = &mut self.chat {
                    chat.start(s.clone());
                }
                self.trace.clear();
                self.committed = 0;
                self.usage.clear();
                self.history.push(s);
                self.index += 1;
                self.state.handle(Command::Start);
                self.start = Some(Instant::now());
            }
        }
        false
    }
    fn key(&mut self, k: event::KeyEvent) -> bool {
        let ctrl = k.modifiers.contains(M::CONTROL);
        let alt = k.modifiers.contains(M::ALT);
        let e = &mut self.edit;
        match k.code {
            Esc => {
                if self.search || !self.menu.is_empty() {
                    self.search = false;
                    self.menu.clear();
                } else {
                    self.stop(true);
                }
                return false;
            }
            Char('d') if ctrl => return e.text.is_empty(),
            Char('c') if ctrl => {
                if self.start.is_some() {
                    self.stop(true);
                    return false;
                }
                *e = Editor::default();
                self.search = false;
                self.index = self.history.len();
            }
            Char('l') if ctrl => self.clear = true,
            Char('r') if ctrl => self.search = !self.search,
            Char('j') if ctrl => e.insert("\n"),
            Enter if k.modifiers.contains(M::SHIFT) => e.insert("\n"),
            Enter => return self.submit(),
            Tab => {
                self.complete();
                return false;
            }
            Up | Down => {
                self.navigate(k.code == Down);
                return false;
            }
            Left => e.pos = e.left(),
            Right => e.pos = e.right(),
            Home => e.pos = e.home(),
            End => e.pos = e.end(),
            Char('a') if ctrl => e.pos = e.home(),
            Char('e') if ctrl => e.pos = e.end(),
            Char('u') if ctrl => e.erase(e.home(), e.pos),
            Char('k') if ctrl => e.erase(e.pos, e.end()),
            Char('w') if ctrl => e.erase(e.prev_word(), e.pos),
            Char('b') if alt => e.pos = e.prev_word(),
            Char('f') if alt => {
                let tail = &e.text[e.pos..];
                let word = tail.trim_start();
                e.pos +=
                    tail.len() - word.len() + word.find(char::is_whitespace).unwrap_or(word.len());
            }
            Backspace => e.erase(e.left(), e.pos),
            Delete => e.erase(e.pos, e.right()),
            Char('?') if e.text.is_empty() => self.log.push(HELP.into()),
            Char(c) if !ctrl && !alt && !c.is_control() => e.insert(&c.to_string()),
            _ => return false,
        }
        self.refresh();
        false
    }
}

// Only the live editor uses relative cursor movement. Completed messages are
// ordinary terminal lines, so scrollback can reflow without our old width.
#[derive(Default)]
struct Screen {
    stream: markdown::Stream,
    row: u16,
    reflow: bool,
    drawn: Option<Diagnostic>,
}

impl Screen {
    fn erase(&mut self, out: &mut impl Write) -> io::Result<()> {
        if self.row > 0 {
            queue!(out, cursor::MoveUp(self.row))?;
        }
        self.row = 0;
        queue!(
            out,
            cursor::MoveToColumn(0),
            terminal::Clear(terminal::ClearType::FromCursorDown)
        )
    }
}

fn paint(out: &mut impl Write, style: Style, text: &str) -> io::Result<()> {
    if style.add_modifier.contains(Modifier::DIM) {
        queue!(out, style::SetAttribute(style::Attribute::Dim))?;
    }
    if style.add_modifier.contains(Modifier::BOLD) {
        queue!(out, style::SetAttribute(style::Attribute::Bold))?;
    }
    if style.add_modifier.contains(Modifier::ITALIC) {
        queue!(out, style::SetAttribute(style::Attribute::Italic))?;
    }
    if style.add_modifier.contains(Modifier::UNDERLINED) {
        queue!(out, style::SetAttribute(style::Attribute::Underlined))?;
    }
    if let Some(color) = style.fg {
        let color = match color {
            Color::Rgb(r, g, b)
                if env::var("COLORTERM").is_ok_and(|v| v == "truecolor" || v == "24bit") =>
            {
                style::Color::Rgb { r, g, b }
            }
            Color::Rgb(r, g, b) => {
                style::Color::AnsiValue(16 + 36 * (r / 43) + 6 * (g / 43) + b / 43)
            }
            _ => style::Color::Cyan,
        };
        queue!(out, style::SetForegroundColor(color))?;
    }
    write!(out, "{text}")?;
    queue!(out, style::SetAttribute(style::Attribute::Reset))
}

fn separated(msg: &str) -> bool {
    msg.starts_with("❯ ") || msg.starts_with("● ") || matches!(msg, HELP | UNKNOWN_COMMAND)
}

fn message_lines(msg: &str, mint: Style) -> Vec<Line<'static>> {
    if let Some(body) = msg.strip_prefix("● ") {
        let mut stream = markdown::Stream::default();
        stream.finish(body, mint);
        return stream.lines;
    }
    let style = if msg.starts_with("❯ ") || msg.starts_with("ragent ") {
        mint
    } else if msg.starts_with(['✓', '·']) || matches!(msg, HELP | UNKNOWN_COMMAND | "New session")
    {
        Style::default().dim()
    } else {
        Style::default()
    };
    msg.split('\n')
        .map(|s| Line::styled(s.to_owned(), style))
        .collect()
}

fn write_line(out: &mut impl Write, line: &Line) -> io::Result<()> {
    for span in &line.spans {
        paint(out, line.style.patch(span.style), &span.content)?;
    }
    write!(out, "\r\n")
}

fn wrap(line: &Line, width: usize) -> Vec<Line<'static>> {
    use unicode_segmentation::UnicodeSegmentation;
    use unicode_width::UnicodeWidthStr;
    let mut rows = vec![Line::default()];
    let mut x = 0;
    for span in &line.spans {
        let mut part = String::new();
        let style = line.style.patch(span.style);
        for g in span.content.graphemes(true) {
            if x + g.width() > width {
                if !part.is_empty() {
                    rows.last_mut()
                        .unwrap()
                        .spans
                        .push(Span::styled(std::mem::take(&mut part), style));
                }
                rows.push(Line::default());
                x = 0;
            }
            part.push_str(g);
            x += g.width();
        }
        if !part.is_empty() {
            rows.last_mut()
                .unwrap()
                .spans
                .push(Span::styled(part, style));
        }
    }
    rows
}

fn repaint_tail(
    out: &mut impl Write,
    messages: &[String],
    live: &[Line<'static>],
    width: usize,
    mut budget: usize,
    mint: Style,
) -> io::Result<()> {
    let mut tail = vec![];
    let history = messages.iter().rev().flat_map(|msg| {
        let mut lines = message_lines(msg, mint);
        if separated(msg) {
            lines.insert(0, Line::default());
        }
        lines.into_iter().rev()
    });
    let live_lines = live
        .iter()
        .rev()
        .cloned()
        .chain((!live.is_empty()).then(Line::default));
    for line in live_lines.chain(history) {
        if budget == 0 {
            break;
        }
        let rows = wrap(&line, width);
        if rows.len() > budget {
            tail.extend(rows.into_iter().rev().take(budget));
            break;
        }
        budget -= rows.len();
        tail.push(line);
    }
    for line in tail.iter().rev() {
        write_line(out, line)?;
    }
    Ok(())
}

fn draw(t: &mut Screen, a: &mut App, mint: Style) -> io::Result<()> {
    let size = terminal::size()?;
    let mut frame = Vec::new();
    render(t, a, mint, size, &mut frame)?;
    let mut out = stdout().lock();
    out.write_all(&frame)?;
    out.flush()
}

fn render(
    t: &mut Screen,
    a: &mut App,
    mint: Style,
    (cols, rows): (u16, u16),
    out: &mut impl Write,
) -> io::Result<()> {
    let width = usize::from(cols);
    let screen_rows = usize::from(rows);
    let height = screen_rows.min(11);
    if width < 6 || height < 4 {
        return Ok(());
    }
    let area = Rect::new(0, 0, cols, height as u16);
    let (rows, x, y) = a.edit.layout(width - 2);
    let dim = Style::default().dim();
    let mut lines = Vec::<Line>::new();
    // During a resize the previous turn may end and another begin before a draw.
    if a.clear || a.log.iter().any(|m| m == "New session") {
        t.stream = markdown::Stream::default();
    }
    let mut completed = a
        .log
        .iter()
        .any(|m| m.starts_with("● "))
        .then(|| std::mem::take(&mut t.stream));
    let printed = t.stream.lines.len();
    if let Some(start) = a.start {
        t.stream.advance(&a.partial, mint);
        if height >= 7 && t.stream.lines.is_empty() {
            lines.push(Line::default());
        }
        let preview = if a.committed < a.trace.len() {
            a.recent().map(|s| Line::styled(s, dim)).collect()
        } else {
            wrap(&t.stream.preview(&a.partial, mint), width)
        };
        let n = height.saturating_sub(5 + lines.len());
        lines.extend(
            preview
                .into_iter()
                .rev()
                .take(n)
                .collect::<Vec<_>>()
                .into_iter()
                .rev(),
        );
        if height >= 5 {
            let spinner = "⠋⠙⠹⠸⠼⠴⠦⠧⠇⠏"
                .chars()
                .nth((start.elapsed().as_millis() / 90 % 10) as usize)
                .unwrap();
            lines.push(Line::styled(
                format!(
                    "{spinner} Working…  {:.1}s   Esc interrupt",
                    start.elapsed().as_secs_f32()
                ),
                mint,
            ));
        }
    }
    let rule = Line::styled("─".repeat(width), dim);
    lines.push(rule.clone());
    let limit = height - lines.len() - 2;
    let choices = a.menu.len().min(limit - 1);
    let visible = (limit - choices).min(rows.len());
    let offset = (y + 1).saturating_sub(visible);
    let cursor = (
        area.x + 2 + x as u16,
        area.y + (lines.len() + y - offset) as u16,
    );
    for (i, row) in rows.iter().enumerate().skip(offset).take(visible) {
        let value = if a.edit.text.is_empty() {
            Span::styled("Ask anything…", dim)
        } else {
            Span::raw(row.as_str())
        };
        lines.push(Line::from(vec![
            Span::styled(if i == 0 { "❯ " } else { "  " }, mint),
            value,
        ]));
    }
    lines.push(rule);
    let hint = if a.search {
        "History · Esc close"
    } else if a.start.is_some() {
        "draft only"
    } else {
        "/ commands · ? help"
    };
    lines.push(Line::styled(
        format!("{}{} · {hint}", a.model, a.usage),
        dim,
    ));
    for (i, item) in a
        .menu
        .iter()
        .enumerate()
        .skip((a.selected + 1).saturating_sub(choices))
        .take(choices)
    {
        lines.push(if i == a.selected {
            Line::styled(format!("❯ {item}"), mint)
        } else {
            Line::raw(format!("  {item}"))
        });
    }

    queue!(out, terminal::BeginSynchronizedUpdate, cursor::Hide)?;
    let draw_diagnostic = a.diagnostic.is_some() && (t.drawn != a.diagnostic || a.clear);
    if a.clear || t.reflow {
        queue!(
            out,
            terminal::Clear(terminal::ClearType::All),
            cursor::MoveTo(0, 0)
        )?;
        t.row = 0;
        if a.clear {
            a.visible_from = a.transcript.len();
            a.clear = false;
        } else {
            // Reflow only the visible tail. Reprinting the full trace here
            // would append it to terminal scrollback on every resize.
            let trace;
            let live = if a.diagnostic.is_some() && t.drawn == a.diagnostic {
                trace = a
                    .diagnostic_lines()
                    .map(|s| Line::styled(s, dim))
                    .collect::<Vec<_>>();
                trace.as_slice()
            } else {
                completed
                    .as_ref()
                    .map_or(&t.stream.lines[..printed], |s| s.lines.as_slice())
            };
            repaint_tail(
                out,
                &a.transcript[a.visible_from..],
                live,
                width,
                screen_rows - lines.len(),
                mint,
            )?;
        }
        t.reflow = false;
    } else {
        t.erase(out)?;
    }

    for msg in a.log.drain(..) {
        if let Some(body) = msg.strip_prefix("● ") {
            let mut stream = completed.take().unwrap_or_default();
            let emitted = stream.lines.len();
            stream.finish(body, mint);
            if emitted == 0 {
                write!(out, "\r\n")?;
            }
            for line in &stream.lines[emitted..] {
                write_line(out, line)?;
            }
        } else {
            if separated(&msg) {
                write!(out, "\r\n")?;
            }
            for line in message_lines(&msg, mint) {
                write_line(out, &line)?;
            }
        }
        a.transcript.push(msg);
    }
    if draw_diagnostic {
        for line in a.diagnostic_lines() {
            write_line(out, &Line::styled(line, dim))?;
        }
    }
    t.drawn = a.diagnostic;
    if t.stream.lines.len() > printed {
        if printed == 0 {
            write!(out, "\r\n")?;
        }
        for line in &t.stream.lines[printed..] {
            write_line(out, line)?;
        }
    }
    // Never let a live row wrap into another row during a remote resize.
    queue!(out, terminal::DisableLineWrap)?;
    for (i, line) in lines.iter().enumerate() {
        if i > 0 {
            write!(out, "\r\n")?;
        }
        for span in &line.spans {
            paint(
                out,
                line.style.patch(span.style),
                &span.content.replace('\n', " "),
            )?;
        }
    }
    let up = lines.len() as u16 - 1 - cursor.1;
    if up > 0 {
        queue!(out, cursor::MoveUp(up))?;
    }
    t.row = cursor.1;
    queue!(
        out,
        cursor::MoveToColumn(cursor.0),
        terminal::EnableLineWrap,
        cursor::Show,
        terminal::EndSynchronizedUpdate
    )
}

struct Restore;
impl Drop for Restore {
    fn drop(&mut self) {
        let _ = execute!(
            stdout(),
            DisableBracketedPaste,
            terminal::EnableLineWrap,
            crossterm::cursor::Show,
            terminal::EndSynchronizedUpdate
        );
        let _ = disable_raw_mode();
    }
}

pub fn run(model: String, chat: Chat) -> io::Result<()> {
    if !io::stdin().is_terminal() || !stdout().is_terminal() {
        return Err(io::Error::other("ragent requires an interactive terminal"));
    }
    let mut a = App {
        model,
        chat: Some(chat),
        ..App::default()
    };
    let branch = std::process::Command::new("git")
        .args(["branch", "--show-current"])
        .output()
        .ok()
        .filter(|o| o.status.success())
        .map(|o| clean(&String::from_utf8_lossy(&o.stdout)).trim().to_owned())
        .unwrap_or_default();
    let mut path = clean(&env::current_dir()?.to_string_lossy());
    if !branch.is_empty() {
        path.push_str(&format!(" · {branch}"));
    }
    a.log
        .extend([format!("ragent  {}", env!("CARGO_PKG_VERSION")), path]);
    if let Some(home) = env::var_os("HOME") {
        let dir = std::path::PathBuf::from(home).join(".ragent");
        if std::fs::create_dir_all(&dir).is_ok()
            && std::fs::File::create_new(dir.join("welcomed")).is_ok()
        {
            a.log
                .push("Enter send · Ctrl+J newline · Esc interrupt · Ctrl+D exit".into());
        }
    }
    let mint = if env::var_os("NO_COLOR").is_some() {
        Style::default().bold()
    } else if env::var("COLORTERM").is_ok_and(|v| v == "truecolor" || v == "24bit") {
        Style::default().fg(Color::Rgb(95, 215, 175))
    } else {
        Style::default().cyan()
    };
    enable_raw_mode()?;
    let _restore = Restore;
    execute!(stdout(), EnableBracketedPaste)?;
    let mut t = Screen::default();
    let mut resize_deadline: Option<Instant> = None;
    loop {
        a.tick();
        // Keep consuming input during a drag, but never paint with stale row offsets.
        if let Some(deadline) = resize_deadline {
            if !event::poll(deadline.saturating_duration_since(Instant::now()))? {
                resize_deadline = None;
                t.reflow = true;
                continue;
            }
        } else {
            draw(&mut t, &mut a, mint)?;
            if a.start.is_some() && !event::poll(Duration::from_millis(35))? {
                continue;
            }
        }
        match event::read()? {
            Event::Resize(_, _) => {
                resize_deadline = Some(Instant::now() + Duration::from_millis(120))
            }
            Event::Key(k) if k.kind != KeyEventKind::Release => {
                if a.key(k) {
                    break;
                }
            }
            Event::Paste(s) => {
                a.edit.insert(&clean(&s));
                a.refresh();
            }
            _ => {}
        }
    }
    t.erase(&mut stdout())?;
    stdout().flush()
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn cancel_keeps_draft() {
        let mut a = App::default();
        a.edit.insert("first");
        a.submit();
        a.edit.insert("second");
        a.submit();
        assert_eq!(a.history, ["first"]);
        a.stop(true);
        assert_eq!(a.edit.text, "second");
        assert!(a.log.last().unwrap().contains("Interrupted"));
        a.submit();
        assert_eq!(a.history.len(), 2);
    }
    #[test]
    fn history_restores_draft() {
        let mut a = App::default();
        a.edit.insert("first");
        a.submit();
        a.stop(true);
        a.edit.insert("draft");
        a.navigate(false);
        assert_eq!(a.edit.text, "first");
        a.navigate(true);
        assert_eq!(a.edit.text, "draft");
    }
    #[test]
    fn slash_completion() {
        let mut a = App::default();
        a.edit.insert("/he");
        a.refresh();
        a.complete();
        assert_eq!(a.edit.text, "/help");
    }
    #[test]
    fn paste_is_plain_text() {
        assert_eq!(clean("一\r\n二\x1b[0m"), "一\n二[0m");
    }
}

#[cfg(test)]
mod resize_tests {
    use super::*;
    #[test]
    fn consecutive_command_errors_keep_spacing_after_replay_and_resize() {
        let mut t = Screen::default();
        let mut a = App::default();
        a.log.push("● previous reply".into());
        for _ in 0..3 {
            a.edit.insert("/invalid");
            a.submit();
        }
        let initial = frame(&mut t, &mut a, (80, 24));
        a.edit.insert("/history");
        a.submit();
        let replay = frame(&mut t, &mut a, (80, 24));
        t.reflow = true;
        let resized = frame(&mut t, &mut a, (60, 20));
        for output in [initial, replay, resized] {
            let output = output.replace("\x1b[0m", "").replace("\x1b[2m", "");
            assert_eq!(output.matches("\r\n\r\nUnknown command · /help").count(), 3);
        }
    }

    #[test]
    fn completed_lines_are_committed_once_and_replayed_from_raw_text() {
        let mut t = Screen::default();
        let mut a = App::default();
        a.edit.insert("question");
        a.submit();
        a.partial = "**opening**\n".into();
        let first = frame(&mut t, &mut a, (80, 24));
        assert_eq!(first.matches("opening").count(), 1);
        a.partial.push_str("repeat\nrepeat\nend");
        let second = frame(&mut t, &mut a, (80, 24));
        assert!(!second.contains("opening"));
        assert_eq!(second.matches("repeat").count(), 2);
        a.stop(false);
        let last = frame(&mut t, &mut a, (80, 24));
        assert!(!last.contains("opening") && !last.contains("repeat"));
        assert!(a.transcript[1].contains("**opening**"));
        a.edit.insert("/history");
        a.submit();
        let replay = frame(&mut t, &mut a, (80, 24));
        assert_eq!(replay.matches("opening").count(), 1);
        assert_eq!(replay.matches("repeat").count(), 2);
        assert!(!replay.contains("**"));
    }

    fn frame(screen: &mut Screen, app: &mut App, size: (u16, u16)) -> String {
        let mut bytes = Vec::new();
        render(screen, app, Style::default(), size, &mut bytes).unwrap();
        let out = String::from_utf8(bytes).unwrap();
        assert!(!out.contains("\x1b[6n"));
        out
    }
    #[test]
    fn history_is_not_padded_wrapped_or_repeated() {
        let mut t = Screen::default();
        let mut a = App::default();
        a.edit.insert("中文 one long message");
        a.submit();
        let first = frame(&mut t, &mut a, (8, 8));
        assert!(first.contains("\r\n❯ 中文 one long message\x1b"));
        for w in [120, 20, 1, 0, 80] {
            for h in 0..16 {
                let f = frame(&mut t, &mut a, (w, h));
                assert!(!f.contains("one long message"));
            }
        }
        a.stop(true);
        frame(&mut t, &mut a, (90, 24));
        assert_eq!(a.transcript.len(), 2);
        assert!(a.transcript[1].contains("Interrupted"));
    }
    #[test]
    fn tiny_window_defers_output_and_preserves_draft() {
        let mut t = Screen::default();
        let mut a = App::default();
        a.edit.insert("first");
        a.submit();
        a.edit.insert("draft");
        assert!(frame(&mut t, &mut a, (2, 1)).is_empty());
        a.stop(false);
        let text = frame(&mut t, &mut a, (90, 20));
        assert!(text.contains("❯ first") && text.contains("● ") && text.contains("draft"));
        assert_eq!(a.transcript.len(), 2);
    }
}

#[cfg(test)]
mod reflow_tests {
    use super::*;
    fn redraw(t: &mut Screen, a: &mut App) -> String {
        t.reflow = true;
        let mut buf = Vec::new();
        render(t, a, Style::default(), (60, 18), &mut buf).unwrap();
        String::from_utf8(buf).unwrap()
    }
    #[test]
    fn reflow_keeps_stream_and_draft_without_replaying_old_history() {
        let mut a = App::default();
        let mut t = Screen::default();
        a.transcript.push("oldest".into());
        a.transcript
            .extend((0..30).map(|i| format!("❯ message {i}")));
        a.edit.insert("pending");
        a.submit();
        a.edit.insert("草稿");
        for _ in 0..3 {
            let output = redraw(&mut t, &mut a);
            assert!(!output.contains("oldest"));
            assert_eq!(output.matches("❯ pending").count(), 1);
            assert_eq!(output.matches("Working").count(), 1);
            assert_eq!(output.matches("草稿").count(), 1);
            assert_eq!(output.matches("─".repeat(60).as_str()).count(), 2);
            assert_eq!(a.transcript.len(), 32);
        }
        a.stop(true);
        let output = redraw(&mut t, &mut a);
        assert_eq!(output.matches("Interrupted").count(), 1);
        assert!(!output.contains("Working"));
    }
    #[test]
    fn clear_stays_clear_until_explicit_history() {
        let mut a = App::default();
        let mut t = Screen::default();
        a.transcript.push("hidden".into());
        a.edit.insert("/clear");
        a.submit();
        assert!(!redraw(&mut t, &mut a).contains("hidden"));
        assert!(!redraw(&mut t, &mut a).contains("hidden"));
        a.edit.insert("/history");
        a.submit();
        assert!(redraw(&mut t, &mut a).contains("hidden"));
        assert_eq!(a.transcript, ["hidden"]);
    }
}
