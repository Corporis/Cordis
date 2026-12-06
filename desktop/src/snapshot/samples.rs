//! What the sample terminals print: the bytes a shell, a training run, a
//! queue and tmux would send, written for the grid each one is given so a
//! program that fits itself to the width (tqdm, tmux's status line) does.
//! The machine is `gpu-box` and the person `you`; nobody's machine is named.

use cordis_core::terminal::ScreenSize;

/// The sample host.
pub(super) const HOST: &str = "gpu-box";
/// The project the sample shells are in, and its last component.
pub(super) const PROJECT: &str = "~/projects/polymer-md";
pub(super) const PROJECT_NAME: &str = "polymer-md";

/// A two-line prompt: the directory, who is where (the far side's shell),
/// and the line typed after it.
fn prompt(directory: &str, command: &str) -> String {
    format!("\x1b[34m{directory}\x1b[0m \x1b[90myou@{HOST}\x1b[0m\r\n\x1b[35m❯\x1b[0m {command}")
}

fn lines(lines: &[String]) -> String {
    lines.join("\r\n")
}

/// Epochs done: loss, validation loss, learning rate, time.
const EPOCHS: [(f32, f32, &str, &str); 14] = [
    (0.4127, 0.3981, "3.0e-4", "7m52s"),
    (0.3302, 0.3215, "3.0e-4", "7m44s"),
    (0.2861, 0.2803, "3.0e-4", "7m41s"),
    (0.2550, 0.2577, "3.0e-4", "7m43s"),
    (0.2318, 0.2402, "3.0e-4", "7m40s"),
    (0.2154, 0.2291, "3.0e-4", "7m42s"),
    (0.2041, 0.2203, "3.0e-4", "7m39s"),
    (0.1957, 0.2131, "3.0e-4", "7m41s"),
    (0.1931, 0.2098, "3.0e-4", "7m40s"),
    (0.1902, 0.2064, "3.0e-4", "7m41s"),
    (0.1866, 0.2032, "3.0e-4", "7m39s"),
    (0.1834, 0.2011, "2.8e-4", "7m40s"),
    (0.1791, 0.1987, "2.8e-4", "7m42s"),
    (0.1760, 0.1990, "2.6e-4", "7m38s"),
];

/// Epochs after which the run kept a checkpoint.
const SAVED: [usize; 4] = [5, 9, 11, 13];

/// `python train.py` four minutes into its fifteenth epoch, in tmux's
/// window 0 of session `train`, with tmux's own status line under it.
pub(super) fn training(grid: ScreenSize) -> Vec<u8> {
    let mut out = vec![
        prompt(PROJECT, "python train.py --config configs/run-14.yaml"),
        "\x1b[2m[run-14]\x1b[0m loading dataset  shards=64  frames=1.92M".into(),
        "\x1b[2m[run-14]\x1b[0m model  params=24.3M  device=cuda:0".into(),
        "\x1b[2m[run-14]\x1b[0m optimizer  adamw  warmup=2000".into(),
        String::new(),
    ];
    for (index, (loss, val, lr, took)) in EPOCHS.iter().enumerate() {
        let epoch = index + 1;
        out.push(format!(
            "epoch {epoch:>2}/40  loss {loss:.4}  val {val:.4}  lr {lr}  \x1b[2m{took}\x1b[0m"
        ));
        if SAVED.contains(&epoch) {
            out.push(format!("  \x1b[32msaved\x1b[0m ckpt/run-14/e{epoch:02}.pt"));
        }
    }
    out.push(progress(grid.columns));
    let body = lines(&out);
    // tmux keeps the last row for itself: the pane scrolls above it.
    let mut bytes = format!("\x1b[1;{}r\x1b[H{body}", grid.rows.saturating_sub(1)).into_bytes();
    bytes.extend(tmux_status(grid, "train", &["0:python*", "1:squeue-", "2:gpu"]));
    bytes
}

/// tqdm's line, as wide as the terminal it measured.
fn progress(columns: u16) -> String {
    let (done, total) = (1184, 1940);
    let head = "epoch 15/40  61%|";
    let tail = format!("| {done}/{total} [04:41<03:00, 4.21it/s]");
    let room = usize::from(columns).saturating_sub(head.chars().count() + tail.chars().count() + 1);
    let width = room.clamp(4, 40);
    let filled = width * done / total;
    let bar: String = "█".repeat(filled) + &" ".repeat(width - filled);
    format!("{head}{bar}{tail}")
}

