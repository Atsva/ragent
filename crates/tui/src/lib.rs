mod editor;
use crossterm::{
    event::{
        self, DisableBracketedPaste, EnableBracketedPaste, Event, KeyCode::*, KeyEventKind,
        KeyModifiers as M,
    },
    execute,
    terminal::{disable_raw_mode, enable_raw_mode},
};
use editor::Editor;
use ragent_core::{Command, State};
use ratatui::{TerminalOptions, Viewport, prelude::*, widgets::Paragraph};
use std::{
    env,
    io::{self, IsTerminal, stdout},
    time::{Duration, Instant},
};

type Screen = Terminal<CrosstermBackend<io::Stdout>>;
const HELP: &str = "Enter send · Ctrl+J newline · Esc stop · Ctrl+D exit\n↑↓ history · Ctrl+R search · Tab complete · @ files\nCtrl+A/E home/end · Ctrl+U/K erase · Ctrl+W delete word";
const REPLY: &str = "This is a simulated reply. Try typing your next message while I stream, or press Esc to interrupt.\n你好，输入中文也可以。";
fn clean(s: &str) -> String {
    s.replace("\r\n", "\n")
        .replace('\r', "\n")
        .replace('\t', "    ")
        .chars()
        .filter(|c| *c == '\n' || !c.is_control())
        .collect()
}

#[derive(Default)]
struct App {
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
    clear: bool,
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
            ["/help", "/new", "/clear", "/exit"]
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
    fn reply(&self) -> String {
        REPLY
            .chars()
            .take(
                self.start
                    .map_or(0, |t| (t.elapsed().as_millis() / 35) as usize),
            )
            .collect()
    }
    fn stop(&mut self, cancel: bool) {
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
                self.reply(),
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
        match s.trim() {
            "/exit" => return true,
            "/help" => self.log.push(HELP.into()),
            "/clear" => self.clear = true,
            "/new" => {
                self.history.clear();
                self.index = 0;
                self.log.push("New session".into());
            }
            _ if s.starts_with('/') => self.log.push("Unknown command · /help".into()),
            _ => {
                self.log.push(format!("❯ {s}"));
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

fn draw(t: &mut Screen, a: &mut App, mint: Style) -> io::Result<()> {
    t.autoresize()?;
    let w = t.size()?.width;
    if a.clear {
        execute!(
            stdout(),
            crossterm::terminal::Clear(crossterm::terminal::ClearType::All),
            crossterm::cursor::MoveTo(0, 0)
        )?;
        *t = screen()?;
        a.clear = false;
    }
    for msg in a.log.drain(..) {
        let mut e = Editor::default();
        e.set(msg);
        let (mut rows, x, _) = e.layout(w.max(1) as usize);
        if x == 0 && rows.len() > 1 && rows.last().unwrap().is_empty() {
            rows.pop();
        }
        for chunk in rows.chunks(128) {
            t.insert_before(chunk.len() as u16, |b| {
                for (i, row) in chunk.iter().enumerate() {
                    let style = if row.starts_with("❯") || row.starts_with("ragent ") {
                        mint
                    } else {
                        Style::default()
                    };
                    b.set_string(0, i as u16, row, style);
                    // Inline history emits every cell, including wide glyph placeholders.
                    let mut skip = 0;
                    for x in 0..w {
                        let cell = &mut b[(x, i as u16)];
                        if skip > 0 {
                            cell.set_symbol("");
                            skip -= 1;
                        } else {
                            skip = unicode_width::UnicodeWidthStr::width(cell.symbol())
                                .saturating_sub(1);
                        }
                    }
                }
            })?;
        }
    }
    t.draw(|f| {
        let area = f.area();
        let width = area.width as usize;
        let height = area.height as usize;
        if width < 6 || height < 4 {
            f.render_widget("Resize", area);
            return;
        }
        let (rows, x, y) = a.edit.layout(width - 2);
        let dim = Style::default().dim();
        let mut lines = Vec::<Line>::new();
        if let Some(start) = a.start {
            let mut reply = Editor::default();
            reply.set(format!("● {}", a.reply()));
            let (parts, _, _) = reply.layout(width);
            let n = height.saturating_sub(5).min(3);
            lines.extend(
                parts
                    .iter()
                    .skip(parts.len().saturating_sub(n))
                    .cloned()
                    .map(Line::from),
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
            "mock · draft only"
        } else {
            "mock · / commands · ? help"
        };
        lines.push(Line::styled(hint, dim));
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
        f.render_widget(Paragraph::new(lines), area);
        f.set_cursor_position(cursor);
    })?;
    Ok(())
}

struct Restore;
impl Drop for Restore {
    fn drop(&mut self) {
        let _ = execute!(stdout(), DisableBracketedPaste, crossterm::cursor::Show);
        let _ = disable_raw_mode();
    }
}

pub fn run() -> io::Result<()> {
    if !io::stdin().is_terminal() || !stdout().is_terminal() {
        return Err(io::Error::other("ragent requires an interactive terminal"));
    }
    let mut a = App::default();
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
    let mut t = screen()?;
    loop {
        if a.start.is_some() && a.reply() == REPLY {
            a.stop(false);
        }
        draw(&mut t, &mut a, mint)?;
        if a.start.is_some() && !event::poll(Duration::from_millis(35))? {
            continue;
        }
        match event::read()? {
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
    t.clear()
}

fn screen() -> io::Result<Screen> {
    Terminal::with_options(
        CrosstermBackend::new(stdout()),
        TerminalOptions {
            viewport: Viewport::Inline(11),
        },
    )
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
