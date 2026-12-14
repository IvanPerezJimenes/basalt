use unicode_width::UnicodeWidthChar;

/// A small multiline text buffer for SQL editing (no wrapping, horizontal scroll).
pub struct Editor {
    pub lines: Vec<Vec<char>>,
    pub row: usize,
    pub col: usize,
    pub scroll_y: usize,
    pub scroll_x: usize,
    desired_col: Option<usize>,
}

impl Default for Editor {
    fn default() -> Self {
        Self::new()
    }
}

impl Editor {
    pub fn new() -> Self {
        Self {
            lines: vec![Vec::new()],
            row: 0,
            col: 0,
            scroll_y: 0,
            scroll_x: 0,
            desired_col: None,
        }
    }

    pub fn text(&self) -> String {
        self.lines
            .iter()
            .map(|line| line.iter().collect::<String>())
            .collect::<Vec<_>>()
            .join("\n")
    }

    pub fn set_text(&mut self, text: &str) {
        let normalized = text.replace("\r\n", "\n").replace('\r', "\n");
        self.lines = normalized
            .split('\n')
            .map(|line| line.chars().collect())
            .collect();
        if self.lines.is_empty() {
            self.lines.push(Vec::new());
        }
        self.row = 0;
        self.col = 0;
        self.scroll_y = 0;
        self.scroll_x = 0;
        self.desired_col = None;
    }

    pub fn line_count(&self) -> usize {
        self.lines.len()
    }

    fn line_len(&self) -> usize {
        self.lines[self.row].len()
    }

    pub fn insert_char(&mut self, c: char) {
        if c == '\t' {
            self.insert_str("  ");
            return;
        }
        if c == '\n' {
            self.newline();
            return;
        }
        let col = self.col.min(self.line_len());
        self.lines[self.row].insert(col, c);
        self.col = col + 1;
        self.desired_col = None;
    }

    pub fn insert_str(&mut self, s: &str) {
        for c in s.chars() {
            if c == '\r' {
                continue;
            }
            if c == '\n' {
                self.newline();
            } else if c == '\t' {
                let col = self.col.min(self.line_len());
                self.lines[self.row].splice(col..col, [' ', ' ']);
                self.col = col + 2;
            } else {
                self.insert_char(c);
            }
        }
        self.desired_col = None;
    }

    pub fn newline(&mut self) {
        let col = self.col.min(self.line_len());
        let tail: Vec<char> = self.lines[self.row].split_off(col);
        self.lines.insert(self.row + 1, tail);
        self.row += 1;
        self.col = 0;
        self.desired_col = None;
    }

    pub fn backspace(&mut self) {
        let col = self.col.min(self.line_len());
        if col > 0 {
            self.lines[self.row].remove(col - 1);
            self.col = col - 1;
        } else if self.row > 0 {
            let current = self.lines.remove(self.row);
            self.row -= 1;
            self.col = self.lines[self.row].len();
            self.lines[self.row].extend(current);
        }
        self.desired_col = None;
    }

    pub fn delete(&mut self) {
        let col = self.col.min(self.line_len());
        if col < self.line_len() {
            self.lines[self.row].remove(col);
        } else if self.row + 1 < self.lines.len() {
            let next = self.lines.remove(self.row + 1);
            self.lines[self.row].extend(next);
        }
        self.desired_col = None;
    }

    pub fn move_left(&mut self) {
        if self.col > 0 {
            self.col -= 1;
        } else if self.row > 0 {
            self.row -= 1;
            self.col = self.line_len();
        }
        self.desired_col = None;
    }

    pub fn move_right(&mut self) {
        if self.col < self.line_len() {
            self.col += 1;
        } else if self.row + 1 < self.lines.len() {
            self.row += 1;
            self.col = 0;
        }
        self.desired_col = None;
    }

    pub fn move_up(&mut self) {
        let desired = *self.desired_col.get_or_insert(self.col);
        if self.row > 0 {
            self.row -= 1;
            self.col = desired.min(self.line_len());
            self.desired_col = Some(desired);
        }
    }

    pub fn move_down(&mut self) {
        let desired = *self.desired_col.get_or_insert(self.col);
        if self.row + 1 < self.lines.len() {
            self.row += 1;
            self.col = desired.min(self.line_len());
            self.desired_col = Some(desired);
        }
    }

    pub fn home(&mut self) {
        self.col = 0;
        self.desired_col = None;
    }

    pub fn end(&mut self) {
        self.col = self.line_len();
        self.desired_col = None;
    }

    pub fn word_left(&mut self) {
        let mut row = self.row;
        let mut col = self.col;
        if col == 0 {
            if row == 0 {
                return;
            }
            row -= 1;
            col = self.lines[row].len();
        }
        while col > 0 && self.lines[row][col - 1].is_whitespace() {
            col -= 1;
        }
        while col > 0 && !self.lines[row][col - 1].is_whitespace() {
            col -= 1;
        }
        self.row = row;
        self.col = col;
        self.desired_col = None;
    }

