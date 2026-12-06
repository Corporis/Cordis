//! What the terminal view decides without drawing: grid geometry, the
//! screen kept between draws, wheel travel, and a surface that would not
//! start. Tested without a window.

pub(crate) mod grid;
pub(crate) mod retry;
pub(crate) mod screen;
pub(crate) mod wheel;
