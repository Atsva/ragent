use unicode_segmentation::UnicodeSegmentation;
use unicode_width::UnicodeWidthStr;

#[derive(Default)]
pub struct Editor {
    pub text: String,
    pub pos: usize,
}

impl Editor {
    pub fn insert(&mut self, s: &str) {
        self.text.insert_str(self.pos, s);
        self.pos += s.len();
        // Insertion can join the characters on either side into a single cluster.
        self.pos = self
            .text
            .grapheme_indices(true)
            .map(|(i, _)| i)
            .find(|i| *i >= self.pos)
            .unwrap_or(self.text.len());
    }
    pub fn set(&mut self, s: String) {
        self.pos = s.len();
        self.text = s;
    }
    pub fn left(&self) -> usize {
        self.text[..self.pos]
            .grapheme_indices(true)
            .next_back()
            .map_or(0, |(i, _)| i)
    }
    pub fn right(&self) -> usize {
        self.pos
            + self.text[self.pos..]
                .graphemes(true)
                .next()
                .map_or(0, str::len)
    }
    pub fn prev_word(&self) -> usize {
        let p = self.text[..self.pos].trim_end();
        p.rfind(char::is_whitespace)
            .map_or(0, |i| i + p[i..].chars().next().unwrap().len_utf8())
    }
    pub fn home(&self) -> usize {
        self.text[..self.pos].rfind('\n').map_or(0, |i| i + 1)
    }
    pub fn end(&self) -> usize {
        self.pos
            + self.text[self.pos..]
                .find('\n')
                .unwrap_or(self.text.len() - self.pos)
    }
    pub fn erase(&mut self, start: usize, end: usize) {
        self.text.drain(start..end);
        self.pos = start;
        self.insert("");
    }
    pub fn vertical(&mut self, down: bool) -> bool {
        let target = if down {
            self.end() + 1
        } else {
            self.home().saturating_sub(1)
        };
        if target > self.text.len() || (!down && self.home() == 0) {
            return false;
        }
        let col = self.text[self.home()..self.pos].width();
        self.pos = target;
        self.pos = self.home();
        let mut x = 0;
        for g in self.text[self.pos..self.end()].graphemes(true) {
            x += g.width();
            if x > col {
                break;
            }
            self.pos += g.len();
        }
        true
    }
    pub fn layout(&self, width: usize) -> (Vec<String>, usize, usize) {
        let mut rows = vec![String::new()];
        let mut x = 0;
        let mut cursor = (0, 0);
        for (i, g) in self
            .text
            .grapheme_indices(true)
            .chain([(self.text.len(), "")])
        {
            if g != "\n" && x > 0 && (x + g.width() > width || x == width) {
                rows.push(String::new());
                x = 0;
            }
            if i == self.pos {
                cursor = (x, rows.len() - 1);
            }
            if g == "\n" {
                rows.push(String::new());
                x = 0;
            } else {
                rows.last_mut().unwrap().push_str(g);
                x += g.width();
            }
        }
        (rows, cursor.0, cursor.1)
    }
}

#[test]
fn unicode_edit() {
    let mut e = Editor::default();
    e.insert("中文e\u{301}");
    assert_eq!(e.layout(4).1, 1);
    e.erase(e.left(), e.pos);
    assert_eq!(e.text, "中文");
    e.insert("\n测试");
    assert!(e.vertical(false));
    assert_eq!(e.pos, 6);
}
