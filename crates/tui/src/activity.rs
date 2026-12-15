use super::{App, clean};
use ragent_core::{agent::CallStatus, chat::Activity};

fn detail(a: &Activity) -> String {
    let status = match a.status {
        CallStatus::Succeeded => "✓",
        CallStatus::Failed => "✗ failed",
        CallStatus::Rejected => "✗ rejected",
        CallStatus::Unconfirmed => "? result unconfirmed",
        CallStatus::NotStarted => "· not started",
    };
    let mut line = format!("{status} {} {}", a.name, a.path);
    if let (Some(start), Some(limit)) = (a.start_line, a.limit) {
        line.push_str(&format!(" · start={start} limit={limit}"));
        if limit > 200 {
            line.push_str(" (cap 200)");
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
    pub(super) fn show_trace(&mut self) {
        if self.trace.is_empty() {
            self.log.push("No tool activity in the last turn".into());
        }
        for a in &self.trace {
            self.log.push(format!(
                "· turn {} step {} [{}] {}",
                a.turn,
                a.step,
                clean(&a.id).replace('\n', " "),
                detail(a)
            ));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use CallStatus::*;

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
        app.show_trace();
        for i in 1..=20 {
            assert!(app.log[i + 2].contains(&format!("[id{i}]")));
        }
        assert!(app.log[3].contains("start=1 "));
        assert!(app.log[5].contains("start=3 "));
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
