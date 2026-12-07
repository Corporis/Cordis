//! A drawing surface that would not start is not tried again on every
//! layout: only once the terminal's size or scale changes.

#[derive(Debug, Default)]
pub(crate) struct Retry {
    /// The pixels and scale (as bits) it last failed at.
    failed_at: Option<((u32, u32), u32)>,
    /// One recovery per size until a frame presents again.
    #[cfg(windows)]
    recovered_at: Option<((u32, u32), u32)>,
}

impl Retry {
    /// Whether a surface may be made at this size: not again at the one it failed at.
    pub(crate) fn may_try(&self, pixels: (u32, u32), scale: f32) -> bool {
        self.failed_at != Some((pixels, scale.to_bits()))
    }

    pub(crate) fn failed(&mut self, pixels: (u32, u32), scale: f32) {
        self.failed_at = Some((pixels, scale.to_bits()));
    }

    #[cfg(windows)]
    pub(crate) fn may_recover(&mut self, pixels: (u32, u32), scale: f32) -> bool {
        let geometry = (pixels, scale.to_bits());
        self.recovered_at.replace(geometry) != Some(geometry)
    }

    #[cfg(windows)]
    pub(crate) fn reset(&mut self) {
        self.failed_at = None;
        self.recovered_at = None;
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

    #[cfg(windows)]
    #[test]
    fn repeated_surface_loss_waits_for_a_frame_or_new_geometry() {
        let mut retry = Retry::default();
        assert!(retry.may_recover((800, 600), 1.5));
        assert!(!retry.may_recover((800, 600), 1.5));
        retry.failed((800, 600), 1.5);
        retry.reset();
        assert!(retry.may_try((800, 600), 1.5));
        assert!(retry.may_recover((800, 600), 1.5));
        assert!(retry.may_recover((801, 600), 1.5));
        assert!(retry.may_recover((801, 600), 2.0));
        assert!(!retry.may_recover((801, 600), 2.0));
    }
}
