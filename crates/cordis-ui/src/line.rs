//! One line of editable text: what a chip's rename field edits.
//!
//! Byte offsets on character boundaries. The selection runs from `anchor`
//! to `head`; an empty one is the caret. Text an input method is still
//! composing is `marked`, a range of the text. Offsets an input method
//! speaks in are UTF-16, converted here.

use std::ops::Range;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Line {
    text: String,
    anchor: usize,
    head: usize,
    marked: Option<Range<usize>>,
}

impl Line {
    /// The whole text, selected, as a rename starts.
    pub fn selected(text: &str) -> Self {
        Self { text: text.to_owned(), anchor: 0, head: text.len(), marked: None }
    }

    pub fn text(&self) -> &str {
        &self.text
    }

    pub fn selection(&self) -> Range<usize> {
        self.anchor.min(self.head)..self.anchor.max(self.head)
    }

    pub fn head(&self) -> usize {
        self.head
    }

    pub fn marked(&self) -> Option<Range<usize>> {
        self.marked.clone()
    }

    /// Typing: the selection, or what is being composed, becomes `text`.
    pub fn insert(&mut self, text: &str) {
        let range = self.marked.take().unwrap_or_else(|| self.selection());
        self.replace(range, text);
    }

    /// An input method's composing text, in place of the selection or of
    /// what it composed before. Committed by `insert`, dropped by `unmark`.
    pub fn mark(&mut self, text: &str) {
        let range = self.marked.take().unwrap_or_else(|| self.selection());
        let start = range.start;
        self.replace(range, text);
        self.marked = (!text.is_empty()).then(|| start..start + text.len());
    }

    /// `insert`, over `range` when the input method names one: the accent
    /// popup replaces the letter that was held.
    pub fn insert_in(&mut self, range: Option<Range<usize>>, text: &str) {
        match range.and_then(|range| self.bounded(range)) {
            Some(range) => {
                self.marked = None;
                self.replace(range, text);
            }
            None => self.insert(text),
        }
    }

    /// `mark`, over `range` when the input method names one.
    pub fn mark_in(&mut self, range: Option<Range<usize>>, text: &str) {
        match range.and_then(|range| self.bounded(range)) {
            Some(range) => {
                let start = range.start;
                self.replace(range, text);
                self.marked = (!text.is_empty()).then(|| start..start + text.len());
            }
            None => self.mark(text),
        }
    }

    /// `range` when it lies in the text on character boundaries.
    fn bounded(&self, range: Range<usize>) -> Option<Range<usize>> {
        (range.start <= range.end
            && range.end <= self.text.len()
            && self.text.is_char_boundary(range.start)
            && self.text.is_char_boundary(range.end))
        .then_some(range)
    }

    pub fn unmark(&mut self) {
        self.marked = None;
    }

    pub fn backspace(&mut self) {
        self.delete_to(self.previous(self.head));
    }

    pub fn delete(&mut self) {
        self.delete_to(self.next(self.head));
    }

    /// ⌥⌫ and ⌃W: back to the start of the word.
    pub fn delete_word_backward(&mut self) {
        self.delete_to(self.previous_word(self.head));
    }

    /// ⌥⌦ and ⌥D: on to the end of the word.
    pub fn delete_word_forward(&mut self) {
        self.delete_to(self.next_word(self.head));
    }

    /// ⌘⌫ and ⌃U: back to the start of the line.
    pub fn delete_to_start(&mut self) {
        self.delete_to(0);
    }

    /// ⌃K: on to the end of the line.
    pub fn delete_to_end(&mut self) {
        self.delete_to(self.text.len());
    }

    /// The selection when there is one; otherwise from the caret to `to`.
    fn delete_to(&mut self, to: usize) {
        let range = self.selection();
        if range.is_empty() {
            self.replace(self.head.min(to)..self.head.max(to), "");
        } else {
            self.replace(range, "");
        }
    }

    /// Takes the selection out, for ⌘X; empty when nothing is selected.
    pub fn cut(&mut self) -> String {
        let range = self.selection();
        let taken = self.text[range.clone()].to_owned();
        if !range.is_empty() {
            self.replace(range, "");
        }
        taken
    }

