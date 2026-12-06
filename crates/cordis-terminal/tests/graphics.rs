use std::sync::Arc;

use cordis_terminal::{ScreenSize, Scroll, Terminal};

// A red 1×1 PNG sent exactly as Codex sends image data, in two Kitty chunks.
const START: &[u8] = b"\x1b_Ga=T,t=d,f=100,c=2,r=1,q=2,i=17,m=1,C=1;iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAA\x1b\\";
const END: &[u8] = b"\x1b_Gm=0;DUlEQVR4nGP4z8DwHwAFAAH/iZk9HQAAAABJRU5ErkJggg==\x1b\\";
const DELETE: &[u8] = b"\x1b_Ga=d,d=I,i=17,q=2;\x1b\\";

#[test]
fn chunked_png_placement_survives_frame_updates_and_can_be_removed() {
    let mut terminal = Terminal::new(ScreenSize::new(24, 6));
    terminal.fit(terminal.size(), Some([9, 18]));
    terminal.feed(b"\x1b[?1049h\x1b[3;5H");
    for byte in START {
        terminal.feed(&[*byte]);
    }
    assert!(terminal.take_frame_delta().images.is_empty());
    terminal.feed(END);
    let frame = terminal.take_frame_delta();
    let [image] = &*frame.images else { panic!("expected one image, got {:?}", frame.images) };
    assert_eq!(image.cell, [4, 2]);
    assert_eq!(image.pixels.size, [1, 1]);
    assert_eq!(&*image.pixels.rgba, &[255, 0, 0, 255]);
    assert!(image.size[0] > 0 && image.size[0] <= 18);
    assert!(image.size[1] > 0 && image.size[1] <= 18);
    assert_eq!((frame.cursor.position.column, frame.cursor.position.row), (4, 2));

    terminal.feed(b"\x1b[1;1Hlabel");
    let after_text = terminal.take_frame_delta();
    assert!(Arc::ptr_eq(&frame.images[0].pixels, &after_text.images[0].pixels));
    terminal.feed(DELETE);
    assert!(terminal.take_frame_delta().images.is_empty());
}

#[test]
fn an_image_scrolls_with_text_and_stays_on_its_screen() {
    let mut terminal = Terminal::new(ScreenSize::new(24, 4));
    terminal.feed(b"\x1b[2;1H");
    terminal.feed(START);
    terminal.feed(END);
    assert_eq!(terminal.images()[0].cell, [0, 1]);
    terminal.feed(b"\x1b[4;1H\r\n");
    assert_eq!(terminal.images()[0].cell, [0, 0]);
    terminal.scroll(Scroll::Lines(1));
    assert_eq!(terminal.images()[0].cell, [0, 1]);
    terminal.scroll(Scroll::Live);
    terminal.feed(b"\x1b[?1049h");
    assert!(terminal.images().is_empty());
    terminal.feed(b"\x1b[?1049l");
    assert_eq!(terminal.images()[0].cell, [0, 0]);
}

#[test]
fn graphics_and_device_replies_share_the_ghostty_stream() {
    let mut terminal = Terminal::new(ScreenSize::new(24, 6));
    terminal.feed(b"\x1b_Ga=q,i=17,t=d,f=24,s=1,v=1;AAAA\x1b\\\x1b[c");
    let reply = terminal.take_replies();
    assert_eq!(reply, b"\x1b_Gi=17;OK\x1b\\\x1b[?62;22c");
}

/// Inside tmux the environment names tmux, so a program asks tmux what its
/// client called itself. Codex draws images only for `ghostty ` or `kitty(`.
#[test]
fn the_terminal_names_the_engine_that_draws_its_images() {
    let mut terminal = Terminal::new(ScreenSize::new(24, 6));
    terminal.feed(b"\x1b[>q");
    let reply = String::from_utf8(terminal.take_replies()).unwrap();
    let version = reply.strip_prefix("\x1bP>|ghostty ").and_then(|it| it.strip_suffix("\x1b\\"));
    assert!(version.is_some_and(|it| it.starts_with(|c: char| c.is_ascii_digit())), "{reply:?}");
}

