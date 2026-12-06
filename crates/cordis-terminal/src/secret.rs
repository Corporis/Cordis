//! Whether the line the cursor waits on asks for a secret.
//!
//! A terminal cannot see whether the far side turned its echo off, so the
//! prompt is read instead: `[sudo] password for ada:`, `Enter passphrase
//! for key '/home/ada/.ssh/id':`, `Password:`. A frontend guards the
//! keyboard while one waits.

/// Longer than this, a line is output that happens to end in a colon.
const LONGEST: usize = 160;
const SECRETS: [&str; 4] = ["password", "passphrase", "passcode", "pin"];

/// `before`, the text left of the cursor, ends with a prompt for a secret.
pub(crate) fn asks(before: &str) -> bool {
    let line = before.trim_end().to_lowercase();
    if line.chars().count() > LONGEST || !(line.ends_with(':') || line.ends_with('：')) {
        return false;
    }
    line.split(|c: char| !c.is_alphanumeric()).any(|word| SECRETS.contains(&word))
}

#[cfg(test)]
mod tests {
    use super::asks;

    #[test]
    fn prompts_for_secrets_are_seen() {
        for prompt in [
            "[sudo] password for ada: ",
            "Password:",
            "Enter passphrase for key '/home/ada/.ssh/id_ed25519': ",
            "ada@lumi.csc.fi's password: ",
            "Enter PIN for 'PIV Card':",
            "New password:",
        ] {
            assert!(asks(prompt), "{prompt}");
        }
    }

    #[test]
    fn other_lines_are_not() {
        for line in ["$ ", "Name:", "password", "passwords.txt:", "Spinning:", "ada@host:~$ "] {
            assert!(!asks(line), "{line}");
        }
        assert!(!asks(&format!("{} password:", "x".repeat(200))));
    }
}
