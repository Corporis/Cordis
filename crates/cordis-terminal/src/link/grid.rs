//! Reconstructs logical terminal text around the pointed cell. The grid is
//! authoritative for soft wraps and wide cells. Hard breaks are kept until
//! the neighboring edge tokens give a reason to join them.

use std::cell::RefCell;
use std::collections::HashMap;
use std::ops::Range;
use std::rc::Rc;

use ghostty_vt::screen::CellWide;

use super::{Link, LinkSpan, LinkTarget, Token, classify, continues, tokens};
use crate::{
    Cell, Position, ScreenSize, Viewport,
    ghostty::{Ghostty, GridCell},
};

const LOOKAROUND: usize = 4096;
const MAX_ROWS: i32 = 256;
const MAX_HARD_BREAKS: usize = 8;
const MAX_MARKS: usize = 16;

/// How far above a pointed row printed paths are read for their folders.
const NEARBY_ROWS: i32 = 200;
/// How many folders [`directories_near`] names at most.
const NEARBY_DIRECTORIES: usize = 8;

pub(crate) fn at(
    ghostty: &Ghostty,
    size: ScreenSize,
    viewport: Viewport,
    position: Position,
) -> Option<Link> {
    let view = View::new(ghostty, size, viewport)?;
    let row = view.top + i32::from(position.row);
    let column = usize::from(position.column);
    if !view.visible(row) || column >= view.columns() {
        return None;
    }
    let cells = view.cells(row);
    let column = if right_half(&cells, column) { column - 1 } else { column };
    let cell = &cells[column];
    if cell.wide == CellWide::SpacerHead || cell.cell.style.hidden {
        return None;
    }
    if cell.hyperlink {
        return view.hyperlink(row, column);
    }
    let region = view.region(row, column)?;
    let line = view.read(row, column, &region);
    let text = &line.content;
    let index = text.cells.iter().position(|cell| cell.row == row && cell.column == column)?;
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

/// The folders of the paths printed around a visible cell, in its pane:
/// its own line first, then the lines above it nearest first, then the
/// visible ones below. Relative folders stay relative; `.` is left out.
pub(crate) fn directories_near(
    ghostty: &Ghostty,
    size: ScreenSize,
    viewport: Viewport,
    position: Position,
) -> Vec<String> {
    let Some(view) = View::new(ghostty, size, viewport) else { return Vec::new() };
    let row = view.top + i32::from(position.row);
    let column = usize::from(position.column);
    if !view.visible(row) || column >= view.columns() {
        return Vec::new();
    }
    let Some(region) = view.region(row, column) else { return Vec::new() };
    let mut found = Vec::new();
    let line = view.read(row, region.start, &region);
    let (mut above, mut below) = (line.first - 1, line.last + 1);
    view.collect_directories(&line, &mut found);
    let oldest = view.oldest.max(row - NEARBY_ROWS);
    while above >= oldest && found.len() < NEARBY_DIRECTORIES {
        let line = view.pane_line(above, &region);
        above = line.as_ref().map_or(above, |line| line.first) - 1;
        line.inspect(|line| view.collect_directories(line, &mut found));
    }
    let bottom = view.top + i32::from(size.rows);
    while below < bottom && found.len() < NEARBY_DIRECTORIES {
        let line = view.pane_line(below, &region);
        below = line.as_ref().map_or(below, |line| line.last) + 1;
        line.inspect(|line| view.collect_directories(line, &mut found));
    }
    found.truncate(NEARBY_DIRECTORIES);
    found
}

/// The folder a printed path is in, or is: `build` for `build/build.sh`,
/// `/tmp/prev` for `/tmp/prev/`. A bare name names none.
fn directory_of(path: &str) -> Option<&str> {
    let folder = match path.strip_suffix('/') {
        Some(folder) => folder.trim_end_matches('/'),
        None => path.rsplit_once('/')?.0,
    };
    (!matches!(folder, "" | ".")).then_some(folder)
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
    ghostty: &'a Ghostty,
    top: i32,
    oldest: i32,
    bottom: i32,
    size: ScreenSize,
    rows: RefCell<HashMap<i32, Rc<[GridCell]>>>,
}

impl<'a> View<'a> {
    fn new(ghostty: &'a Ghostty, size: ScreenSize, viewport: Viewport) -> Option<Self> {
        let depth = i32::try_from(ghostty.history_depth()).ok()?;
        Some(View {
            ghostty,
            top: depth - viewport.offset as i32,
            oldest: depth - viewport.history as i32,
            bottom: depth + i32::from(size.rows),
            size,
            rows: RefCell::default(),
        })
    }

    /// The logical line through `row` within `region`, when that row is
    /// split the same way; another pane's text is not this one's.
    fn pane_line(&self, row: i32, region: &Range<usize>) -> Option<LogicalLine> {
        (self.available(row) && self.region(row, region.start).as_ref() == Some(region))
            .then(|| self.read(row, region.start, region))
    }

    fn collect_directories(&self, line: &LogicalLine, found: &mut Vec<String>) {
        let text = &line.content.value;
        for token in tokens(text) {
            let Some((_, LinkTarget::Path { path, .. })) =
                classify(&text[token.range.clone()], token.quote)
            else {
                continue;
            };
            if let Some(folder) = directory_of(&path)
                && !found.iter().any(|have| have == folder)
            {
                found.push(folder.to_owned());
            }
        }
    }

    fn cells(&self, row: i32) -> Rc<[GridCell]> {
        Rc::clone(self.rows.borrow_mut().entry(row).or_insert_with(|| {
            (0..self.size.columns)
                .map(|column| {
                    self.ghostty.grid_cell(row as usize, column).unwrap_or_else(|| GridCell {
                        cell: Cell::blank(),
                        wide: CellWide::Narrow,
                        hyperlink: false,
                    })
                })
                .collect()
        }))
    }

    fn columns(&self) -> usize {
        usize::from(self.size.columns)
    }

    fn visible(&self, row: i32) -> bool {
        (self.top..self.top + i32::from(self.size.rows)).contains(&row)
    }

    fn available(&self, row: i32) -> bool {
        (self.oldest..self.bottom).contains(&row)
    }

    /// A rule is a stroke continued in an adjacent row. A pipe in a command
    /// or a single box-drawing character is just a text delimiter.
    fn rule(&self, row: i32, column: usize) -> bool {
        is_rule(&self.cells(row)[column].cell.text)
            && [row - 1, row + 1]
                .into_iter()
                .any(|other| self.available(other) && is_rule(&self.cells(other)[column].cell.text))
    }

    fn region(&self, row: i32, column: usize) -> Option<Range<usize>> {
        if self.rule(row, column) {
            return None;
        }
        let columns = self.columns();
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
            && (region.end == self.columns() || self.rule(row, region.end))
    }

    fn wraps(&self, row: i32, region: &Range<usize>) -> bool {
        if !self.available(row) || !self.available(row + 1) {
            return false;
        }
        let cells = self.cells(row);
        let last = region.end - 1;
        let end = &cells[last];
        if region.start == 0 && region.end == self.columns() {
            return self.wraps_row(row);
        }
        // A split can write a newline at its inner margin. Treat it as a
        // wrap only while the same rules enclose both rows.
        self.same_boundaries(row, region)
            && self.same_boundaries(row + 1, region)
            && (right_half(&cells, last)
                || end.cell.text != " "
                || end.wide == CellWide::SpacerHead)
    }

    fn read(&self, row: i32, column: usize, region: &Range<usize>) -> LogicalLine {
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
                        let cell = &cells[col];
                        cell.cell.text != " " || right_half(&cells, col) || cell.hyperlink
                    })
                    .map_or(left, |col| col + 1)
            } else {
                right
            };
            for column in left..end {
                let cell = &cells[column];
                if cell.wide == CellWide::SpacerHead || right_half(&cells, column) {
                    continue;
                }
                let width = usize::from(cell.cell.width).min(right - column);
                content.cells.push(Glyph { byte: content.value.len(), row, column, width });
                if cell.cell.style.hidden
                    || cell.hyperlink
                    || cell.cell.text.chars().take(MAX_MARKS + 2).count() > MAX_MARKS + 1
                {
                    content.value.push('\0');
                } else {
                    content.value.push_str(&cell.cell.text);
                }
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
        let line = self.read(row, column, region);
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

    fn wraps_row(&self, row: i32) -> bool {
        self.ghostty
            .grid_ref(row as usize, 0)
            .and_then(|cell| cell.row().ok())
            .is_some_and(|row| row.is_wrapped() == Ok(true))
    }

    fn hyperlink(&self, row: i32, column: usize) -> Option<Link> {
        let point = (row, column);
        let uri = self.ghostty.hyperlink_uri(row as usize, column as u16)?;
        let formatted = self.format_link(point, point)?;
        let explicit = hyperlink_ids(&formatted).next().flatten().filter(|id| !id.is_empty());
        let positions: Vec<_> = if let Some(id) = explicit {
            // Ghostty's formatter emits the explicit id it stored in the
            // linked cell. Match it as well as the URI across visible rows.
            (self.top..self.top + i32::from(self.size.rows))
                .filter(|&row| {
                    self.ghostty
                        .grid_ref(row as usize, 0)
                        .and_then(|cell| cell.row().ok())
                        .is_some_and(|row| row.has_hyperlink() == Ok(true))
                })
                .flat_map(|row| {
                    let cells = self.cells(row);
                    let uri = &uri;
                    (0..self.columns()).filter_map(move |column| {
                        let cell = &cells[column];
                        if !cell.hyperlink
                            || cell.cell.style.hidden
                            || cell.wide == CellWide::SpacerHead
                            || right_half(&cells, column)
                            || !self
                                .ghostty
                                .hyperlink_uri(row as usize, column as u16)
                                .is_some_and(|value| value == *uri)
                        {
                            return None;
                        }
                        let point = (row, column);
                        let formatted = self.format_link(point, point)?;
                        (hyperlink_ids(&formatted).next() == Some(Some(id))).then_some(point)
                    })
                })
                .collect()
        } else {
            let start =
                std::iter::successors(Some(point), |&at| self.link_neighbor(at, true)).last()?;
            std::iter::successors(Some(start), |&at| self.link_neighbor(at, false)).collect()
        };

        let mut text = String::new();
        let mut spans: Vec<LinkSpan> = Vec::new();
        for (row, column) in positions {
            let cells = self.cells(row);
            let cell = &cells[column].cell;
            text.extend(cell.text.chars().take(MAX_MARKS + 1));
            let row = (row - self.top) as u16;
            let start = column as u16;
            let end = (column + usize::from(cell.width)).min(self.columns()) as u16;
            match spans.last_mut() {
                Some(span) if span.row == row && span.end == start => span.end = end,
                _ => spans.push(LinkSpan { row, start, end }),
            }
        }
        Some(Link { text, target: LinkTarget::Hyperlink(uri), spans })
    }

    fn format_link(
        &self,
        start: (i32, usize),
        end: (i32, usize),
    ) -> Option<ghostty_vt::alloc::Bytes> {
        self.ghostty
            .format_link_cells((start.0 as usize, start.1 as u16), (end.0 as usize, end.1 as u16))
    }

    fn link_neighbor(&self, at: (i32, usize), earlier: bool) -> Option<(i32, usize)> {
        let (row, column) = at;
        let cells = self.cells(row);
        let next = if earlier {
            if column > 0 {
                (row, column - 1)
            } else if self.visible(row - 1) && self.wraps_row(row - 1) {
                (row - 1, self.columns() - 1)
            } else {
                return None;
            }
        } else {
            let next = column + usize::from(cells[column].cell.width);
            if next < self.columns() && cells[next].wide != CellWide::SpacerHead {
                (row, next)
            } else if self.visible(row + 1) && self.wraps_row(row) {
                (row + 1, 0)
            } else {
                return None;
            }
        };
        let cells = self.cells(next.0);
        let mut column = next.1;
        if earlier && cells[column].wide == CellWide::SpacerHead {
            column = column.checked_sub(1)?;
        }
        if right_half(&cells, column) {
            column -= 1;
        }
        let next = (next.0, column);
        if cells[column].cell.style.hidden || !cells[column].hyperlink {
            return None;
        }
        let formatted = self.format_link(at.min(next), at.max(next))?;
        // Adjacent links with identical URIs are still separate when the
        // program opened them independently. Ghostty emits two OSC 8 opens.
        (hyperlink_ids(&formatted).count() == 1).then_some(next)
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

fn right_half(cells: &[GridCell], column: usize) -> bool {
    cells[column].wide == CellWide::SpacerTail
        && column.checked_sub(1).is_some_and(|previous| cells[previous].cell.width == 2)
}

/// Read the OSC 8 openings in Ghostty's own VT-format export. The closing
/// sequence has an empty URI, while a link without an explicit id has no id.
fn hyperlink_ids(vt: &[u8]) -> impl Iterator<Item = Option<&[u8]>> {
    vt.split(|&b| b == 0x1b).filter_map(|field| {
        let mut fields = field.strip_prefix(b"]8;")?.splitn(2, |&b| b == b';');
        let params = fields.next()?;
        let uri = fields.next()?;
        (!uri.is_empty()).then(|| params.strip_prefix(b"id="))
    })
}

fn is_rule(c: &str) -> bool {
    matches!(
        c,
        "|" | "│"
            | "┃"
            | "║"
            | "┆"
            | "┇"
            | "┊"
            | "┋"
            | "╎"
            | "╏"
            | "├"
            | "┤"
            | "┼"
            | "╞"
            | "╡"
            | "╪"
            | "╫"
    )
}