    pub fn left(&mut self, extend: bool) {
        let range = self.selection();
        let to = if !extend && !range.is_empty() { range.start } else { self.previous(self.head) };
        self.move_to(to, extend);
    }

    pub fn right(&mut self, extend: bool) {
        let range = self.selection();
        let to = if !extend && !range.is_empty() { range.end } else { self.next(self.head) };
        self.move_to(to, extend);
    }

    /// ⌥← and ⌥B: to the start of this word, or of the one before.
    pub fn word_left(&mut self, extend: bool) {
        self.move_to(self.previous_word(self.head), extend);
    }

    /// ⌥→ and ⌥F: to the end of this word, or of the one after.
    pub fn word_right(&mut self, extend: bool) {
        self.move_to(self.next_word(self.head), extend);
    }

    pub fn home(&mut self, extend: bool) {
        self.move_to(0, extend);
    }

    pub fn end(&mut self, extend: bool) {
        self.move_to(self.text.len(), extend);
    }

    pub fn select_all(&mut self) {
        self.anchor = 0;
        self.head = self.text.len();
    }

    /// UTF-16 units before byte offset `at`.
    pub fn utf16(&self, at: usize) -> usize {
        self.text[..at.min(self.text.len())].encode_utf16().count()
    }

    /// The byte offset after `units` UTF-16 units, on a character boundary.
    pub fn from_utf16(&self, units: usize) -> usize {
        let mut seen = 0;
        for (offset, c) in self.text.char_indices() {
            if seen >= units {
                return offset;
            }
            seen += c.len_utf16();
        }
        self.text.len()
    }

    /// Moves to a byte offset, preserving the anchor when extending a selection.
    pub fn move_to(&mut self, to: usize, extend: bool) {
        let to = self.text.floor_char_boundary(to);
        self.head = to;
        if !extend {
            self.anchor = to;
        }
    }

    /// Selects the word under a pointer. Whitespace and punctuation have
    /// their own spans.
    pub fn select_word_at(&mut self, at: usize) {
        let mut at = self.text.floor_char_boundary(at);
        if at == self.text.len() {
            at = self.previous(at);
        }
        let Some(character) = self.text[at..].chars().next() else { return };
        let same_kind = |candidate: char| {
            (is_word(character) && is_word(candidate))
                || (character.is_whitespace() && candidate.is_whitespace())
        };
        let start = self.text[..at]
            .char_indices()
            .rev()
            .take_while(|(_, c)| same_kind(*c))
            .last()
            .map_or(at, |(offset, _)| offset);
        let end = at + character.len_utf8();
        let end = self.text[end..]
            .chars()
            .take_while(|c| same_kind(*c))
            .fold(end, |offset, c| offset + c.len_utf8());
        self.anchor = start;
        self.head = end;
    }

    fn replace(&mut self, range: Range<usize>, text: &str) {
        self.text.replace_range(range.clone(), text);
        self.head = range.start + text.len();
        self.anchor = self.head;
    }

    fn previous(&self, at: usize) -> usize {
        self.text[..at].char_indices().next_back().map_or(0, |(offset, _)| offset)
    }

    fn next(&self, at: usize) -> usize {
        self.text[at..].chars().next().map_or(at, |c| at + c.len_utf8())
    }

    /// Past any gap, then past the word, as AppKit moves by words.
    fn previous_word(&self, at: usize) -> usize {
        let before = self.text[..at].char_indices().rev();
        let mut start = at;
        let mut in_word = false;
        for (offset, c) in before {
            if is_word(c) {
                in_word = true;
            } else if in_word {
                break;
            }
            start = offset;
        }
        start
    }

    fn next_word(&self, at: usize) -> usize {
        let mut in_word = false;
        for (offset, c) in self.text[at..].char_indices() {
            if is_word(c) {
                in_word = true;
            } else if in_word {
                return at + offset;
            }
        }
        self.text.len()
    }
}

