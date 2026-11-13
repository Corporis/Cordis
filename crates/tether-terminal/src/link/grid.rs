//! Reconstructs logical terminal text around the pointed cell. The grid is
//! authoritative for soft wraps and wide cells. Hard breaks are kept until
//! the neighboring edge tokens give a reason to join them.

use std::ops::Range;

use alacritty_terminal::grid::{Dimensions, Grid, Row};
use alacritty_terminal::index::{Column, Line};
use alacritty_terminal::term::cell::{Cell, Flags};

use super::{Link, LinkSpan, LinkTarget, Token, classify, continues, tokens};
use crate::{Position, wide};

const LOOKAROUND: usize = 4096;
const MAX_ROWS: i32 = 256;
const MAX_HARD_BREAKS: usize = 8;
const MAX_MARKS: usize = 16;

pub(crate) fn at(grid: &Grid<Cell>, position: Position) -> Option<Link> {
    let view = View { grid, top: -(grid.display_offset() as i32) };
    let row = view.top + i32::from(position.row);
    let column = usize::from(position.column);
    if !view.visible(row) || column >= grid.columns() {
        return None;
    }
    let cells = view.cells(row);
    let column = if wide::is_right_half(cells, column) { column - 1 } else { column };
    if cells[Column(column)].flags.intersects(Flags::LEADING_WIDE_CHAR_SPACER | Flags::HIDDEN) {
        return None;
    }
    let region = view.region(row, column)?;
    let hyperlink = cells[Column(column)].hyperlink();
    let line = view.read(row, column, &region, hyperlink.is_some());
    let text = &line.content;
    let index = text.cells.iter().position(|cell| cell.row == row && cell.column == column)?;
    if let Some(hyperlink) = hyperlink {
        let same = |cell: &Glyph| {
            let cell = &view.cells(cell.row)[Column(cell.column)];
            !cell.flags.contains(Flags::HIDDEN) && cell.hyperlink().as_ref() == Some(&hyperlink)
        };
        let start = text.cells[..index].iter().rposition(|cell| !same(cell)).map_or(0, |i| i + 1);
        let end = index + text.cells[index..].iter().take_while(|cell| same(cell)).count();
        return Some(Link {
            text: text.value[text.offsets(start..end)].to_owned(),
            target: LinkTarget::Hyperlink(hyperlink.uri().to_owned()),
            spans: view.spans(&text.cells[start..end]),
        });
    }

    let byte = text.cells[index].byte;
    let token = tokens(&text.value).find(|token| token.range.contains(&byte))?;
    let initial = line.part(token)?;
    let mut bytes = initial.content.value.len();
    if bytes > LOOKAROUND {
        return None;
    }
    let (mut before, mut after) = (Vec::new(), Vec::new());
    for (earlier, parts) in [(true, &mut before), (false, &mut after)] {
        for _ in 0..MAX_HARD_BREAKS {
            let edge = parts.last().unwrap_or(&initial);
            let Some(next) = view.neighbor(edge, &region, earlier) else { break };
            if bytes + next.content.value.len() > LOOKAROUND {
                break;
            }
            bytes += next.content.value.len();
            parts.push(next);
        }
    }
    if !before.is_empty() || !after.is_empty() {
        let mut joined = Text { value: String::with_capacity(bytes), cells: Vec::new() };
        for part in before.iter().rev().chain(std::iter::once(&initial)).chain(&after) {
            // An explicit shell continuation is drawn but is absent from the path.
            if super::escaped_break(&joined.value) {
                joined.value.pop();
            }
            let offset = joined.value.len();
            joined.value.push_str(&part.content.value);
            joined.cells.extend(
                part.content.cells.iter().map(|cell| Glyph { byte: cell.byte + offset, ..*cell }),
            );
        }
        if let Some(link) = view.link(&joined, None, row, column) {
            return Some(link);
        }
    }
    view.link(&initial.content, initial.quote, row, column)
}

#[derive(Clone, Copy)]
struct Glyph {
    byte: usize,
    row: i32,
    column: usize,
    width: usize,
}

#[derive(Default)]
struct Text {
    value: String,
    cells: Vec<Glyph>,
}

impl Text {
    fn offsets(&self, cells: Range<usize>) -> Range<usize> {
        self.cells[cells.start].byte..self.cells.get(cells.end).map_or(self.value.len(), |g| g.byte)
    }
}

