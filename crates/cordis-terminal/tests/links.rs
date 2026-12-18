//! What is under a point on the screen, when it names somewhere.
//!
//! The case this exists for: an agent prints `Wrote src/plot.png`, and a
//! person points at it. The terminal answers with the text it would open and
//! where on the screen that text is, so a frontend can underline it. Whether
//! the file exists is the frontend's question — it is the one holding the
//! connection — so this is shape, not truth, and errs toward answering.

use cordis_terminal::{LinkTarget, Position, ScreenSize, Scroll, Terminal};

fn terminal(columns: u16, rows: u16, bytes: &str) -> Terminal {
    let mut terminal = Terminal::new(ScreenSize::new(columns, rows));
    terminal.feed(bytes.as_bytes());
    terminal
}

fn path_at(
    terminal: &Terminal,
    row: u16,
    column: u16,
) -> Option<(String, Option<u32>, Option<u32>)> {
    match terminal.link_at(Position::new(row, column))?.target {
        LinkTarget::Path { path, line, column } => Some((path, line, column)),
        other => panic!("expected a path, got {other:?}"),
    }
}

#[test]
fn an_absolute_path_is_found_from_any_of_its_characters() {
    let terminal = terminal(80, 4, "Wrote /home/ada/runs/plot.png\r\n");
    for column in 6..29 {
        assert_eq!(
            path_at(&terminal, 0, column),
            Some(("/home/ada/runs/plot.png".to_owned(), None, None)),
            "column {column}"
        );
    }
    assert_eq!(terminal.link_at(Position::new(0, 5)), None, "the space before it");
    assert_eq!(terminal.link_at(Position::new(0, 2)), None, "an ordinary word");
}

#[test]
fn a_line_and_column_suffix_is_kept_apart_from_the_path() {
    let terminal = terminal(80, 4, "error at src/main.rs:12:5 here\r\nand crates/a.rs:7\r\n");
    assert_eq!(path_at(&terminal, 0, 12), Some(("src/main.rs".to_owned(), Some(12), Some(5))));
    assert_eq!(path_at(&terminal, 0, 22), Some(("src/main.rs".to_owned(), Some(12), Some(5))));
    assert_eq!(path_at(&terminal, 1, 6), Some(("crates/a.rs".to_owned(), Some(7), None)));
}

#[test]
fn quotes_mentions_and_sentence_punctuation_are_not_part_of_it() {
    let terminal = terminal(
        80,
        6,
        concat!(
            "Updated `docs/report.pdf`.\r\n",
            "Look at @src/app.rs, then \"~/notes/todo.md\".\r\n",
            "See [the figure](figures/fig1.svg) above.\r\n",
            "(output/result.csv)\r\n",
        ),
    );
    assert_eq!(path_at(&terminal, 0, 12).unwrap().0, "docs/report.pdf");
    assert_eq!(path_at(&terminal, 1, 10).unwrap().0, "src/app.rs");
    assert_eq!(path_at(&terminal, 1, 30).unwrap().0, "~/notes/todo.md");
    assert_eq!(path_at(&terminal, 2, 22).unwrap().0, "figures/fig1.svg");
    assert_eq!(path_at(&terminal, 3, 5).unwrap().0, "output/result.csv");
}

#[test]
fn a_path_in_fullwidth_parentheses_is_the_path_inside_them() {
    let terminal = terminal(
        80,
        4,
        concat!(
            "见图（images/gudla-windows.png）。\r\n",
            "（images/gudla-windows.png）\r\n",
            "平均的 p（T）。\r\n",
        ),
    );
    assert_eq!(path_at(&terminal, 0, 6).unwrap().0, "images/gudla-windows.png");
    assert_eq!(path_at(&terminal, 1, 4).unwrap().0, "images/gudla-windows.png");
    assert_eq!(terminal.link_at(Position::new(0, 2)), None, "the words before it");
    assert_eq!(terminal.link_at(Position::new(1, 0)), None, "the opening parenthesis");
    assert_eq!(terminal.link_at(Position::new(2, 7)), None, "p before （T）");
    assert_eq!(terminal.link_at(Position::new(2, 10)), None, "T inside （T）");
}