fn is_word(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_rename_starts_selected_and_typing_replaces_it() {
        let mut line = Line::selected("ssh");
        line.insert("b");
        line.insert("astion");
        assert_eq!(line.text(), "bastion");
        assert_eq!(line.selection(), 7..7);
    }

    #[test]
    fn the_caret_moves_and_deletes_by_character() {
        let mut line = Line::selected("中文ab");
        line.end(false);
        line.backspace();
        line.home(false);
        line.right(false);
        line.delete();
        assert_eq!(line.text(), "中a");
        line.left(false);
        line.right(true);
        assert_eq!(&line.text()[line.selection()], "中");
        line.select_all();
        line.backspace();
        assert_eq!(line.text(), "");
        line.backspace();
        assert_eq!(line.text(), "");
    }

    #[test]
    fn an_arrow_collapses_a_selection_to_its_side() {
        let mut line = Line::selected("abc");
        line.left(false);
        assert_eq!(line.selection(), 0..0);
        line.select_all();
        line.right(false);
        assert_eq!(line.selection(), 3..3);
    }

    #[test]
    fn composing_replaces_itself_and_commits_once() {
        let mut line = Line::selected("x");
        line.mark("n");
        line.mark("ni");
        assert_eq!(line.text(), "ni");
        assert_eq!(line.marked(), Some(0..2));
        line.insert("你");
        assert_eq!(line.text(), "你");
        assert_eq!(line.marked(), None);
        line.mark("h");
        line.unmark();
        assert_eq!(line.text(), "你h");
    }

    // Press and hold `e`, pick `é`: the input method replaces the `e`.
    #[test]
    fn a_named_range_is_replaced_instead_of_the_selection() {
        let mut line = Line::selected("😀cafe");
        line.end(false);
        line.insert_in(Some(7..8), "é");
        assert_eq!(line.text(), "😀café");
        assert_eq!(line.selection(), 9..9);
        line.mark_in(Some(4..5), "ç");
        assert_eq!(line.text(), "😀çafé");
        assert_eq!(line.marked(), Some(4..6));
        line.insert_in(None, "C");
        assert_eq!(line.text(), "😀Café");
        // A range that is not in the text is the selection's, as before.
        line.insert_in(Some(2..90), "!");
        assert_eq!(line.text(), "😀C!afé");
    }

    #[test]
    fn words_are_runs_of_letters_and_the_gaps_are_crossed() {
        let mut line = Line::selected("ssh  lab-01.cordis_x");
        line.end(false);
        line.word_left(false);
        assert_eq!(line.head(), "ssh  lab-01.".len());
        line.word_left(false);
        assert_eq!(line.head(), "ssh  lab-".len());
        line.word_left(true);
        assert_eq!(&line.text()[line.selection()], "lab-");
        line.home(false);
        line.word_right(false);
        assert_eq!(line.head(), 3);
        line.word_right(false);
        assert_eq!(line.head(), "ssh  lab".len());
        line.end(false);
        line.word_right(false);
        assert_eq!(line.head(), line.text().len());
    }

    #[test]
    fn word_and_line_deletes_take_the_selection_first() {
        let mut line = Line::selected("git push origin");
        line.end(false);
        line.delete_word_backward();
        assert_eq!(line.text(), "git push ");
        line.home(false);
        line.delete_word_forward();
        assert_eq!(line.text(), " push ");
        line.end(false);
        line.left(false);
        line.delete_to_start();
        assert_eq!(line.text(), " ");
        let mut line = Line::selected("abc def");
        line.home(false);
        line.right(false);
        line.delete_to_end();
        assert_eq!(line.text(), "a");
        let mut line = Line::selected("abc def");
        line.delete_word_backward();
        assert_eq!(line.text(), "");
    }

    #[test]
    fn cut_takes_the_selection_and_leaves_a_caret() {
        let mut line = Line::selected("中文ab");
        line.home(false);
        line.right(true);
        assert_eq!(line.cut(), "中");
        assert_eq!(line.text(), "文ab");
        assert_eq!(line.cut(), "");
        assert_eq!(line.text(), "文ab");
    }

    #[test]
    fn utf16_offsets_land_on_characters() {
        let line = Line::selected("a😀b");
        assert_eq!(line.utf16(line.text().len()), 4);
        assert_eq!(line.from_utf16(1), 1);
        assert_eq!(line.from_utf16(3), 5);
        assert_eq!(line.from_utf16(9), 6);
    }
}
