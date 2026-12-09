//! Box drawing, block elements and Powerline separators, drawn on the cell
//! grid rather than taken from a font.
//!
//! A font draws `│` and `█` to its own ascent and descent, not to our row:
//! the row is 1.2 of the size, so a block sits low and spills into the row
//! under it, and a face whose lines are shorter than the row leaves a seam
//! between every two rows of a tmux border. Ghostty, kitty, WezTerm and
//! Windows Terminal all draw these themselves for the same reason. Here they
//! are rectangles in whole pixels: a line in one cell meets the line in the
//! next exactly, whatever face is chosen.
//!
//! Curves and diagonals — rounded corners, `╱`, Powerline's triangles — are
//! sampled per pixel and drawn as pixels of partial coverage.
//!
//! Braille, the sextants and eighth blocks of Symbols for Legacy Computing,
//! and Powerline's diagonal separators are drawn here too, as Ghostty draws
//! them: a spinner or a plot made of them is a picture, and a picture made
//! of glyphs from three fallback faces does not line up. The rest of Legacy
//! Computing's mosaics and Powerline's flames and waves are left to the
//! font.

use crate::draw::{BgRect, Rgba};

/// A cell's edges, in whole pixels.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct CellBox {
    pub left: i32,
    pub top: i32,
    pub right: i32,
    pub bottom: i32,
}

impl CellBox {
    fn width(self) -> i32 {
        self.right - self.left
    }

    fn height(self) -> i32 {
        self.bottom - self.top
    }
}

/// Whether `character` is drawn here rather than by a font.
pub(crate) fn is_figure(character: char) -> bool {
    matches!(
        character,
        '\u{2500}'..='\u{259F}'
            | '\u{2800}'..='\u{28FF}'
            | '\u{E0B0}'..='\u{E0BF}'
            | '\u{1FB00}'..='\u{1FB3B}'
            | '\u{1FB70}'..='\u{1FB8B}'
    )
}

/// Draws `character` into `cell` with lines `light` pixels thick. False is a
/// character this module does not draw.
pub(crate) fn draw(
    character: char,
    cell: CellBox,
    light: i32,
    color: Rgba,
    out: &mut Vec<BgRect>,
) -> bool {
    if cell.width() <= 0 || cell.height() <= 0 || !is_figure(character) {
        return false;
    }
    let pen = Pen { cell, light: light.max(1), color, out };
    let code = character as u32;
    match code {
        0x2504..=0x250B | 0x254C..=0x254F => pen.dashes(code),
        0x2500..=0x254B => pen.lines(table(LIGHT_HEAVY, code - 0x2500)),
        0x2550..=0x256C => pen.lines(table(DOUBLE, code - 0x2550)),
        0x256D..=0x2570 => pen.arc(code),
        0x2571..=0x2573 => pen.diagonals(code),
        0x2574..=0x257F => pen.lines(table(HALVES, code - 0x2574)),
        0x2580..=0x259F => pen.block(code),
        0x2800..=0x28FF => pen.braille(code),
        0x1FB00..=0x1FB3B => pen.sextant(code),
        0x1FB70..=0x1FB8B => pen.eighths(code),
        0xE0B8..=0xE0BF => pen.diagonal_separator(code),
        _ => pen.powerline(code),
    }
    true
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Weight {
    None,
    Light,
    Heavy,
    Double,
}

/// Up, right, down and left of each character, four letters a character:
/// `.` none, `l` light, `h` heavy, `d` double. Dashed lines are `....` here
/// and drawn by [`Pen::dashes`].
const LIGHT_HEAVY: &str = concat!(
    ".l.l", ".h.h", "l.l.", "h.h.", "....", "....", "....", "....", // 2500
    "....", "....", "....", "....", ".ll.", ".hl.", ".lh.", ".hh.", // 2508
    "..ll", "..lh", "..hl", "..hh", "ll..", "lh..", "hl..", "hh..", // 2510
    "l..l", "l..h", "h..l", "h..h", "lll.", "lhl.", "hll.", "llh.", // 2518
    "hlh.", "hhl.", "lhh.", "hhh.", "l.ll", "l.lh", "h.ll", "l.hl", // 2520
    "h.hl", "h.lh", "l.hh", "h.hh", ".lll", ".llh", ".hll", ".hlh", // 2528
    ".lhl", ".lhh", ".hhl", ".hhh", "ll.l", "ll.h", "lh.l", "lh.h", // 2530
    "hl.l", "hl.h", "hh.l", "hh.h", "llll", "lllh", "lhll", "lhlh", // 2538
    "hlll", "llhl", "hlhl", "hllh", "hhll", "llhh", "lhhl", "hhlh", // 2540
    "lhhh", "hlhh", "hhhl", "hhhh", // 2548
);

const DOUBLE: &str = concat!(
    ".d.d", "d.d.", ".dl.", ".ld.", ".dd.", "..ld", "..dl", "..dd", // 2550
    "ld..", "dl..", "dd..", "l..d", "d..l", "d..d", "ldl.", "dld.", // 2558
    "ddd.", "l.ld", "d.dl", "d.dd", ".dld", ".ldl", ".ddd", "ld.d", // 2560
    "dl.l", "dd.d", "ldld", "dldl", "dddd", // 2568
);

const HALVES: &str = concat!(
    "...l", "l...", ".l..", "..l.", "...h", "h...", ".h..", "..h.", // 2574
    ".h.l", "l.h.", ".l.h", "h.l.", // 257C
);

fn table(table: &str, index: u32) -> [Weight; 4] {
    let at = index as usize * 4;
    let mut arms = [Weight::None; 4];
    for (arm, letter) in arms.iter_mut().zip(table.as_bytes()[at..at + 4].iter()) {
        *arm = match letter {
            b'l' => Weight::Light,
            b'h' => Weight::Heavy,
            b'd' => Weight::Double,
            _ => Weight::None,
        };
    }
    arms
}

/// Where an arm's lines lie across it: `low..high` overall; a double arm's
/// first line ends at `first_high` and its second starts at `second_low`.
#[derive(Debug, Clone, Copy)]
struct Across {
    low: i32,
    high: i32,
    first_high: i32,
    second_low: i32,
}

struct Pen<'a> {
    cell: CellBox,
    light: i32,
    color: Rgba,
    out: &'a mut Vec<BgRect>,
}