#[test]
fn a_bare_file_name_needs_an_extension_and_a_number_is_not_one() {
    let terminal = terminal(80, 4, "wrote plot.png, pi is 3.14, v1.2.3 ok and/or\r\n");
    assert_eq!(path_at(&terminal, 0, 8).unwrap().0, "plot.png");
    assert_eq!(terminal.link_at(Position::new(0, 22)), None, "3.14");
    assert_eq!(terminal.link_at(Position::new(0, 29)), None, "v1.2.3");
}

#[test]
fn a_path_the_screen_wrapped_is_one_path() {
    // Twenty columns: the path runs off the first row onto the second.
    let terminal = terminal(20, 4, "out /data/experiments/run-42/energy.dat\r\n");
    let expected = "/data/experiments/run-42/energy.dat".to_owned();
    assert_eq!(path_at(&terminal, 0, 10).unwrap().0, expected);
    assert_eq!(path_at(&terminal, 1, 3).unwrap().0, expected);
    let link = terminal.link_at(Position::new(1, 3)).unwrap();
    let spans: Vec<(u16, u16, u16)> =
        link.spans.iter().map(|span| (span.row, span.start, span.end)).collect();
    assert_eq!(spans, [(0, 4, 20), (1, 0, 19)]);
}

#[test]
fn a_path_broken_at_a_vertical_rule_is_one_path() {
    // A split draws a rule and, when a line fills the columns before it,
    // writes a newline and the rest on the next row. The screen's own wrap
    // flag stays off: the rule is not the edge of the screen.
    let mut bytes = String::new();
    for row in 1..=3 {
        bytes.push_str(&format!("\x1b[{row};41H│"));
    }
    bytes.push_str("\x1b[1;1Hsee .claude/specs/rondo-geom-01-ordinary\r\n-ef.md now");
    let terminal = terminal(80, 6, &bytes);
    let expected = ".claude/specs/rondo-geom-01-ordinary-ef.md".to_owned();
    assert_eq!(path_at(&terminal, 0, 10).unwrap().0, expected);
    assert_eq!(path_at(&terminal, 1, 2).unwrap().0, expected);
    assert_eq!(terminal.link_at(Position::new(0, 0)), None, "the word before it");
    let link = terminal.link_at(Position::new(1, 2)).unwrap();
    let spans: Vec<(u16, u16, u16)> =
        link.spans.iter().map(|span| (span.row, span.start, span.end)).collect();
    assert_eq!(spans, [(0, 4, 40), (1, 0, 6)]);
}

#[test]
fn a_path_broken_by_newlines_in_the_middle_of_the_name_is_one_path() {
    // As printed: a newline after the directory, and another after a
    // hyphen in the id. On a wide screen those are real newlines. On a
    // narrow one the middle line wraps as well.
    let path = "/home/jicli594/.grok/sessions/%2Fnoibackup%2Fproj%2Fdisk%2Fteoroo%2Fpersonal%2Fjicli594%2Fwork%2Fmolcrafts%2Fmolab/01a186d8-8add-7d40-9c0b-2c0b7908a1d1/images/tg-fit.png";
    let broken = path.replacen("/sessions/", "/sessions/\r\n", 1).replacen("9c0b-", "9c0b-\r\n", 1);
    let wide = terminal(160, 6, &format!("{broken}\r\n"));
    for (row, column) in [(0, 1), (1, 4), (2, 3)] {
        assert_eq!(path_at(&wide, row, column).unwrap().0, path, "row {row}");
    }
    let narrow = terminal(40, 8, &format!("{broken}\r\n"));
    assert_eq!(path_at(&narrow, 0, 1).unwrap().0, path, "a wrapped middle row");
    assert_eq!(path_at(&narrow, 3, 1).unwrap().0, path, "inside the wrap");

    let link = wide.link_at(Position::new(2, 3)).unwrap();
    let spans: Vec<(u16, u16, u16)> =
        link.spans.iter().map(|span| (span.row, span.start, span.end)).collect();
    assert_eq!(spans.len(), 3);
    assert_eq!(spans[0].0, 0);
    assert_eq!(spans[2].0, 2);
}

