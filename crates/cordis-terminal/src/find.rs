//! Finding text in the screen and everything kept behind it.
//!
//! The engine searches; this is the vocabulary a frontend uses for it. A
//! search has a needle, matches counted newest first, and one match chosen,
//! which the viewport is moved to show. What a frontend draws are the
//! matches on the rows in view, cut to one span per row.

/// Where a search stands.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Found {
    /// Matches on the screen and in its history. ASCII letters match either
    /// case; everything else matches exactly.
    pub total: usize,
    /// The match chosen, counted from the newest: `0` is the one nearest the
    /// live screen's bottom. `None` when there are none.
    pub chosen: Option<usize>,
}

/// A match drawn on one viewport row: columns `start..end`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FoundSpan {
    pub row: u16,
    pub start: u16,
    /// One past the last column.
    pub end: u16,
}

/// The matches in view: every one, and the chosen one apart, so it can be
/// drawn as the one a person is on.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct FoundInView {
    pub all: Vec<FoundSpan>,
    pub chosen: Vec<FoundSpan>,
}

/// The spans a match from `start` to `end` (inclusive cells, in rows of the
/// whole screen) covers on the viewport whose top row is `top`, `rows` high
/// and `columns` wide. Rows outside the viewport are left out.
pub(crate) fn spans(
    start: (u16, u32),
    end: (u16, u32),
    top: u32,
    rows: u16,
    columns: u16,
) -> Vec<FoundSpan> {
    let bottom = top + u32::from(rows);
    (start.1..=end.1)
        .filter(|row| (top..bottom).contains(row))
        .filter_map(|row| {
            let first = if row == start.1 { start.0 } else { 0 };
            let last = if row == end.1 { end.0 } else { columns.saturating_sub(1) };
            let viewport_row = u16::try_from(row - top).ok()?;
            (first <= last).then_some(FoundSpan { row: viewport_row, start: first, end: last + 1 })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_match_on_one_row_is_one_span() {
        assert_eq!(
            spans((3, 12), (7, 12), 10, 5, 80),
            vec![FoundSpan { row: 2, start: 3, end: 8 }]
        );
    }

    #[test]
    fn a_wrapped_match_covers_the_rest_of_its_first_row_and_the_start_of_its_last() {
        assert_eq!(
            spans((78, 10), (1, 11), 10, 5, 80),
            vec![FoundSpan { row: 0, start: 78, end: 80 }, FoundSpan { row: 1, start: 0, end: 2 }]
        );
    }

    #[test]
    fn rows_out_of_view_are_left_out() {
        assert_eq!(spans((0, 4), (5, 4), 10, 5, 80), Vec::new());
        assert_eq!(
            spans((78, 9), (1, 10), 10, 5, 80),
            vec![FoundSpan { row: 0, start: 0, end: 2 }]
        );
        assert_eq!(spans((0, 15), (5, 15), 10, 5, 80), Vec::new());
    }
}