impl Pen<'_> {
    fn fill(&mut self, left: i32, top: i32, right: i32, bottom: i32, alpha: f32) {
        let (left, right) = (left.max(self.cell.left), right.min(self.cell.right));
        let (top, bottom) = (top.max(self.cell.top), bottom.min(self.cell.bottom));
        if left < right && top < bottom && alpha > 0.0 {
            self.out.push(BgRect {
                x: left as f32,
                y: top as f32,
                width: (right - left) as f32,
                height: (bottom - top) as f32,
                color: self.color.with_alpha(self.color.alpha * alpha),
            });
        }
    }

    fn thickness(&self, weight: Weight) -> i32 {
        if weight == Weight::Heavy { self.light * 2 } else { self.light }
    }

    /// Where a line of `weight` lies across an axis starting at `start`,
    /// `length` long: centred, in whole pixels.
    fn across(&self, weight: Weight, start: i32, length: i32) -> Across {
        if weight == Weight::Double {
            let low = start + (length - 3 * self.light) / 2;
            let high = low + 3 * self.light;
            Across { low, high, first_high: low + self.light, second_low: high - self.light }
        } else {
            let width = self.thickness(weight);
            let low = start + (length - width) / 2;
            Across { low, high: low + width, first_high: low + width, second_low: low }
        }
    }

    fn vertical(&self, weight: Weight) -> Across {
        self.across(weight, self.cell.left, self.cell.width())
    }

    fn horizontal(&self, weight: Weight) -> Across {
        self.across(weight, self.cell.top, self.cell.height())
    }

    /// Each arm runs from the centre to its edge. Toward the centre it stops
    /// where the arms across it begin, so a corner closes and a double line
    /// leaves the gaps of `╬` open. Arms overlap where they meet; what is
    /// painted is their union, each pixel once, or a translucent line would
    /// be darker at every joint.
    fn lines(mut self, arms: [Weight; 4]) {
        let mut strokes = Vec::new();
        self.arms(arms, &mut strokes);
        self.union(&strokes);
    }

    /// Paints the union of `strokes` (left, top, right, bottom): each row of
    /// pixels as its covered stretches, rows alike merged into one rect.
    fn union(&mut self, strokes: &[(i32, i32, i32, i32)]) {
        let CellBox { left, top, right, bottom } = self.cell;
        let stretches = |y: i32| -> Vec<(i32, i32)> {
            let mut row: Vec<(i32, i32)> = strokes
                .iter()
                .filter(|stroke| stroke.1 <= y && y < stroke.3)
                .map(|stroke| (stroke.0.max(left), stroke.2.min(right)))
                .filter(|(from, to)| from < to)
                .collect();
            row.sort_unstable();
            let mut merged: Vec<(i32, i32)> = Vec::new();
            for (from, to) in row {
                match merged.last_mut() {
                    Some(last) if from <= last.1 => last.1 = last.1.max(to),
                    _ => merged.push((from, to)),
                }
            }
            merged
        };
        let mut y = top;
        while y < bottom {
            let row = stretches(y);
            let mut end = y + 1;
            while end < bottom && stretches(end) == row {
                end += 1;
            }
            for (from, to) in row {
                self.fill(from, y, to, end, 1.0);
            }
            y = end;
        }
    }

    fn arms(&self, arms: [Weight; 4], strokes: &mut Vec<(i32, i32, i32, i32)>) {
        let [up, right, down, left] = arms;
        let present = |weight: Weight, across: Across| (weight != Weight::None).then_some(across);
        let ups = present(up, self.vertical(up));
        let downs = present(down, self.vertical(down));
        let lefts = present(left, self.horizontal(left));
        let rights = present(right, self.horizontal(right));
        let CellBox { left: x0, top: y0, right: x1, bottom: y1 } = self.cell;
        for (weight, toward_end, edge, horizontal) in [
            (right, true, x1, true),
            (left, false, x0, true),
            (down, true, y1, false),
            (up, false, y0, false),
        ] {
            if weight == Weight::None {
                continue;
            }
            let (cross, centre, sides) = if horizontal {
                (self.horizontal(weight), self.vertical(weight), [ups, downs])
            } else {
                (self.vertical(weight), self.horizontal(weight), [lefts, rights])
            };
            let lines = if weight == Weight::Double {
                vec![(cross.low, cross.first_high), (cross.second_low, cross.high)]
            } else {
                vec![(cross.low, cross.high)]
            };
            for (index, (low, high)) in lines.into_iter().enumerate() {
                let own_side = (weight == Weight::Double).then_some(sides[index]).flatten();
                let stop = match own_side {
                    Some(side) if toward_end => side.second_low,
                    Some(side) => side.first_high,
                    None if toward_end => {
                        sides.iter().flatten().map(|side| side.low).min().unwrap_or(centre.low)
                    }
                    None => {
                        sides.iter().flatten().map(|side| side.high).max().unwrap_or(centre.high)
                    }
                };
                let (from, to) = if toward_end { (stop, edge) } else { (edge, stop) };
                strokes.push(if horizontal {
                    (from, low, to, high)
                } else {
                    (low, from, high, to)
                });
            }
        }
    }

    fn dashes(mut self, code: u32) {
        let (count, weight, horizontal) = match code {
            0x2504 => (3, Weight::Light, true),
            0x2505 => (3, Weight::Heavy, true),
            0x2506 => (3, Weight::Light, false),
            0x2507 => (3, Weight::Heavy, false),
            0x2508 => (4, Weight::Light, true),
            0x2509 => (4, Weight::Heavy, true),
            0x250A => (4, Weight::Light, false),
            0x250B => (4, Weight::Heavy, false),
            0x254C => (2, Weight::Light, true),
            0x254D => (2, Weight::Heavy, true),
            0x254E => (2, Weight::Light, false),
            _ => (2, Weight::Heavy, false),
        };
        let (start, length) = if horizontal {
            (self.cell.left, self.cell.width())
        } else {
            (self.cell.top, self.cell.height())
        };
        let gap = (length / (count * 2)).max(1);
        let cross = if horizontal { self.horizontal(weight) } else { self.vertical(weight) };
        for index in 0..count {
            let from = start + length * index / count + gap / 2;
            let to = start + length * (index + 1) / count - (gap - gap / 2);
            if horizontal {
                self.fill(from, cross.low, to, cross.high, 1.0);
            } else {
                self.fill(cross.low, from, cross.high, to, 1.0);
            }
        }
    }

    /// `╭ ╮ ╯ ╰`: a quarter circle between the two arms' centre lines, and
    /// the arms straight on from it to the edges.
    fn arc(mut self, code: u32) {
        let vertical = self.vertical(Weight::Light);
        let horizontal = self.horizontal(Weight::Light);
        let cx = (vertical.low + vertical.high) as f32 / 2.0;
        let cy = (horizontal.low + horizontal.high) as f32 / 2.0;
        let radius = (self.cell.width().min(self.cell.height()) as f32 / 2.0).floor();
        // Which way each arm goes: right (+1) or left (-1), down (+1) or up (-1).
        let (dx, dy) = match code {
            0x256D => (1.0, 1.0),
            0x256E => (-1.0, 1.0),
            0x256F => (-1.0, -1.0),
            _ => (1.0, -1.0),
        };
        let (ox, oy) = (cx + dx * radius, cy + dy * radius);
        let half = self.light as f32 / 2.0;
        self.sampled(|x, y| {
            let on_curve = (x - ox) * dx <= 0.0
                && (y - oy) * dy <= 0.0
                && ((x - ox).hypot(y - oy) - radius).abs() <= half;
            let on_vertical = (x - cx).abs() <= half && (y - oy) * dy >= 0.0;
            let on_horizontal = (y - cy).abs() <= half && (x - ox) * dx >= 0.0;
            on_curve || on_vertical || on_horizontal
        });
    }

    fn diagonals(mut self, code: u32) {
        let CellBox { left, top, right, bottom } = self.cell;
        let (l, t, r, b) = (left as f32, top as f32, right as f32, bottom as f32);
        let half = self.light as f32 / 2.0;
        let rising = code != 0x2572;
        let falling = code != 0x2571;
        self.sampled(|x, y| {
            (rising && distance_to_line(x, y, (r, t), (l, b)) <= half)
                || (falling && distance_to_line(x, y, (l, t), (r, b)) <= half)
        });
    }

    fn block(mut self, code: u32) {
        let CellBox { left, top, right, bottom } = self.cell;
        let (width, height) = (self.cell.width(), self.cell.height());
        let across = |eighths: i32| left + (width * eighths + 4) / 8;
        let down = |eighths: i32| top + (height * eighths + 4) / 8;
        let (mid_x, mid_y) = (across(4), down(4));
        match code {
            0x2580 => self.fill(left, top, right, mid_y, 1.0),
            0x2581..=0x2588 => {
                let eighths = (code - 0x2580) as i32;
                self.fill(left, down(8 - eighths), right, bottom, 1.0);
            }
            0x2589..=0x258F => {
                let eighths = (0x2590 - code) as i32;
                self.fill(left, top, across(eighths), bottom, 1.0);
            }
            0x2590 => self.fill(mid_x, top, right, bottom, 1.0),
            0x2591..=0x2593 => {
                let alpha = (code - 0x2590) as f32 * 0.25;
                self.fill(left, top, right, bottom, alpha);
            }
            0x2594 => self.fill(left, top, right, down(1), 1.0),
            0x2595 => self.fill(across(7), top, right, bottom, 1.0),
            _ => {
                // Quadrants: upper left, upper right, lower left, lower right.
                let [ul, ur, ll, lr] = match code {
                    0x2596 => [false, false, true, false],
                    0x2597 => [false, false, false, true],
                    0x2598 => [true, false, false, false],
                    0x2599 => [true, false, true, true],
                    0x259A => [true, false, false, true],
                    0x259B => [true, true, true, false],
                    0x259C => [true, true, false, true],
                    0x259D => [false, true, false, false],
                    0x259E => [false, true, true, false],
                    _ => [false, true, true, true],
                };
                for (on, (x0, y0, x1, y1)) in [
                    (ul, (left, top, mid_x, mid_y)),
                    (ur, (mid_x, top, right, mid_y)),
                    (ll, (left, mid_y, mid_x, bottom)),
                    (lr, (mid_x, mid_y, right, bottom)),
                ] {
                    if on {
                        self.fill(x0, y0, x1, y1, 1.0);
                    }
                }
            }
        }
    }

    /// Two columns of four dots: dots 1–3 down the left, 4–6 down the
    /// right, then 7 and 8 under them. Square, alike, and centred in their
    /// eighth of the cell.
    fn braille(mut self, code: u32) {
        let CellBox { left, top, .. } = self.cell;
        let (width, height) = (self.cell.width(), self.cell.height());
        let dot = (width / 4).min(height / 8).max(1);
        let x = |column: i32| left + (width * column) / 2 + (width / 2 - dot) / 2;
        let y = |row: i32| top + (height * row) / 4 + (height / 4 - dot) / 2;
        let places = [(0, 0), (0, 1), (0, 2), (1, 0), (1, 1), (1, 2), (0, 3), (1, 3)];
        for (bit, (column, row)) in places.into_iter().enumerate() {
            if code & (1 << bit) != 0 {
                let (x, y) = (x(column), y(row));
                self.fill(x, y, x + dot, y + dot, 1.0);
            }
        }
    }

    /// U+1FB00–1FB3B: two columns of three blocks, every pattern but the
    /// four that already have characters (none, all, and the halves).
    fn sextant(mut self, code: u32) {
        let CellBox { left, top, right, bottom } = self.cell;
        let mut pattern = code - 0x1FB00 + 1;
        for taken in [0b01_0101, 0b10_1010] {
            if pattern >= taken {
                pattern += 1;
            }
        }
        let middle = left + self.cell.width() / 2;
        let rows = [top, top + self.cell.height() / 3, top + self.cell.height() * 2 / 3, bottom];
        for bit in 0..6 {
            if pattern & (1 << bit) != 0 {
                let (row, column) = (bit / 2, bit % 2);
                let (x0, x1) = if column == 0 { (left, middle) } else { (middle, right) };
                self.fill(x0, rows[row as usize], x1, rows[row as usize + 1], 1.0);
            }
        }
    }

    /// U+1FB70–1FB8B: one-eighth bars at every column and row, their
    /// corners, and the quarter to seven-eighth blocks from the top and the
    /// right that U+2580's set lacks.
    fn eighths(mut self, code: u32) {
        let CellBox { left, top, right, bottom } = self.cell;
        let (width, height) = (self.cell.width(), self.cell.height());
        let across = |eighths: i32| left + (width * eighths + 4) / 8;
        let down = |eighths: i32| top + (height * eighths + 4) / 8;
        let column =
            |pen: &mut Self, at: i32| pen.fill(across(at), top, across(at + 1), bottom, 1.0);
        let row = |pen: &mut Self, at: i32| pen.fill(left, down(at), right, down(at + 1), 1.0);
        match code {
            0x1FB70..=0x1FB75 => column(&mut self, (code - 0x1FB70) as i32 + 1),
            0x1FB76..=0x1FB7B => row(&mut self, (code - 0x1FB76) as i32 + 1),
            0x1FB7C..=0x1FB7F => {
                let (vertical, horizontal) = match code {
                    0x1FB7C => (0, 7),
                    0x1FB7D => (0, 0),
                    0x1FB7E => (7, 0),
                    _ => (7, 7),
                };
                let mut strokes = vec![
                    (across(vertical), top, across(vertical + 1), bottom),
                    (left, down(horizontal), right, down(horizontal + 1)),
                ];
                strokes.dedup();
                self.union(&strokes);
            }
            0x1FB80 => {
                row(&mut self, 0);
                row(&mut self, 7);
            }
            0x1FB81 => {
                for at in [0, 2, 4, 7] {
                    row(&mut self, at);
                }
            }
            0x1FB82..=0x1FB86 => {
                let eighths = [2, 3, 5, 6, 7][(code - 0x1FB82) as usize];
                self.fill(left, top, right, down(eighths), 1.0);
            }
            _ => {
                let eighths = [2, 3, 5, 6, 7][(code - 0x1FB87) as usize];
                self.fill(across(8 - eighths), top, right, bottom, 1.0);
            }
        }
    }

    /// U+E0B8–E0BF: the triangles either side of the cell's diagonals, and
    /// the diagonals alone as lines.
    fn diagonal_separator(mut self, code: u32) {
        let CellBox { left, top, right, bottom } = self.cell;
        let (l, t, r, b) = (left as f32, top as f32, right as f32, bottom as f32);
        let (width, height) = (r - l, b - t);
        let half = self.light as f32 / 2.0;
        match code {
            // Below the falling diagonal, below the rising one, above the
            // rising one, above the falling one.
            0xE0B8 => self.sampled(|x, y| (y - t) / height >= (x - l) / width),
            0xE0BA => self.sampled(|x, y| (y - t) / height >= (r - x) / width),
            0xE0BC => self.sampled(|x, y| (y - t) / height <= (r - x) / width),
            0xE0BE => self.sampled(|x, y| (y - t) / height <= (x - l) / width),
            0xE0B9 | 0xE0BF => self.sampled(|x, y| distance_to_line(x, y, (l, t), (r, b)) <= half),
            _ => self.sampled(|x, y| distance_to_line(x, y, (r, t), (l, b)) <= half),
        }
    }

    /// U+E0B0–E0B7: triangles and half circles, solid and as outlines.
    fn powerline(mut self, code: u32) {
        let CellBox { left, top, right, bottom } = self.cell;
        let (l, t, r, b) = (left as f32, top as f32, right as f32, bottom as f32);
        let middle = (t + b) / 2.0;
        let half_height = (b - t) / 2.0;
        let width = r - l;
        let half = self.light as f32 / 2.0;
        // The edge the shape points away from: left for E0B0/E0B1/E0B4/E0B5.
        let pointing_right = matches!(code, 0xE0B0 | 0xE0B1 | 0xE0B4 | 0xE0B5);
        let base = if pointing_right { l } else { r };
        let tip = if pointing_right { r } else { l };
        match code {
            0xE0B0 | 0xE0B2 => self.sampled(|x, y| {
                (x - base).abs() <= width * (1.0 - (y - middle).abs() / half_height)
            }),
            0xE0B1 | 0xE0B3 => self.sampled(|x, y| {
                distance_to_line(x, y, (base, t), (tip, middle)) <= half
                    || distance_to_line(x, y, (tip, middle), (base, b)) <= half
            }),
            0xE0B4 | 0xE0B6 => {
                self.sampled(|x, y| ((x - base) / width).hypot((y - middle) / half_height) <= 1.0)
            }
            _ => self.sampled(|x, y| {
                let reach = ((x - base) / width).hypot((y - middle) / half_height);
                (reach - 1.0).abs() * width.min(half_height) <= half
            }),
        }
    }

    /// Each pixel of the cell, as much of it as `inside` covers, from four by
    /// four samples. A row of equally covered pixels is one rect.
    fn sampled(&mut self, inside: impl Fn(f32, f32) -> bool) {
        const SAMPLES: i32 = 4;
        let coverage = |x: i32, y: i32| {
            let mut hits = 0;
            for sy in 0..SAMPLES {
                for sx in 0..SAMPLES {
                    let px = x as f32 + (sx as f32 + 0.5) / SAMPLES as f32;
                    let py = y as f32 + (sy as f32 + 0.5) / SAMPLES as f32;
                    hits += i32::from(inside(px, py));
                }
            }
            hits
        };
        let CellBox { left, top, right, bottom } = self.cell;
        for y in top..bottom {
            let (mut start, mut current) = (left, coverage(left, y));
            for x in left + 1..=right {
                let next = if x < right { coverage(x, y) } else { -1 };
                if next != current {
                    let alpha = current as f32 / (SAMPLES * SAMPLES) as f32;
                    self.fill(start, y, x, y + 1, alpha);
                    (start, current) = (x, next);
                }
            }
        }
    }
}