#[test]
fn a_path_broken_after_a_slash_is_one_path() {
    let terminal = terminal(40, 4, "see /home/ada/runs/\r\nplot.png later\r\n");
    let expected = "/home/ada/runs/plot.png".to_owned();
    assert_eq!(path_at(&terminal, 0, 8).unwrap().0, expected);
    assert_eq!(path_at(&terminal, 1, 2).unwrap().0, expected);
    assert_eq!(terminal.link_at(Position::new(1, 10)), None, "the word after it");
}

#[test]
fn an_indented_remainder_after_a_slash_is_one_path() {
    let terminal = terminal(40, 4, "/home/ada/runs/\r\n    plot.png\r\n");
    let expected = "/home/ada/runs/plot.png".to_owned();
    assert_eq!(path_at(&terminal, 0, 2).unwrap().0, expected);
    assert_eq!(path_at(&terminal, 1, 6).unwrap().0, expected);
    assert_eq!(terminal.link_at(Position::new(1, 1)), None, "the indent");
}

#[test]
fn a_word_on_the_next_line_is_not_part_of_the_directory() {
    let terminal = terminal(40, 4, "see /home/ada/runs/\r\nlater today\r\n");
    assert_eq!(path_at(&terminal, 0, 8).unwrap().0, "/home/ada/runs/");
    assert_eq!(terminal.link_at(Position::new(1, 1)), None, "later");
}

#[test]
fn a_path_broken_after_an_underscore_is_one_path() {
    let terminal = terminal(16, 4, "out /tmp/run_\r\n42/energy.dat\r\n");
    let expected = "/tmp/run_42/energy.dat".to_owned();
    assert_eq!(path_at(&terminal, 0, 6).unwrap().0, expected);
    assert_eq!(path_at(&terminal, 1, 2).unwrap().0, expected);
}

#[test]
fn a_line_that_merely_ends_at_the_edge_is_not_joined_to_the_next() {
    // Exactly twenty characters, then a newline: two lines, not one.
    let terminal = terminal(20, 4, "aaaaaaaaaa/bbbbbbbbb\r\nccc/ddd.txt\r\n");
    assert_eq!(path_at(&terminal, 0, 3).unwrap().0, "aaaaaaaaaa/bbbbbbbbb");
    assert_eq!(path_at(&terminal, 1, 3).unwrap().0, "ccc/ddd.txt");
}

#[test]
fn columns_are_screen_columns_even_after_wide_characters() {
    // Each CJK character takes two columns; the path starts at column 9.
    let terminal = terminal(80, 4, "写入了： /tmp/结果.png\r\n");
    let link = terminal.link_at(Position::new(0, 12)).expect("a link");
    assert_eq!(link.text, "/tmp/结果.png");
    assert_eq!((link.spans[0].start, link.spans[0].end), (9, 22));
    assert_eq!(terminal.link_at(Position::new(0, 2)), None);
}

#[test]
fn a_web_address_is_a_url_not_a_path() {
    let terminal = terminal(80, 4, "docs at https://example.org/a/b?c=1.\r\n");
    let link = terminal.link_at(Position::new(0, 12)).expect("a link");
    assert_eq!(link.target, LinkTarget::Url("https://example.org/a/b?c=1".to_owned()));
}

