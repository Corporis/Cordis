//! The child surface a terminal view draws into: what only a platform has.

#[cfg(target_os = "macos")]
mod mac;
#[cfg(target_os = "macos")]
mod mac_preedit;
#[cfg(not(target_os = "macos"))]
mod unsupported;

#[cfg(target_os = "macos")]
pub use mac::ChildSurface;
#[cfg(not(target_os = "macos"))]
pub use unsupported::ChildSurface;