    pub fn word_right(&mut self) {
        let row = self.row;
        let mut col = self.col;
        let len = self.lines[row].len();
        if col >= len {
            if row + 1 < self.lines.len() {
                self.row = row + 1;
                self.col = 0;
            }
            self.desired_col = None;
            return;
        }
        while col < len && !self.lines[row][col].is_whitespace() {
            col += 1;
        }
        while col < len && self.lines[row][col].is_whitespace() {
            col += 1;
        }
        self.col = col;
        self.desired_col = None;
    }

    pub fn cursor_display_col(&self) -> usize {
        self.lines[self.row]
            .iter()
            .take(self.col)
            .map(|c| c.width().unwrap_or(0))
            .sum()
    }

    /// Byte offset of the cursor in `text()`.
    pub fn cursor_byte_offset(&self) -> usize {
        let mut offset = 0;
        for row in 0..self.row {
            offset += self.lines[row].iter().map(|c| c.len_utf8()).sum::<usize>() + 1;
        }
        offset + self.lines[self.row][..self.col.min(self.lines[self.row].len())]
            .iter()
            .map(|c| c.len_utf8())
            .sum::<usize>()
    }

    pub fn word_prefix(&self) -> (usize, String) {
        let line = &self.lines[self.row];
        let col = self.col.min(line.len());
        let mut start = col;
        while start > 0 {
            let c = line[start - 1];
            if c.is_alphanumeric() || c == '_' || c == '.' || c == '"' || c == '`' {
                start -= 1;
            } else {
                break;
            }
        }
        (start, line[start..col].iter().collect())
    }

    /// Replace the characters `start..cursor` on the current line with `text`.
    pub fn replace_from(&mut self, start: usize, text: &str) {
        let line = &mut self.lines[self.row];
        let start = start.min(line.len());
        let end = self.col.min(line.len()).max(start);
        line.splice(start..end, text.chars());
        self.col = start + text.chars().count();
        self.desired_col = None;
    }

    /// Keep the cursor inside the visible editor viewport.
    pub fn ensure_visible(&mut self, height: usize, width: usize) {
        let height = height.max(1);
        if self.row < self.scroll_y {
            self.scroll_y = self.row;
        } else if self.row >= self.scroll_y + height {
            self.scroll_y = self.row + 1 - height;
        }

        let cursor_x = self.cursor_display_col();
        let width = width.max(1);
        if cursor_x < self.scroll_x {
            self.scroll_x = cursor_x;
        } else if cursor_x >= self.scroll_x + width {
            self.scroll_x = cursor_x + 1 - width;
        }
    }

    /// Rows visible in the viewport, for rendering.
    pub fn visible_lines(&self, height: usize) -> std::ops::Range<usize> {
        let start = self.scroll_y.min(self.lines.len());
        let end = (start + height).min(self.lines.len());
        start..end
    }
}

#[cfg(test)]
mod tests {
    use super::Editor;

    #[test]
    fn insert_and_newline() {
        let mut ed = Editor::new();
        ed.insert_str("SELECT 1");
        ed.newline();
        ed.insert_str("FROM t");
        assert_eq!(ed.text(), "SELECT 1\nFROM t");
        assert_eq!((ed.row, ed.col), (1, 6));
    }

    #[test]
    fn backspace_joins_lines() {
        let mut ed = Editor::new();
        ed.insert_str("a\nb");
        assert_eq!((ed.row, ed.col), (1, 1));
        ed.backspace();
        ed.backspace();
        assert_eq!(ed.text(), "a");
        assert_eq!((ed.row, ed.col), (0, 1));
    }

    #[test]
    fn vertical_movement_keeps_column_when_possible() {
        let mut ed = Editor::new();
        ed.set_text("long line\nx\nanother line");
        ed.move_down();
        ed.move_down();
        ed.end();
        assert_eq!(ed.col, 12);
        ed.move_up();
        assert_eq!(ed.col, 1);
        ed.move_up();
        assert_eq!(ed.col, 9);
        ed.move_down();
        assert_eq!(ed.col, 1);
    }

    #[test]
    fn word_navigation() {
        let mut ed = Editor::new();
        ed.set_text("select * from users");
        ed.end();
        assert_eq!(ed.col, 19);
        ed.word_left();
        assert_eq!(ed.col, 14);
        ed.word_left();
        assert_eq!(ed.col, 9);
        ed.word_right();
        assert_eq!(ed.col, 14);
    }
}

#[cfg(test)]
mod completion_tests {
    use super::Editor;

    #[test]
    fn finds_word_prefix_including_dots() {
        let mut ed = Editor::new();
        ed.set_text("SELECT users.na");
        ed.end();
        let (start, prefix) = ed.word_prefix();
        assert_eq!(prefix, "users.na");
        assert_eq!(start, 7);
    }

    #[test]
    fn replaces_only_the_prefix() {
        let mut ed = Editor::new();
        ed.set_text("SELECT us");
        ed.end();
        let (start, _) = ed.word_prefix();
        ed.replace_from(start, "users");
        assert_eq!(ed.text(), "SELECT users");
        assert_eq!(ed.col, 12);
    }
}