#[test]
fn a_url_broken_before_a_percent_is_one_url_from_either_line() {
    // The lower line holds `&` and `:`, so it is not a path. The address is
    // still one, including from the `%` the break landed on.
    let url = "https://www.figma.com/oauth/mcp?response_type=code&client_id=uAZKBmPi7YVbk7qIwqqmQW&code_challenge=7_sL2DfcgPax72WBq_JXoDKZB9c9NnO7oShwgaycQrs&code_challenge_method=S256&redirect_uri=http%3A%2F%2Flocalhost%3A53558%2Fcallback&state=Kz4O0yHgo9fVxIE3ACX84ofAC3P57JBApxRtcyzuVOc&scope=mcp%3Aconnect&resource=https%3A%2F%2Fmcp.figma.com%2Fmcp";
    let broken = url.replacen("scope=mcp%", "scope=mcp\r\n%", 1);
    let wide = terminal(400, 6, &format!("{broken}\r\n"));
    for (row, column) in [(0, 10), (0, 280), (1, 0), (1, 4)] {
        let link = wide.link_at(Position::new(row, column));
        assert_eq!(
            link.as_ref().map(|link| link.target.clone()),
            Some(LinkTarget::Url(url.to_owned())),
            "row {row} column {column} got {link:?}"
        );
        let rows: Vec<u16> = link.unwrap().spans.iter().map(|span| span.row).collect();
        assert!(rows.contains(&0) && rows.contains(&1), "spans {rows:?}");
    }

    let indented = terminal(400, 4, &url.replacen("scope=mcp%", "scope=mcp\r\n    %", 1));
    let link = indented.link_at(Position::new(1, 6)).expect("indented percent");
    assert_eq!(link.target, LinkTarget::Url(url.to_owned()));
    assert_eq!(indented.link_at(Position::new(1, 1)), None, "the indent");

    // 142 columns soft-wraps on that same boundary.
    let narrow = terminal(142, 8, &format!("{url}\r\n"));
    let link = narrow.link_at(Position::new(2, 0)).expect("percent row");
    assert_eq!(link.target, LinkTarget::Url(url.to_owned()));
    let rows: Vec<u16> = link.spans.iter().map(|span| span.row).collect();
    assert!(rows.contains(&1) && rows.contains(&2), "spans {rows:?}");
}

#[test]
fn a_percent_line_under_an_ordinary_word_is_not_a_link() {
    let terminal = terminal(40, 4, "hello\r\n%3Anot-a-url\r\n");
    assert_eq!(terminal.link_at(Position::new(1, 0)), None);
    assert_eq!(terminal.link_at(Position::new(0, 1)), None);
}

#[test]
fn a_hyperlink_the_program_attached_wins_over_the_text() {
    let terminal = terminal(
        80,
        4,
        "\x1b]8;;file://lab/home/ada/report.pdf\x1b\\the report\x1b]8;;\x1b\\ is done\r\n",
    );
    let link = terminal.link_at(Position::new(0, 4)).expect("a link");
    assert_eq!(link.target, LinkTarget::Hyperlink("file://lab/home/ada/report.pdf".to_owned()));
    assert_eq!(link.text, "the report");
    assert_eq!((link.spans[0].start, link.spans[0].end), (0, 10));
    assert_eq!(terminal.link_at(Position::new(0, 12)), None, "past the link");
}

/// A full-screen program draws each row itself and reopens its link on
/// every row with the same `id` (Claude Code's sign-in URL). Cells under one
/// id and URI are one link, so it is underlined on all its rows, wherever
/// the pointer is on it.
#[test]
fn a_hyperlink_reopened_on_each_row_under_one_id_is_one_link() {
    let rows = ["https://example.org/auth?a=1&redirect=https%3A%2F%2Fex", "ample.org%2Fcb&b=2"];
    let uri = rows.concat();
    let open = format!("\x1b]8;id=k3x;{uri}\x1b\\");
    let close = "\x1b]8;;\x1b\\";
    let terminal = terminal(
        60,
        5,
        &format!("\x1b[2;1H{open}{}{close}\x1b[3;1H{open}{}{close}\x1b[4;1Hdone", rows[0], rows[1]),
    );
    for (row, column) in [(1, 3), (2, 3), (2, 17)] {
        let link = terminal.link_at(Position::new(row, column)).expect("a link");
        assert_eq!(link.target, LinkTarget::Hyperlink(uri.clone()), "row {row}");
        assert_eq!(link.text, uri, "row {row}");
        let spans: Vec<_> =
            link.spans.iter().map(|span| (span.row, span.start, span.end)).collect();
        assert_eq!(spans, [(1, 0, 54), (2, 0, 18)], "row {row}");
    }
    assert_eq!(terminal.link_at(Position::new(3, 1)), None, "the line after it");
}

