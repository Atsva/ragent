use super::*;
use std::fs;
use tempfile::tempdir;

#[test]
fn same_batch_and_stale_reads_cannot_authorize() {
    let dir = tempdir().unwrap();
    let file = dir.path().join("a");
    fs::write(&file, "first\nold").unwrap();
    let mut p = Planner::new(dir.path()).unwrap();
    let mut t = p.turn();
    assert_eq!(
        t.read_file("./a", 1, 1).unwrap(),
        "1: first\n[truncated] next start_line=2"
    );
    assert!(t.edit_file("a", "first", "ok").is_err());
    t.next_request();
    fs::write(&file, "first\nnew").unwrap();
    t.read_file("a", 1, 1).unwrap();
    assert!(t.edit_file("a", "first", "ok").is_err());
    t.read_file("a", 1, 1).unwrap();
    t.next_request();
    let plan = t.edit_file("a", "first", "ok").unwrap();
    t.revalidate(&plan).unwrap();
    fs::write(&file, "first\nexternal").unwrap();
    assert!(t.revalidate(&plan).is_err());
    assert_eq!(fs::read_to_string(file).unwrap(), "first\nexternal");
}

#[test]
fn completed_reads_persist_but_invalidations_survive_cancel() {
    let dir = tempdir().unwrap();
    fs::write(dir.path().join("a"), "aaa").unwrap();
    let mut p = Planner::new(dir.path()).unwrap();
    {
        let mut t = p.turn();
        t.read_file("a", 1, 1).unwrap();
        t.next_request();
    }
    let mut t = p.turn();
    assert!(t.edit_file("a", "aaa", "x").is_err());
    t.read_file("a", 1, 1).unwrap();
    t.next_request();
    t.complete();
    let mut t = p.turn();
    let plan = t.edit_file("a", "aaa", "x").unwrap();
    t.invalidate(plan);
    drop(t);
    assert!(p.turn().edit_file("a", "aaa", "x").is_err());
}

#[test]
fn exact_replacement_and_safe_preview() {
    let dir = tempdir().unwrap();
    let path = dir.path().join("a");
    let original = "中中中\r\nold\r\nend";
    fs::write(&path, original).unwrap();
    let mut p = Planner::new(dir.path()).unwrap();
    let mut t = p.turn();
    t.read_file("a", 1, 3).unwrap();
    t.next_request();
    for old in ["", "中中", "missing", "new"] {
        assert!(t.edit_file("a", old, "new").is_err());
    }
    let new = "中文\u{200b}\\u{200b}\u{202e}\x1b[0m\t ";
    let plan = t.edit_file("a", "old", new).unwrap();
    assert_eq!(plan.candidate(), format!("中中中\r\n{new}\r\nend"));
    let d = plan.diff();
    assert_eq!((d.removed, d.added, d.start), (1, 1, 1));
    assert_eq!(d.lines[1].kind, Kind::Removed);
    assert_eq!(
        d.lines[2].text,
        r"中文\u{200b}\\u{200b}\u{202e}\u{1b}[0m\t\x20\r\n"
    );
    assert_eq!(d.lines[3].text, r"end\EOF");
    let deletion = t.edit_file("a", "end", "").unwrap();
    assert_eq!(deletion.candidate(), "中中中\r\nold\r\n");
    assert_eq!(fs::read_to_string(path).unwrap(), original);
}

#[test]
fn creates_never_touch_disk_or_follow_links() {
    let dir = tempdir().unwrap();
    let root = dir.path();
    fs::write(root.join("file"), "x").unwrap();
    std::os::unix::fs::symlink("missing", root.join("link")).unwrap();
    std::os::unix::fs::symlink(".", root.join("alias")).unwrap();
    fs::hard_link(root.join("file"), root.join("hard")).unwrap();
    let mut p = Planner::new(root).unwrap();
    let mut t = p.turn();
    for path in [
        "bad/",
        "bad/.",
        "file",
        "link",
        "alias/x",
        "../x",
        ".git/x",
        "missing/x",
        "x.pem",
        "/x",
    ] {
        assert!(t.create_file(path, "").is_err());
    }
    t.read_file("hard", 1, 1).unwrap();
    t.next_request();
    assert!(t.edit_file("hard", "x", "y").is_err());
    let plan = t.create_file("new", "").unwrap();
    assert!(plan.diff().creating);
    assert!(plan.diff().lines.is_empty());
    t.revalidate(&plan).unwrap();
    assert_eq!(fs::read_dir(root).unwrap().count(), 4);
    fs::write(root.join("new"), "external").unwrap();
    assert!(t.revalidate(&plan).is_err());
}

#[test]
fn bounded_inputs_and_complete_long_lines() {
    let dir = tempdir().unwrap();
    let mut p = Planner::new(dir.path()).unwrap();
    let mut t = p.turn();
    let long = "a".repeat(MAX_FIELD);
    assert_eq!(
        t.create_file("a", &long).unwrap().diff().lines[0]
            .text
            .len(),
        MAX_FIELD + 4
    );
    for s in [long + "a", "\n".repeat(8193), "\0".into()] {
        assert!(t.create_file("a", &s).is_err());
    }
    for (name, data) in [
        ("bad", vec![255]),
        ("nul", vec![0]),
        ("big", vec![65; MAX_FILE + 1]),
    ] {
        fs::write(dir.path().join(name), data).unwrap();
        assert!(t.read_file(name, 1, 1).is_err());
    }
    fs::write(dir.path().join("full"), "a".repeat(MAX_FILE - 1) + "z").unwrap();
    t.read_file("full", 1, 1).unwrap();
    t.next_request();
    assert!(t.edit_file("full", "z", "zz").is_err());
    assert!(t.edit_file("full", "z", "b").is_err()); // escaped preview exceeds budget
}

#[test]
fn hunk_reconstructs_both_sides_with_bounded_context() {
    let dir = tempdir().unwrap();
    let before = "0\n1\n2\n3\nold\n4\n5\n6\n7\n";
    fs::write(dir.path().join("a"), before).unwrap();
    let mut p = Planner::new(dir.path()).unwrap();
    let mut t = p.turn();
    t.read_file("a", 5, 1).unwrap();
    t.next_request();
    for new in ["", "new\nmore\n", "new", "\n"] {
        let plan = t.edit_file("a", "old\n", new).unwrap();
        let d = plan.diff();
        assert_eq!(d.start, 2);
        for (exclude, expected) in [(Kind::Added, before), (Kind::Removed, plan.candidate())] {
            let mut rebuilt = String::from("0\n");
            for line in d.lines.iter().filter(|l| l.kind != exclude) {
                rebuilt.push_str(&line.text.replace("\\n", "\n"));
            }
            // Removing the newline merges the next line into the change.
            if new != "new" {
                rebuilt.push_str("7\n");
            }
            assert_eq!(rebuilt, expected);
        }
    }
}

#[test]
fn planning_does_not_expand_readonly_registry() {
    let dir = tempdir().unwrap();
    let registry = crate::workspace::registry(dir.path()).unwrap();
    assert_eq!(
        registry
            .definitions()
            .iter()
            .map(|d| d.name)
            .collect::<Vec<_>>(),
        ["list_dir", "read_file"]
    );
}
