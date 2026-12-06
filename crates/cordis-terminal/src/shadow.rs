//! The rows last sent to the frontend, for computing cell spans inside rows
//! changed by the engine. Unchanged rows retain their shared storage.

use std::sync::Arc;

use crate::{Cell, RowSpan, ScreenSize};

#[derive(Debug, Default)]
pub(crate) struct Shadow {
    rows: Vec<Arc<[Cell]>>,
    size: Option<ScreenSize>,
}

impl Shadow {
    pub(crate) fn has_size(&self, size: ScreenSize) -> bool {
        self.size == Some(size)
    }

    pub(crate) fn replace(&mut self, rows: &[Arc<[Cell]>], size: ScreenSize) {
        self.rows.clear();
        self.rows.extend_from_slice(rows);
        self.size = Some(size);
    }

    pub(crate) fn changed(&mut self, rows: &[Arc<[Cell]>]) -> Vec<RowSpan> {
        let mut spans = Vec::new();
        for (row, (was, now)) in self.rows.iter_mut().zip(rows).enumerate() {
            if Arc::ptr_eq(was, now) {
                continue;
            }
            fn columns(cells: &[Cell]) -> impl Iterator<Item = &Cell> {
                cells.iter().flat_map(|cell| std::iter::repeat_n(cell, usize::from(cell.width)))
            }
            let span = {
                let mut changed = columns(was)
                    .zip(columns(now))
                    .enumerate()
                    .filter_map(|(column, (a, b))| (a != b).then_some(column));
                changed.next().map(|first| RowSpan {
                    row: row as u16,
                    first_column: first as u16,
                    last_column: changed.last().unwrap_or(first) as u16,
                })
            };
            if let Some(span) = span {
                spans.push(span);
            }
            *was = Arc::clone(now);
        }
        spans
    }
}