/// Two links opened separately, with no `id`, stay two links even when one
/// follows the other on the next row.
#[test]
fn hyperlinks_without_an_id_are_one_link_per_opening() {
    let terminal = terminal(
        40,
        4,
        concat!(
            "\x1b]8;;https://example.org/a\x1b\\first\x1b]8;;\x1b\\\r\n",
            "\x1b]8;;https://example.org/a\x1b\\second\x1b]8;;\x1b\\\r\n",
        ),
    );
    let link = terminal.link_at(Position::new(1, 2)).expect("a link");
    assert_eq!(link.text, "second");
    assert_eq!(link.spans.len(), 1);
}

/// Claude Code links a path it reports with `OSC 8` and a `file://` URI,
/// ended by BEL and coloured inside, after wide text on the same row. The
/// link is found on every cell of the path and on none of the text before.
#[test]
fn a_file_link_after_wide_text_is_found_on_its_own_cells() {
    let uri = "file:///Users/ada/out/crawl-status.csv";
    let bytes = format!(
        "CSV 已生成：\x1b]8;;{uri}\x07\x1b[94m/Users/ada/out/crawl-status.csv\x1b[39m\x1b]8;;\x07\r\n"
    );
    let terminal = terminal(120, 4, &bytes);
    // `CSV ` is four cells, then four wide characters of two cells each.
    for column in 12..43 {
        let link = terminal.link_at(Position::new(0, column)).expect("a link");
        assert_eq!(link.target, LinkTarget::Hyperlink(uri.to_owned()), "column {column}");
        assert_eq!((link.spans[0].start, link.spans[0].end), (12, 43), "column {column}");
    }
    assert_eq!(terminal.link_at(Position::new(0, 11)), None, "the colon before it");
    assert_eq!(terminal.link_at(Position::new(0, 43)), None, "past it");
}

/// An agent lays out its own paragraphs: it breaks a relative path after a
/// `/`, mid-sentence in wide text, and indents the rest. The terminal's own
/// wrap of the same line finds the same link.
#[test]
fn a_relative_path_broken_after_a_slash_in_wide_text_is_one_link() {
    let head = "   误差约为两倍。 盐扫描与塌缩检验 (FIG7/";
    let rest = "rebuttal/fig7_salt_and_collapse.png";
    let width: u16 = head.chars().map(|c| if c.is_ascii() { 1 } else { 2 }).sum();
    let start = width - "FIG7/".len() as u16;
    let broken = format!("{head}\r\n   {rest})\r\n");
    let wrapped = format!("{head}{rest})\r\n");
    for (layout, columns, bytes, indent) in
        [("broken", 100, broken, 3), ("wrapped", width, wrapped, 0)]
    {
        let terminal = terminal(columns, 4, &bytes);
        for at in [Position::new(0, start), Position::new(1, indent + 10)] {
            let link = terminal.link_at(at).unwrap_or_else(|| panic!("{layout}: a link at {at:?}"));
            assert_eq!(link.text, format!("FIG7/{rest}"), "{layout}");
            let spans: Vec<_> =
                link.spans.iter().map(|span| (span.row, span.start, span.end)).collect();
            assert_eq!(
                spans,
                [(0, start, width), (1, indent, indent + rest.len() as u16)],
                "{layout}"
            );
        }
    }
}