/// How far `(x, y)` is from the line through `a` and `b`.
fn distance_to_line(x: f32, y: f32, a: (f32, f32), b: (f32, f32)) -> f32 {
    let (dx, dy) = (b.0 - a.0, b.1 - a.1);
    let length = dx.hypot(dy);
    if length == 0.0 {
        return (x - a.0).hypot(y - a.1);
    }
    ((x - a.0) * dy - (y - a.1) * dx).abs() / length
}

#[cfg(test)]
mod tests {
    use super::*;

    const INK: Rgba = Rgba::new(1.0, 1.0, 1.0, 1.0);

    fn cell(column: i32, row: i32) -> CellBox {
        CellBox { left: column * 16, top: row * 31, right: column * 16 + 16, bottom: row * 31 + 31 }
    }

    fn drawn(character: char, at: CellBox) -> Vec<BgRect> {
        let mut out = Vec::new();
        assert!(draw(character, at, 2, INK, &mut out), "{character} is a figure");
        out
    }

    /// Whether the pixel `(x, y)` is painted solid.
    fn painted(rects: &[BgRect], x: i32, y: i32) -> bool {
        let (x, y) = (x as f32 + 0.5, y as f32 + 0.5);
        rects.iter().any(|rect| {
            rect.color.alpha >= 1.0
                && rect.x <= x
                && x < rect.x + rect.width
                && rect.y <= y
                && y < rect.y + rect.height
        })
    }