/// tmux's default status line, on the last row: the session, its
/// windows, and the pane's title and the time on the right. The cursor
/// goes back to where the program left it.
fn tmux_status(grid: ScreenSize, session: &str, windows: &[&str]) -> Vec<u8> {
    let left = format!("[{session}] {}", windows.join(" "));
    let width = usize::from(grid.columns);
    // Where both do not fit, the window list keeps the room.
    let right = format!("\"{HOST}\" 14:02 06-Dec-26");
    let right =
        if left.chars().count() + right.chars().count() < width { right } else { String::new() };
    let gap = width.saturating_sub(left.chars().count() + right.chars().count());
    let line: String = format!("{left}{}{right}", " ".repeat(gap)).chars().take(width).collect();
    format!("\x1b7\x1b[{};1H\x1b[30;42m{line}\x1b[0m\x1b8", grid.rows).into_bytes()
}

/// `squeue` for the person's own jobs, in the shell's home, and the
/// prompt back.
pub(super) fn queue() -> Vec<u8> {
    lines(&[
        prompt("~", "squeue -u $USER"),
        "   JOBID       NAME ST       TIME".into(),
        "  481920     run-14  R    1:52:07".into(),
        "  481933    sweep-3  R      41:16".into(),
        "  481934    sweep-4 PD       0:00".into(),
        String::new(),
        prompt("~", ""),
    ])
    .into_bytes()
}

/// `nvidia-smi`'s query of the four GPUs, in the project, and the prompt back.
pub(super) fn gpus() -> Vec<u8> {
    lines(&[
        prompt(
            PROJECT,
            "nvidia-smi --query-gpu=index,utilization.gpu,memory.used,temperature.gpu \
             --format=csv,noheader",
        ),
        "0, 97 %, 62815 MiB, 71".into(),
        "1, 95 %, 60334 MiB, 69".into(),
        "2, 94 %, 60826 MiB, 70".into(),
        "3, 0 %, 409 MiB, 34".into(),
        String::new(),
        prompt(PROJECT, ""),
    ])
    .into_bytes()
}

/// The files `rg -l` found, magenta as ripgrep prints a path to a
/// terminal, and the prompt back. The last is the one hovered: the hint
/// hangs below the pointer, past the end of the prompt under it.
pub(super) const FOUND: [&str; 4] = [
    "configs/run-14.yaml",
    "src/polymer_md/neighbor_list.py",
    "tests/test_cutoff.py",
    "src/polymer_md/forcefield/potential.py",
];

pub(super) fn search() -> Vec<u8> {
    let mut out = vec![prompt(PROJECT, "rg -l \"cutoff\"")];
    out.extend(FOUND.iter().map(|path| format!("\x1b[35m{path}\x1b[0m")));
    out.push(String::new());
    out.push(prompt(PROJECT, ""));
    lines(&out).into_bytes()
}

/// The row `FOUND[index]` is printed on: under the prompt's two lines.
pub(super) fn found_row(index: usize) -> u16 {
    2 + index as u16
}

/// Lines of a capture (`tmux capture-pane -e -p`) as a terminal receives
/// them: each line feed a carriage return and a line feed, as a tty's
/// output processing makes it, and none after the last line, which would
/// scroll the first away. No caret: a capture has none.
pub(super) fn captured(bytes: &[u8]) -> Vec<u8> {
    let bytes = bytes.strip_suffix(b"\n").unwrap_or(bytes);
    let bytes = bytes.strip_suffix(b"\r").unwrap_or(bytes);
    let mut out = Vec::with_capacity(bytes.len() + bytes.len() / 32 + 8);
    let mut previous = 0u8;
    for &byte in bytes {
        if byte == b'\n' && previous != b'\r' {
            out.push(b'\r');
        }
        out.push(byte);
        previous = byte;
    }
    out.extend_from_slice(b"\x1b[?25l");
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_capture_is_fed_as_a_tty_would_send_it_without_a_last_line_feed() {
        assert_eq!(captured(b"a\nb\r\nc\n"), b"a\r\nb\r\nc\x1b[?25l");
        assert_eq!(captured(b""), b"\x1b[?25l");
    }

    #[test]
    fn tmux_fills_its_last_row_and_no_more() {
        let status =
            String::from_utf8(tmux_status(ScreenSize::new(60, 10), "train", &["0:python*"]))
                .unwrap();
        assert!(status.contains("\x1b[10;1H"));
        let line = status.split("\x1b[30;42m").nth(1).unwrap().split("\x1b[0m").next().unwrap();
        assert_eq!(line.chars().count(), 60);
        assert!(line.ends_with("06-Dec-26"));
        assert!(line.starts_with("[train] 0:python*"));
    }

    #[test]
    fn the_progress_bar_fits_the_width_it_was_given() {
        assert!(progress(70).chars().count() <= 70);
        assert!(progress(200).chars().count() <= 200);
    }
}