#[test]
fn the_working_directory_is_what_the_shell_last_reported() {
    let mut terminal = Terminal::new(ScreenSize::new(80, 4));
    assert_eq!(terminal.working_directory(), None);

    terminal.feed(b"\x1b]7;file://lab.example/home/ada/My%20Runs\x07$ ");
    assert_eq!(terminal.working_directory(), Some("/home/ada/My Runs"));

    // Split anywhere, terminated by ST rather than BEL.
    terminal.feed(b"\x1b]7;file://lab/ho");
    terminal.feed(b"me/ada/src\x1b");
    terminal.feed(b"\\");
    assert_eq!(terminal.working_directory(), Some("/home/ada/src"));

    // iTerm's spelling.
    terminal.feed(b"\x1b]1337;CurrentDir=/srv/data\x07");
    assert_eq!(terminal.working_directory(), Some("/srv/data"));

    // Nothing on screen came from any of it.
    assert_eq!(terminal.screen().row_text(0).trim(), "$");
}

#[test]
fn a_working_directory_report_that_is_not_one_is_ignored() {
    let mut terminal = Terminal::new(ScreenSize::new(80, 4));
    terminal.feed(b"\x1b]7;file://lab/home/ada\x07");
    terminal.feed(b"\x1b]7;http://evil/\x07");
    terminal.feed(b"\x1b]7;relative/path\x07");
    let mut endless = b"\x1b]7;file://lab/".to_vec();
    endless.extend(std::iter::repeat_n(b'a', 64 * 1024));
    endless.push(0x07);
    terminal.feed(&endless);
    assert_eq!(terminal.working_directory(), Some("/home/ada"));
}

/// A shell in a directory whose name is not UTF-8 (`caf%E9`, Latin-1) has
/// moved, and the directory it left is not where it is: the terminal says
/// it does not know, so its owner asks the far side, rather than keeping a
/// path a relative link would be resolved against wrongly.
#[test]
fn a_working_directory_the_terminal_cannot_name_is_not_left_stale() {
    let mut terminal = Terminal::new(ScreenSize::new(80, 4));
    terminal.feed(b"\x1b]7;file://lab/home/ada\x07");
    terminal.feed(b"\x1b]7;file://lab/home/ada/caf%E9\x07");
    assert_eq!(terminal.working_directory(), None);

    terminal.feed(b"\x1b]7;file://lab/home/ada/caf%C3%A9\x07");
    assert_eq!(terminal.working_directory(), Some("/home/ada/café"));
}

#[cfg(windows)]
#[test]
fn windows_working_directory_reports_accept_drive_and_unc_paths() {
    let mut terminal = Terminal::new(ScreenSize::new(80, 4));
    for path in [r"D:\workspace; logs\目录", r"\\server\share\job"] {
        terminal.feed(format!("\x1b]9;9;{path}\x1b\\").as_bytes());
        assert_eq!(terminal.working_directory(), Some(path));
    }
    terminal.feed(b"\x1b]9;9;D:relative\x07");
    assert_eq!(terminal.working_directory(), Some(r"\\server\share\job"));
    assert!(terminal.screen().row_text(0).trim().is_empty());
}

/// Insertion at the right edge discards a wide glyph that no longer fits.
#[test]
fn a_link_stops_before_a_wide_character_discarded_at_the_edge() {
    let terminal = terminal(
        4,
        2,
        "\x1b]8;;https://example.org\x1b\\ab👧\x1b]8;;\x1b\\\x1b[4h\x1b[1;1Hx\x1b[4l",
    );
    assert_eq!(terminal.screen().row_text(0), "xab");
    let link = terminal.link_at(Position::new(0, 2)).expect("a link");
    assert_eq!(link.text, "ab");
    assert_eq!((link.spans[0].start, link.spans[0].end), (1, 3));
    assert_eq!(terminal.link_at(Position::new(0, 3)), None);
    let widths: u16 =
        terminal.screen().rows().next().unwrap().iter().map(|cell| u16::from(cell.width)).sum();
    assert_eq!(widths, 4);
}

#[test]
fn adjacent_hyperlinks_to_the_same_uri_keep_their_own_spans() {
    let terminal = terminal(
        40,
        2,
        concat!(
            "\x1b]8;;https://example.org/a\x1b\\first\x1b]8;;\x1b\\",
            "\x1b]8;;https://example.org/a\x1b\\second\x1b]8;;\x1b\\",
        ),
    );
    let first = terminal.link_at(Position::new(0, 4)).unwrap();
    let second = terminal.link_at(Position::new(0, 5)).unwrap();
    assert_eq!(first.text, "first");
    assert_eq!(second.text, "second");
}