    #[test]
    fn a_vertical_line_runs_from_the_top_of_its_row_to_the_bottom() {
        let mut rects = drawn('│', cell(0, 0));
        rects.extend(drawn('│', cell(0, 1)));
        let x = rects[0].x as i32;
        assert!((0..62).all(|y| painted(&rects, x, y)), "no seam between rows");
        assert_eq!(rects[0].width, 2.0);
    }

    #[test]
    fn a_horizontal_line_meets_the_next_cell() {
        let mut rects = drawn('─', cell(0, 0));
        rects.extend(drawn('─', cell(1, 0)));
        let y = rects[0].y as i32;
        assert!((0..32).all(|x| painted(&rects, x, y)));
    }

    #[test]
    fn a_corner_closes_and_a_cross_is_whole() {
        let corner = drawn('┌', cell(0, 0));
        let vertical = drawn('│', cell(0, 0))[0];
        let horizontal = drawn('─', cell(0, 0))[0];
        let (x, y) = (vertical.x as i32, horizontal.y as i32);
        assert!(painted(&corner, x, y), "the corner's own pixel");
        assert!(painted(&corner, 15, y) && painted(&corner, x, 30));
        assert!(!painted(&corner, 0, y) && !painted(&corner, x, 0), "nothing up or left");
        let cross = drawn('┼', cell(0, 0));
        assert!(painted(&cross, 0, y) && painted(&cross, 15, y));
        assert!(painted(&cross, x, 0) && painted(&cross, x, 30));
    }

