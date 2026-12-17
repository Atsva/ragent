use super::{App, Diagnostic, clean};
use ragent_core::chat::{ReadKind, Usage, read_kinds};
use ragent_core::{agent::CallStatus, chat::Activity};

fn read_summary(first: usize, repeats: usize, retries: usize) -> String {
    let repeat = if repeats == 1 { "repeat" } else { "repeats" };
    let retry = if retries == 1 { "retry" } else { "retries" };
    format!("Reads · {first} distinct · {repeats} {repeat} · {retries} {retry}")
}

fn detail(a: &Activity) -> String {
    let status = match a.status {
        CallStatus::Succeeded => "✓",
        CallStatus::Failed => "✗ failed",
        CallStatus::Rejected => "✗ rejected",
        CallStatus::Unconfirmed => "? result unconfirmed",
        CallStatus::NotStarted => "· not started",
    };
    let mut line = format!("{status} {} {}", a.name, a.path);
    if a.name == "read_file" {
        let field = |v: Option<i64>| v.map_or_else(|| "?".to_string(), |n| n.to_string());
        line.push_str(&format!(
            " · start={} limit={}",
            field(a.start_line),
            field(a.limit)
        ));
        if a.limit.is_some_and(|n| n > ragent_core::READ_LIMIT)
            && matches!(a.status, CallStatus::Succeeded | CallStatus::Failed)
        {
            line.push_str(&format!(" (cap {})", ragent_core::READ_LIMIT));
        }
    }
    if let Some(e) = &a.error {
        line.push_str(&format!(" — {e}"));
    }
    clean(&line).replace('\n', " ")
}

fn compact(mut items: &[Activity]) -> Vec<String> {
    let mut lines = vec![];
    while let Some(first) = items.first() {
        let status = first.status;
        let n = items.iter().take_while(|a| a.status == status).count();
        let (run, rest) = items.split_at(n);
        match status {
            CallStatus::Succeeded if n > 3 => {
                let reads = run.iter().filter(|a| a.name == "read_file").count();
                let dirs = run.iter().filter(|a| a.name == "list_dir").count();
                lines.push(format!(
                    "✓ {n} successful · {reads} reads · {dirs} listings · /trace"
                ));
            }
            CallStatus::NotStarted => lines.push(format!("· {n} not started")),
            _ => lines.extend(run.iter().map(detail)),
        }
        items = rest;
    }
    lines
}