/// Programs that draw images scale them by the size of a cell. Nothing is
/// claimed before a frontend has said what that is.
#[test]
fn size_queries_are_answered_once_the_cell_size_is_known() {
    let mut terminal = Terminal::new(ScreenSize::new(24, 6));
    terminal.feed(b"\x1b[16t\x1b[14t");
    assert_eq!(terminal.take_replies(), b"");
    assert_eq!(terminal.cell_size(), None);
    terminal.fit(terminal.size(), Some([9, 18]));
    assert_eq!(terminal.cell_size(), Some([9, 18]));
    terminal.feed(b"\x1b[16t\x1b[14t");
    assert_eq!(terminal.take_replies(), b"\x1b[6;18;9t\x1b[4;108;216t");
}

/// The cell size may be the one the engine starts with.
#[test]
fn the_default_cell_size_can_be_the_real_one() {
    let mut terminal = Terminal::new(ScreenSize::new(24, 6));
    terminal.fit(terminal.size(), Some([8, 16]));
    terminal.feed(b"\x1b[16t");
    assert_eq!(terminal.take_replies(), b"\x1b[6;16;8t");
}

/// What a program inside tmux draws with: the image is placed by characters
/// tmux moves about like any others.
#[test]
fn unicode_placeholders_place_an_image() {
    let mut terminal = Terminal::new(ScreenSize::new(24, 6));
    terminal.fit(terminal.size(), Some([9, 18]));
    terminal.feed(b"\x1b_Ga=T,U=1,t=d,f=100,c=2,r=1,q=2,i=17,m=1;iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAA\x1b\\");
    terminal.feed(END);
    assert!(terminal.images().is_empty());
    terminal.feed(
        "\x1b[3;5H\x1b[38;5;17m\u{10eeee}\u{305}\u{305}\u{10eeee}\u{305}\u{30d}\x1b[0m".as_bytes(),
    );
    assert_eq!(terminal.images().len(), 1);
    assert_eq!(terminal.images()[0].cell[1], 2);
    assert!(!terminal.screen().text().contains('\u{10eeee}'));
    // Scrolled by the text it is in.
    terminal.feed(b"\x1b[6;1H\r\n");
    assert_eq!(terminal.images()[0].cell[1], 1);
    terminal.feed(b"\x1b[2J");
    assert!(terminal.images().is_empty());
}

/// A photo as a camera takes it: 12 megapixels, 48 MB once decoded.
#[test]
fn a_photo_is_shown() {
    let (width, height) = (4032u32, 3024u32);
    let mut png = Vec::new();
    image::DynamicImage::new_rgb8(width, height)
        .write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png)
        .unwrap();
    let mut terminal = Terminal::new(ScreenSize::new(80, 24));
    terminal.fit(terminal.size(), Some([9, 18]));
    let data = base64(&png);
    let chunks: Vec<&[u8]> = data.as_bytes().chunks(4096).collect();
    for (index, chunk) in chunks.iter().enumerate() {
        let more = u8::from(index + 1 < chunks.len());
        let head = if index == 0 {
            format!("\x1b_Ga=T,f=100,c=40,r=20,i=5,m={more};")
        } else {
            format!("\x1b_Gm={more};")
        };
        terminal.feed(head.as_bytes());
        terminal.feed(chunk);
        terminal.feed(b"\x1b\\");
    }
    assert_eq!(String::from_utf8_lossy(&terminal.take_replies()), "\x1b_Gi=5;OK\x1b\\");
    assert_eq!(terminal.images()[0].pixels.size, [width, height]);
}

fn base64(bytes: &[u8]) -> String {
    const DIGITS: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    bytes
        .chunks(3)
        .flat_map(|chunk| {
            let word = chunk.iter().fold(0u32, |word, byte| word << 8 | u32::from(*byte))
                << (8 * (3 - chunk.len()));
            let digit = move |at: usize| DIGITS[(word >> (18 - 6 * at) & 63) as usize] as char;
            (0..4).map(move |at| if at <= chunk.len() { digit(at) } else { '=' })
        })
        .collect()
}
