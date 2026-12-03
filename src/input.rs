//! A single-line text buffer with the cursor motions needed for vim-style editing.

#[derive(Debug, Default, Clone)]
pub struct Input {
    chars: Vec<char>,
    pub cursor: usize,
}

#[derive(PartialEq, Eq, Clone, Copy)]
enum Class {
    Space,
    Word,
    Punct,
}

fn class(c: char) -> Class {
    if c.is_whitespace() {
        Class::Space
    } else if c.is_alphanumeric() || c == '_' {
        Class::Word
    } else {
        Class::Punct
    }
}

impl Input {
    pub fn set(&mut self, s: &str) {
        self.chars = s.chars().collect();
        self.cursor = self.chars.len();
    }

    pub fn text(&self) -> String {
        self.chars.iter().collect()
    }

    pub fn chars(&self) -> &[char] {
        &self.chars
    }

    pub fn len(&self) -> usize {
        self.chars.len()
    }

    pub fn is_empty(&self) -> bool {
        self.chars.is_empty()
    }

    pub fn clear(&mut self) {
        self.chars.clear();
        self.cursor = 0;
    }

    pub fn insert(&mut self, c: char) {
        self.chars.insert(self.cursor, c);
        self.cursor += 1;
    }

    pub fn backspace(&mut self) {
        if self.cursor > 0 {
            self.cursor -= 1;
            self.chars.remove(self.cursor);
        }
    }

    /// Delete the character under the cursor.
    pub fn delete(&mut self) {
        if self.cursor < self.chars.len() {
            self.chars.remove(self.cursor);
        }
    }

    pub fn left(&mut self) {
        self.cursor = self.cursor.saturating_sub(1);
    }

    /// Move right; in insert mode the cursor may sit after the last char.
    pub fn right(&mut self, insert_mode: bool) {
        let max = if insert_mode { self.len() } else { self.len().saturating_sub(1) };
        self.cursor = (self.cursor + 1).min(max);
    }

    pub fn home(&mut self) {
        self.cursor = 0;
    }

    pub fn end(&mut self, insert_mode: bool) {
        self.cursor = if insert_mode { self.len() } else { self.len().saturating_sub(1) };
    }

    /// Normal mode keeps the cursor on a character, never past the end.
    pub fn clamp_normal(&mut self) {
        self.cursor = self.cursor.min(self.len().saturating_sub(1));
    }

    fn next_word_start(&self) -> usize {
        let n = self.len();
        let mut i = self.cursor;
        if i < n {
            let c0 = class(self.chars[i]);
            while i < n && class(self.chars[i]) == c0 && c0 != Class::Space {
                i += 1;
            }
        }
        while i < n && class(self.chars[i]) == Class::Space {
            i += 1;
        }
        i
    }

    /// vim `w`
    pub fn word_forward(&mut self) {
        self.cursor = self.next_word_start();
    }

    /// vim `b`
    pub fn word_back(&mut self) {
        self.cursor = self.prev_word_start();
    }

    fn prev_word_start(&self) -> usize {
        let mut i = self.cursor;
        while i > 0 && class(self.chars[i - 1]) == Class::Space {
            i -= 1;
        }
        if i > 0 {
            let c = class(self.chars[i - 1]);
            while i > 0 && class(self.chars[i - 1]) == c {
                i -= 1;
            }
        }
        i
    }

    /// vim `e`
    pub fn word_end(&mut self) {
        let n = self.len();
        if n == 0 {
            return;
        }
        let mut i = self.cursor + 1;
        while i < n && class(self.chars[i]) == Class::Space {
            i += 1;
        }
        if i < n {
            let c = class(self.chars[i]);
            while i + 1 < n && class(self.chars[i + 1]) == c {
                i += 1;
            }
        }
        self.cursor = i.min(n - 1);
    }

    /// Ctrl-w
    pub fn delete_word_back(&mut self) {
        let start = self.prev_word_start();
        self.chars.drain(start..self.cursor);
        self.cursor = start;
    }

    /// vim `dw`
    pub fn delete_word_forward(&mut self) {
        let end = self.next_word_start();
        self.chars.drain(self.cursor..end);
    }

    /// vim `cw`: like `ce`, changes to the end of the current word only.
    pub fn change_word(&mut self) {
        let n = self.len();
        if self.cursor >= n {
            return;
        }
        let c = class(self.chars[self.cursor]);
        let mut i = self.cursor;
        while i < n && class(self.chars[i]) == c {
            i += 1;
        }
        self.chars.drain(self.cursor..i);
    }

    /// vim `D`
    pub fn delete_to_end(&mut self) {
        self.chars.truncate(self.cursor);
    }

    /// Ctrl-u
    pub fn delete_to_start(&mut self) {
        self.chars.drain(..self.cursor);
        self.cursor = 0;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(s: &str, cursor: usize) -> Input {
        let mut i = Input::default();
        i.set(s);
        i.cursor = cursor;
        i
    }

    #[test]
    fn word_motions() {
        let mut i = at("foo-bar baz", 0);
        i.word_forward();
        assert_eq!(i.cursor, 3);
        i.word_forward();
        assert_eq!(i.cursor, 4);
        i.word_forward();
        assert_eq!(i.cursor, 8);
        i.word_back();
        assert_eq!(i.cursor, 4);
        i.word_end();
        assert_eq!(i.cursor, 6);
    }

    #[test]
    fn deletions() {
        let mut i = at("hello world", 11);
        i.delete_word_back();
        assert_eq!(i.text(), "hello ");
        let mut i = at("hello world", 0);
        i.delete_word_forward();
        assert_eq!(i.text(), "world");
        let mut i = at("hello world", 0);
        i.change_word();
        assert_eq!(i.text(), " world");
        let mut i = at("hello world", 5);
        i.delete_to_end();
        assert_eq!(i.text(), "hello");
        i.delete_to_start();
        assert_eq!(i.text(), "");
    }
}
