//! A drawing surface that would not start is not tried again on every
//! layout: only once the terminal's size or scale changes.

#[derive(Debug, Default)]
pub(crate) struct Retry {
    /// The pixels and scale (as bits) it last failed at.
    failed_at: Option<((u32, u32), u32)>,
}

impl Retry {
    /// Whether a surface may be made at this size: not again at the one it failed at.
    pub(crate) fn may_try(&self, pixels: (u32, u32), scale: f32) -> bool {
        self.failed_at != Some((pixels, scale.to_bits()))
    }

    pub(crate) fn failed(&mut self, pixels: (u32, u32), scale: f32) {
        self.failed_at = Some((pixels, scale.to_bits()));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_failed_surface_waits_for_a_new_size() {
        let mut retry = Retry::default();
        assert!(retry.may_try((800, 600), 2.0));
        retry.failed((800, 600), 2.0);
        assert!(!retry.may_try((800, 600), 2.0));
        assert!(retry.may_try((801, 600), 2.0));
        assert!(retry.may_try((800, 600), 1.0));
    }
}