    #[test]
    fn a_double_cross_leaves_its_four_corners_open() {
        let cross = drawn('╬', cell(0, 0));
        let lines = drawn('║', cell(0, 0));
        let (left_line, right_line) = (lines[0].x as i32, lines[1].x as i32);
        assert!(right_line > left_line + 2, "two lines with a gap");
        let rows = drawn('═', cell(0, 0));
        let (upper, lower) = (rows[0].y as i32, rows[1].y as i32);
        let middle = (upper + lower) / 2 + 1;
        assert!(!painted(&cross, (left_line + right_line) / 2 + 1, middle), "open centre");
        assert!(painted(&cross, 0, upper) && painted(&cross, 15, lower));
        assert!(painted(&cross, left_line, 0) && painted(&cross, right_line, 30));
        assert!(!painted(&cross, left_line, middle), "the left line stops at the upper one");
    }

    /// No pixel is painted twice, where arms meet or anywhere else: a faint
    /// line would be darker there.
    #[test]
    fn arms_that_meet_paint_each_pixel_once() {
        for code in 0x2500..=0x257F {
            let character = char::from_u32(code).unwrap();
            let rects = drawn(character, cell(0, 0));
            for (index, a) in rects.iter().enumerate() {
                for b in &rects[index + 1..] {
                    let across = a.x < b.x + b.width && b.x < a.x + a.width;
                    let down = a.y < b.y + b.height && b.y < a.y + a.height;
                    assert!(!(across && down), "{character} paints {a:?} and {b:?} both");
                }
            }
        }
    }