impl App {
    pub(super) fn activity(&mut self, item: Activity) {
        if !self.partial.is_empty() {
            self.log
                .push(format!("● {}", std::mem::take(&mut self.partial)));
        }
        self.trace.push(item);
    }
    pub(super) fn flush_activity(&mut self) {
        self.log.extend(compact(&self.trace[self.committed..]));
        self.committed = self.trace.len();
    }
    pub(super) fn recent(&self) -> impl Iterator<Item = String> + '_ {
        self.trace[self.committed..]
            .iter()
            .rev()
            .take(3)
            .rev()
            .map(detail)
    }
    pub(super) fn diagnostic_lines(&self) -> std::vec::IntoIter<String> {
        match self.diagnostic {
            Some(Diagnostic::Trace) => self.trace_lines().collect::<Vec<_>>().into_iter(),
            Some(Diagnostic::Usage) => self.usage_lines().into_iter(),
            None => Vec::new().into_iter(),
        }
    }
    fn usage_lines(&self) -> Vec<String> {
        let Some(report) = self
            .chat
            .as_ref()
            .map(|c| c.usage())
            .filter(|u| !u.steps().is_empty())
        else {
            return vec!["No model requests in the last turn".into()];
        };
        let tokens = |u: Option<Usage>| {
            u.map_or_else(
                || "unknown".into(),
                |u| format!("{} in / {} out", u.prompt_tokens, u.completion_tokens),
            )
        };
        let mut lines: Vec<_> = report
            .steps()
            .iter()
            .enumerate()
            .map(|(i, u)| format!("· step {} · {}", i + 1, tokens(*u)))
            .collect();
        lines.push(format!("Turn total · {}", tokens(report.total())));
        let (mut first, mut repeats, mut retries) = (0, 0, 0);
        for kind in read_kinds(&self.trace).flatten() {
            match kind {
                ReadKind::First => first += 1,
                ReadKind::Repeat => repeats += 1,
                ReadKind::Retry => retries += 1,
            }
        }
        if first > 0 {
            lines.push(read_summary(first, repeats, retries));
        }
        lines
    }
    fn trace_lines(&self) -> impl Iterator<Item = String> + '_ {
        self.trace
            .iter()
            .zip(read_kinds(&self.trace))
            .map(|(a, kind)| {
                let note = match kind {
                    Some(ReadKind::Repeat) => " · repeat",
                    Some(ReadKind::Retry) => " · retry",
                    _ => "",
                };
                format!(
                    "· turn {} step {} [{}] {}{note}",
                    a.turn,
                    a.step,
                    clean(&a.id).replace('\n', " "),
                    detail(a)
                )
            })
            .chain(
                self.trace
                    .is_empty()
                    .then(|| "No tool activity in the last turn".to_owned()),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use CallStatus::*;

    #[test]
    fn read_summary_pluralizes_counts_independently() {
        for (repeats, retries, expected) in [
            (0, 0, "0 repeats · 0 retries"),
            (1, 2, "1 repeat · 2 retries"),
            (2, 1, "2 repeats · 1 retry"),
        ] {
            assert_eq!(
                read_summary(3, repeats, retries),
                format!("Reads · 3 distinct · {expected}")
            );
        }
    }

    fn sample(i: usize, status: CallStatus) -> Activity {
        let read = i % 2 == 1;
        Activity {
            turn: 1,
            step: i / 8 + 1,
            id: format!("id{i}"),
            name: if read { "read_file" } else { "list_dir" }.into(),
            path: if read { "demo.rs" } else { "." }.into(),
            start_line: read.then_some(i as i64),
            limit: read.then_some(1),
            status,
            error: (status == Failed).then(|| "missing".into()),
        }
    }
    #[test]
    fn prose_splits_success_runs() {
        let mut app = App::default();
        app.partial.push_str("before");
        for i in 1..=3 {
            app.activity(sample(i, Succeeded));
        }
        app.flush_activity();
        app.partial.push_str("between");
        app.activity(sample(4, Succeeded));
        app.flush_activity();
        assert_eq!(app.log.len(), 6);
        assert_eq!(app.log[0], "● before");
        assert_eq!(app.log[4], "● between");
        assert!(app.log[5].contains("list_dir"));
        assert_eq!(app.trace.len(), 4);
    }

    #[test]
    fn diagnostics_switch_without_logging_or_requesting() {
        let mut app = App::default();
        for status in [Succeeded, Failed, Succeeded] {
            app.activity(sample(1, status));
        }
        app.flush_activity();
        let log = app.log.clone();
        app.edit.insert("/trace");
        app.submit();
        let lines: Vec<_> = app.diagnostic_lines().collect();
        assert!(lines[1].ends_with(" · repeat"));
        assert!(lines[2].ends_with(" · retry"));
        app.edit.insert("/usage");
        app.submit();
        assert_eq!(
            app.diagnostic_lines().next().unwrap(),
            "No model requests in the last turn"
        );
        assert_eq!(app.log, log);
        assert!(app.start.is_none());
    }
    #[test]
    fn trace_is_transient() {
        let mut app = App::default();
        app.activity(sample(1, Succeeded));
        app.flush_activity();
        let mut screen = crate::Screen::default();
        let draw = |app: &mut App, screen: &mut crate::Screen| {
            let mut out = vec![];
            crate::render(screen, app, crate::Style::default(), (90, 24), &mut out).unwrap();
            String::from_utf8(out).unwrap()
        };
        draw(&mut app, &mut screen);
        let history = app.transcript.clone();
        for i in 0..2 {
            app.edit.insert("/trace");
            app.submit();
            assert_eq!(
                draw(&mut app, &mut screen).matches("[id1]").count(),
                usize::from(i == 0)
            );
            assert_eq!(app.transcript, history);
        }
        screen.reflow = true;
        assert_eq!(draw(&mut app, &mut screen).matches("[id1]").count(), 1);
        app.edit.insert("/history");
        app.submit();
        assert!(!draw(&mut app, &mut screen).contains("[id1]"));
        assert_eq!(app.transcript, history);
    }
    #[test]
    fn mixed_calls_keep_order_and_ranges() {
        let mut app = App::default();
        for i in 1..=20 {
            app.activity(sample(i, if i == 9 { Failed } else { Succeeded }));
        }
        assert_eq!(app.recent().count(), 3);
        app.flush_activity();
        assert_eq!(app.log.len(), 3);
        assert!(app.log[0].contains("8 successful · 4 reads · 4 listings"));
        assert!(app.log[1].contains("demo.rs · start=9 limit=1 — missing"));
        assert!(app.log[2].contains("11 successful"));
        let lines: Vec<_> = app.trace_lines().collect();
        for i in 1..=20 {
            assert!(lines[i - 1].contains(&format!("[id{i}]")));
        }
        assert!(lines[0].contains("start=1 "));
        assert!(lines[2].contains("start=3 "));
    }
    #[test]
    fn interrupted_batch_is_committed_once() {
        let mut app = App::default();
        app.edit.insert("read");
        app.submit();
        app.edit.insert("draft");
        for (i, s) in [
            Succeeded,
            Succeeded,
            Succeeded,
            Succeeded,
            Failed,
            Unconfirmed,
            NotStarted,
            NotStarted,
        ]
        .into_iter()
        .enumerate()
        {
            app.activity(sample(i, s));
        }
        let mut screen = crate::Screen::default();
        let mut out = Vec::new();
        for size in [(20, 8), (1, 2), (60, 15)] {
            screen.reflow = true;
            crate::render(
                &mut screen,
                &mut app,
                crate::Style::default(),
                size,
                &mut out,
            )
            .unwrap();
        }
        app.stop(true);
        app.stop(true);

        assert_eq!(app.edit.text, "draft");
        assert_eq!(app.trace.len(), 8);
        assert_eq!(app.recent().count(), 0);
        for (line, part) in app.log[..].iter().zip([
            "4 successful",
            "failed",
            "unconfirmed",
            "2 not started",
            "Interrupted",
        ]) {
            assert!(line.contains(part));
        }
        assert_eq!(app.log.len(), 5);
        app.edit.set("/history".into());
        app.submit();
        out.clear();
        crate::render(
            &mut screen,
            &mut app,
            crate::Style::default(),
            (20, 10),
            &mut out,
        )
        .unwrap();
        let history = String::from_utf8(out).unwrap();
        for item in [
            "4 successful",
            "unconfirmed",
            "2 not started",
            "Interrupted",
        ] {
            assert_eq!(history.matches(item).count(), 1);
        }
    }
}