struct LogicalLine {
    content: Text,
    first: i32,
    last: i32,
    clipped_start: bool,
    clipped_end: bool,
}

struct Part {
    content: Text,
    previous: Option<i32>,
    next: Option<i32>,
    indented: bool,
    quote: Option<char>,
}

impl LogicalLine {
    fn part(&self, token: Token) -> Option<Part> {
        let range = token.range;
        let text = &self.content;
        if (self.clipped_start && range.start == 0)
            || (self.clipped_end && range.end == text.value.len())
        {
            return None;
        }
        let start = text.cells.partition_point(|g| g.byte < range.start);
        let end = text.cells.partition_point(|g| g.byte < range.end);
        if start == end {
            return None;
        }
        let first = text.cells[start].row;
        let last = text.cells[end - 1].row;
        let head = token.quote.is_none()
            && first == self.first
            && !self.clipped_start
            && text.value[..range.start].chars().all(char::is_whitespace);
        let tail = token.quote.is_none()
            && last == self.last
            && !self.clipped_end
            && text.value[range.end..].chars().all(char::is_whitespace);
        let cells = text.cells[start..end]
            .iter()
            .map(|cell| Glyph { byte: cell.byte - range.start, ..*cell })
            .collect();
        Some(Part {
            content: Text { value: text.value[range.clone()].to_owned(), cells },
            previous: head.then_some(first - 1),
            next: tail.then_some(last + 1),
            indented: head && range.start != 0,
            quote: token.quote,
        })
    }
}

struct View<'a> {
    grid: &'a Grid<Cell>,
    top: i32,
}