    #[test]
    fn a_full_block_fills_exactly_its_cell() {
        let block = drawn('█', cell(2, 1));
        assert_eq!(block.len(), 1);
        let BgRect { x, y, width, height, .. } = block[0];
        assert_eq!((x, y, width, height), (32.0, 31.0, 16.0, 31.0));
        let lower = drawn('▄', cell(0, 0))[0];
        assert_eq!((lower.y, lower.y + lower.height), (16.0, 31.0));
        let shade = drawn('░', cell(0, 0))[0];
        assert_eq!(shade.color.alpha, 0.25);
    }

    #[test]
    fn curves_and_triangles_stay_inside_their_cell() {
        for character in ['╭', '╯', '╳', '\u{E0B0}', '\u{E0B1}', '\u{E0B6}', '\u{E0B7}'] {
            let rects = drawn(character, cell(1, 1));
            assert!(!rects.is_empty(), "{character} draws something");
            for rect in rects {
                assert!(rect.x >= 16.0 && rect.x + rect.width <= 32.0, "{character}");
                assert!(rect.y >= 31.0 && rect.y + rect.height <= 62.0, "{character}");
            }
        }
        let arc = drawn('╭', cell(0, 0));
        let vertical = drawn('│', cell(0, 0))[0].x as i32;
        assert!(painted(&arc, vertical, 30), "the arc's arm reaches the bottom edge");
        assert!(painted(&arc, 15, drawn('─', cell(0, 0))[0].y as i32), "and the right edge");
        let triangle = drawn('\u{E0B0}', cell(0, 0));
        // Solid down the left edge and out to the tip; the corners are cut.
        assert!(painted(&triangle, 0, 3) && painted(&triangle, 0, 27));
        assert!(painted(&triangle, 14, 15));
        assert!(!painted(&triangle, 15, 0));
    }