#[test]
fn relative_paths_include_escaped_spaces_quoted_names_and_dotfiles() {
    let screen = terminal(
        80,
        5,
        concat!(
            "Wrote --output=../figs/fit\\ final.png:12:3\r\n",
            "Open \"./paper figures/结果.png\" or .gitignore\r\n",
            "Use Makefile and ../src/.\r\n",
        ),
    );
    for col in 15..38 {
        assert_eq!(
            path_at(&screen, 0, col),
            Some(("../figs/fit final.png".into(), Some(12), Some(3))),
            "column {col}"
        );
    }
    assert_eq!(screen.link_at(Position::new(0, 12)), None);
    assert_eq!(path_at(&screen, 1, 15).unwrap().0, "./paper figures/结果.png");
    assert_eq!(path_at(&screen, 1, 25).unwrap().0, "./paper figures/结果.png");
    assert_eq!(path_at(&screen, 1, 37).unwrap().0, ".gitignore");
    assert_eq!(path_at(&screen, 2, 7).unwrap().0, "Makefile");
    assert_eq!(path_at(&screen, 2, 23).unwrap().0, "../src/.");
}

#[test]
fn an_indented_continuation_and_a_location_suffix_join_in_both_directions() {
    let screen = terminal(80, 5, "wrote ../results/figu\r\n    re.png\r\n    :17:4\r\n");
    for (row, column) in [(0, 12), (1, 7), (2, 5)] {
        assert_eq!(
            path_at(&screen, row, column),
            Some(("../results/figure.png".into(), Some(17), Some(4)))
        );
        let link = screen.link_at(Position::new(row, column)).unwrap();
        assert_eq!(link.spans.len(), 3);
        assert_eq!(link.text, "../results/figure.png:17:4");
    }
    assert!(screen.link_at(Position::new(1, 2)).is_none(), "indent is outside the link");

    let screen = terminal(80, 4, "wrote ./results/turbul\r\n    ence.txt:1\r\n");
    for (row, col) in [(0, 11), (1, 7), (1, 13)] {
        assert_eq!(
            path_at(&screen, row, col),
            Some(("./results/turbulence.txt".into(), Some(1), None))
        );
    }
}

#[test]
fn an_explicit_shell_continuation_and_a_split_escape_keep_the_complete_target() {
    let screen = terminal(
        90,
        6,
        "Wrote ./results/kinet\\\r\n  ics.csv\r\nLink HTTP://[::1]:8080/wiki/Test_(a)?redirect=%2\r\n  Ffoo&line=5.\r\n",
    );
    for (row, col) in [(0, 9), (0, 21), (1, 4)] {
        assert_eq!(path_at(&screen, row, col).unwrap().0, "./results/kinetics.csv");
    }
    for (row, col) in [(2, 13), (2, 34), (3, 4)] {
        assert_eq!(
            screen.link_at(Position::new(row, col)).unwrap().target,
            LinkTarget::Url("HTTP://[::1]:8080/wiki/Test_(a)?redirect=%2Ffoo&line=5".into())
        );
    }
}

#[test]
fn markdown_urls_and_printed_file_uris_keep_url_punctuation() {
    let screen = terminal(
        90,
        5,
        "[docs](https://example.org/wiki/Foo_(bar)?q=one,two;z=3), www.example.org.\r\nfile:///tmp/fit%20final.png\r\n",
    );
    for (row, col, url) in [
        (0, 36, "https://example.org/wiki/Foo_(bar)?q=one,two;z=3"),
        (0, 64, "https://www.example.org"),
        (1, 11, "file:///tmp/fit%20final.png"),
    ] {
        assert_eq!(
            screen.link_at(Position::new(row, col)).unwrap().target,
            LinkTarget::Url(url.into())
        );
    }
    assert!(screen.link_at(Position::new(0, 6)).is_none(), "the Markdown delimiter");
}