impl View<'_> {
    fn cells(&self, row: i32) -> &Row<Cell> {
        &self.grid[Line(row)]
    }

    fn visible(&self, row: i32) -> bool {
        (self.top..self.top + self.grid.screen_lines() as i32).contains(&row)
    }

    fn available(&self, row: i32) -> bool {
        (self.grid.topmost_line().0..=self.grid.bottommost_line().0).contains(&row)
    }

    /// A rule is a stroke continued in an adjacent row. A pipe in a command
    /// or a single box-drawing character is just a text delimiter.
    fn rule(&self, row: i32, column: usize) -> bool {
        is_rule(self.cells(row)[Column(column)].c)
            && [row - 1, row + 1]
                .into_iter()
                .any(|other| self.available(other) && is_rule(self.cells(other)[Column(column)].c))
    }

    fn region(&self, row: i32, column: usize) -> Option<Range<usize>> {
        if self.rule(row, column) {
            return None;
        }
        let columns = self.grid.columns();
        let left = (column.saturating_sub(LOOKAROUND)..column)
            .rev()
            .find(|col| self.rule(row, *col))
            .map_or(0, |col| col + 1);
        let right = (column + 1..columns.min(column + LOOKAROUND + 1))
            .find(|col| self.rule(row, *col))
            .unwrap_or(columns);
        Some(left..right)
    }

    fn same_boundaries(&self, row: i32, region: &Range<usize>) -> bool {
        (region.start == 0 || self.rule(row, region.start - 1))
            && (region.end == self.grid.columns() || self.rule(row, region.end))
    }

    fn wraps(&self, row: i32, region: &Range<usize>) -> bool {
        if !self.available(row) || !self.available(row + 1) {
            return false;
        }
        let cells = self.cells(row);
        let last = region.end - 1;
        let end = &cells[Column(last)];
        if region.start == 0 && region.end == self.grid.columns() {
            return end.flags.contains(Flags::WRAPLINE);
        }
        // A split can write a newline at its inner margin. Treat it as a
        // wrap only while the same rules enclose both rows.
        self.same_boundaries(row, region)
            && self.same_boundaries(row + 1, region)
            && (wide::is_right_half(cells, last)
                || end.c != ' '
                || end.flags.contains(Flags::LEADING_WIDE_CHAR_SPACER))
    }

    fn read(&self, row: i32, column: usize, region: &Range<usize>, explicit: bool) -> LogicalLine {
        let left = region.start.max(column.saturating_sub(LOOKAROUND));
        let right = region.end.min(column + LOOKAROUND + 1);
        let width = region.end - region.start;
        let (mut first, mut last) = (row, row);
        if left == region.start && right == region.end {
            let before = ((LOOKAROUND - (column - left)) / width).min(MAX_ROWS as usize) as i32;
            let after = ((LOOKAROUND - (right - column - 1)) / width).min(MAX_ROWS as usize) as i32;
            while first > row - before && self.wraps(first - 1, region) {
                first -= 1;
            }
            while last < row + after && self.wraps(last, region) {
                last += 1;
            }
        }
        let clipped_start = left != region.start || self.wraps(first - 1, region);
        let clipped_end = right != region.end || self.wraps(last, region);
        let mut content = Text::default();
        for row in first..=last {
            let cells = self.cells(row);
            let end = if row == last && !clipped_end {
                (left..right)
                    .rfind(|&col| {
                        let cell = &cells[Column(col)];
                        !matches!(cell.c, ' ' | '\t')
                            || wide::is_right_half(cells, col)
                            || cell.hyperlink().is_some()
                    })
                    .map_or(left, |col| col + 1)
            } else {
                right
            };
            for column in left..end {
                let cell = &cells[Column(column)];
                if cell.flags.contains(Flags::LEADING_WIDE_CHAR_SPACER)
                    || wide::is_right_half(cells, column)
                {
                    continue;
                }
                let width = usize::from(wide::width(cells, column)).min(right - column);
                content.cells.push(Glyph { byte: content.value.len(), row, column, width });
                let marks = cell.zerowidth().unwrap_or_default();
                if cell.flags.contains(Flags::HIDDEN)
                    || (!explicit && (cell.hyperlink().is_some() || marks.len() > MAX_MARKS))
                {
                    content.value.push('\0');
                    continue;
                }
                content.value.push(wide::published_char(cell.c));
                content.value.extend(marks.iter().take(MAX_MARKS));
            }
        }
        LogicalLine { content, first, last, clipped_start, clipped_end }
    }

    fn neighbor(&self, edge: &Part, region: &Range<usize>, earlier: bool) -> Option<Part> {
        let (row, column) =
            if earlier { (edge.previous?, region.end - 1) } else { (edge.next?, region.start) };
        if !self.available(row) || !self.same_boundaries(row, region) {
            return None;
        }
        if self.region(row, column).as_ref() != Some(region) {
            return None;
        }
        let line = self.read(row, column, region, false);
        if (earlier && line.last != row) || (!earlier && line.first != row) {
            return None;
        }
        let mut tokens = tokens(&line.content.value);
        let token = if earlier { tokens.last()? } else { tokens.next()? };
        let part = line.part(token)?;
        let joins = if earlier {
            part.next.is_some()
                && continues(&part.content.value, &edge.content.value, edge.indented)
        } else {
            part.previous.is_some()
                && continues(&edge.content.value, &part.content.value, part.indented)
        };
        joins.then_some(part)
    }

    fn link(&self, text: &Text, quote: Option<char>, row: i32, column: usize) -> Option<Link> {
        let hit = text.cells.iter().find(|g| g.row == row && g.column == column)?.byte;
        let (range, target) = classify(&text.value, quote)?;
        if !range.contains(&hit) {
            return None;
        }
        let start = text.cells.partition_point(|g| g.byte < range.start);
        let end = text.cells.partition_point(|g| g.byte < range.end);
        Some(Link {
            text: text.value[range].to_owned(),
            target,
            spans: self.spans(&text.cells[start..end]),
        })
    }

    fn spans(&self, cells: &[Glyph]) -> Vec<LinkSpan> {
        let mut spans: Vec<LinkSpan> = Vec::new();
        for cell in cells.iter().filter(|cell| self.visible(cell.row)) {
            let row = (cell.row - self.top) as u16;
            let start = cell.column as u16;
            let end = (cell.column + cell.width) as u16;
            match spans.last_mut() {
                Some(span) if span.row == row => span.end = end,
                _ => spans.push(LinkSpan { row, start, end }),
            }
        }
        spans
    }
}

fn is_rule(c: char) -> bool {
    matches!(
        c,
        '|' | '│'
            | '┃'
            | '║'
            | '┆'
            | '┇'
            | '┊'
            | '┋'
            | '╎'
            | '╏'
            | '├'
            | '┤'
            | '┼'
            | '╞'
            | '╡'
            | '╪'
            | '╫'
    )
}
