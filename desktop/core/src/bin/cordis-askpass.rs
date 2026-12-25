//! The askpass relay (`cordis_desktop_core::askpass`) as an executable of its
//! own, beside the app's in its bundle. A sandboxed app's child runs in the
//! app's sandbox only if it is signed to inherit it, and an executable
//! signed that way carries no other entitlement — so the relay `ssh`
//! starts cannot be the app's own executable, which carries the app's.

fn main() {
    let status =
        cordis_desktop_core::askpass::from_environment().or_else(terminal).unwrap_or_else(|| {
            eprintln!("cordis-askpass: started without a question to relay");
            2
        });
    std::process::exit(status);
}

#[cfg(unix)]
fn terminal() -> Option<i32> {
    cordis_desktop_core::askpass::from_terminal()
}

#[cfg(not(unix))]
fn terminal() -> Option<i32> {
    None
}