    #[test]
    fn every_character_in_the_ranges_draws_and_others_do_not() {
        let ranges = (0x2500..=0x259F)
            .chain(0x2801..=0x28FF)
            .chain(0xE0B0..=0xE0BF)
            .chain(0x1FB00..=0x1FB3B)
            .chain(0x1FB70..=0x1FB8B);
        for code in ranges {
            let character = char::from_u32(code).unwrap();
            let mut out = Vec::new();
            assert!(draw(character, cell(0, 0), 2, INK, &mut out), "{code:X}");
            assert!(!out.is_empty(), "{code:X} paints");
            for rect in &out {
                assert!(rect.x >= 0.0 && rect.x + rect.width <= 16.0, "{code:X} across");
                assert!(rect.y >= 0.0 && rect.y + rect.height <= 31.0, "{code:X} down");
            }
        }
        let mut out = Vec::new();
        assert!(draw('\u{2800}', cell(0, 0), 2, INK, &mut out), "a blank pattern is drawn");
        assert!(!draw('a', cell(0, 0), 2, INK, &mut out));
        assert!(!draw('\u{E0C0}', cell(0, 0), 2, INK, &mut out));
        assert!(out.is_empty());
    }

    /// Braille is two columns of four dots, numbered down the left first.
    #[test]
    fn braille_dots_sit_in_two_columns_of_four() {
        let full = drawn('\u{28FF}', cell(0, 0));
        assert_eq!(full.len(), 8, "eight dots");
        let one = drawn('\u{2801}', cell(0, 0));
        assert_eq!(one.len(), 1);
        assert!(one[0].x < 8.0 && one[0].y < 31.0 / 4.0, "dot 1 is the top left");
        let eight = drawn('\u{2880}', cell(0, 0));
        assert!(eight[0].x >= 8.0 && eight[0].y >= 31.0 * 3.0 / 4.0, "dot 8 the bottom right");
        let widths: Vec<f32> = full.iter().map(|dot| dot.width).collect();
        assert!(widths.iter().all(|width| *width == widths[0]), "dots alike: {widths:?}");
    }

