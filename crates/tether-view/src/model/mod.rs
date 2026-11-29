//! The toolkit-free half of the terminal view: grid geometry, the screen
//! kept between draws, wheel travel, and a surface that would not start.
//! Compiled and tested without GPUI; only the `gpui` view uses it.
#![cfg_attr(not(feature = "gpui"), allow(dead_code))]

pub(crate) mod grid;
pub(crate) mod retry;
pub(crate) mod screen;
pub(crate) mod wheel;