#[test]
fn hard_lines_do_not_join_across_quotes_blank_rows_or_separate_paths() {
    let screen = terminal(
        80,
        8,
        concat!(
            "see `./results/`\r\n",
            "    another.csv\r\n",
            "/tmp/first-\r\n",
            "/tmp/second.txt\r\n",
            "https://example.org/path/\r\n",
            "\r\n",
            "  /another.txt",
        ),
    );
    for (row, col, path) in [
        (0, 10, "./results/"),
        (1, 6, "another.csv"),
        (2, 3, "/tmp/first-"),
        (3, 3, "/tmp/second.txt"),
        (6, 5, "/another.txt"),
    ] {
        assert_eq!(path_at(&screen, row, col).unwrap().0, path);
    }
    assert_eq!(
        screen.link_at(Position::new(4, 15)).unwrap().target,
        LinkTarget::Url("https://example.org/path/".into())
    );
}

#[test]
fn a_soft_wrap_uses_offscreen_rows_but_only_marks_visible_cells() {
    let url = "https://example.org/download/a-long-name?q=1234567890";
    let mut screen = terminal(20, 2, url);
    let last = screen.link_at(Position::new(1, 5)).unwrap();
    assert_eq!(last.target, LinkTarget::Url(url.into()));
    assert_eq!(last.spans.len(), 2);
    assert_eq!(last.spans[0].row, 0);
    screen.scroll(Scroll::Oldest);
    let first = screen.link_at(Position::new(0, 5)).unwrap();
    assert_eq!(first.target, last.target);
    assert_eq!(first.spans.len(), 2);
    assert_eq!(first.spans[1].end, 20);
}

#[test]
fn a_link_after_a_long_wrapped_record_is_still_found() {
    let url = "https://example.org/after-long-output";
    let screen = terminal(40, 150, &format!("{} {url}", "x".repeat(5000)));
    let link = screen.link_at(Position::new(125, 10)).unwrap();
    assert_eq!(link.target, LinkTarget::Url(url.into()));
    assert_eq!(link.spans[0].start, 1);
}

#[test]
fn a_path_that_reaches_a_pane_border_stops_there() {
    let path = "./results/first-file.txt";
    assert_eq!(path.len(), 24);
    let screen = terminal(
        50,
        5,
        &format!(
            "\x1b[1;1H{path}│\x1b[2;1H{}┼\x1b[3;1H./other.txt\x1b[3;25H│\x1b[4;25H│",
            "─".repeat(24)
        ),
    );
    assert_eq!(path_at(&screen, 0, 23).unwrap().0, path);
    assert!(screen.link_at(Position::new(1, 5)).is_none());
    assert_eq!(path_at(&screen, 2, 4).unwrap().0, "./other.txt");
}

/// An agent names a file in full once and by its name after: the folders of
/// the paths printed around a name are where that name is looked for next.
#[test]
fn the_folders_of_paths_printed_around_a_name_are_nearest_first() {
    let screen = terminal(
        80,
        8,
        concat!(
            "Old copies are in /tmp/run/prev/.\r\n",
            "- Exported with the same options as \x1b[34mbuild/build.sh\x1b[39m.\r\n",
            "  - MolCrafts-brochure.pptx\r\n",
            "It is in build.sh's TITLE and on the cover in brochure.py (line 183).\r\n",
            "See also ./notes.md and docs/guide/intro.md\r\n",
        ),
    );
    assert_eq!(path_at(&screen, 3, 49).unwrap().0, "brochure.py");
    assert_eq!(
        screen.directories_near(Position::new(3, 49)),
        ["build", "/tmp/run/prev", "docs/guide"].map(String::from)
    );
}

#[test]
fn a_pane_s_neighbours_are_not_its_folders() {
    let screen =
        terminal(40, 3, "\x1b[1;1Hsrc/a.rs\x1b[1;20H│left/x.rs\x1b[2;1Hb.rs\x1b[2;20H│\x1b[3;20H│");
    assert_eq!(screen.directories_near(Position::new(1, 1)), ["src".to_owned()]);
}