    /// A sextant is a third of the cell's height and half its width.
    #[test]
    fn sextants_and_eighths_fill_their_part_of_the_cell() {
        let first = drawn('\u{1FB00}', cell(0, 0));
        assert_eq!(first.len(), 1);
        let BgRect { x, y, width, height, .. } = first[0];
        assert_eq!((x, y, width), (0.0, 0.0, 8.0));
        assert!((height - 31.0 / 3.0).abs() <= 1.0);
        // The last sextant is all but the top left.
        let last = drawn('\u{1FB3B}', cell(0, 0));
        assert!(!painted(&last, 2, 2) && painted(&last, 12, 2) && painted(&last, 2, 28));
        let quarter = drawn('\u{1FB82}', cell(0, 0));
        assert_eq!((quarter[0].y, quarter[0].height), (0.0, 8.0), "the upper quarter");
        let right = drawn('\u{1FB87}', cell(0, 0));
        assert_eq!((right[0].x, right[0].width), (12.0, 4.0), "the right quarter");
    }

    /// Powerline's extra separators are the cell's diagonals and the
    /// triangles either side of them.
    #[test]
    fn powerline_extras_are_corner_triangles_and_diagonals() {
        let lower_left = drawn('\u{E0B8}', cell(0, 0));
        assert!(painted(&lower_left, 1, 29) && !painted(&lower_left, 14, 2));
        let upper_right = drawn('\u{E0BE}', cell(0, 0));
        assert!(painted(&upper_right, 14, 2) && !painted(&upper_right, 1, 29));
        let slash = drawn('\u{E0BB}', cell(0, 0));
        assert!(!painted(&slash, 1, 1) && !painted(&slash, 14, 29));
    }
}
