//! What a shell on this Mac is told so that its `ssh` asks Cordis for the
//! login saved for a host. The variables mean something only together: the
//! last without the first makes `ssh` ask a program that is not there. So
//! whatever passes a shell's environment on passes all of them or none.

/// The program `ssh` asks, instead of the terminal.
pub const PROGRAM: &str = "SSH_ASKPASS";
/// That it asks it even where there is a terminal, or no display.
pub const ALWAYS: &str = "SSH_ASKPASS_REQUIRE";
/// Where that program finds the running app.
pub const SOCKET: &str = "CORDIS_TERMINAL_ASKPASS";

pub const VARIABLES: [&str; 3] = [PROGRAM, SOCKET, ALWAYS];
