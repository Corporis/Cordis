//! Pixel readback: the shared render pass, drawn into an offscreen target
//! and read back. The same layout, atlas and pass a window draws with.

use cordis_render::{
    BgRect, DrawList, ImageQuad, RenderError, Rgba, SurfaceSize, TerminalRenderer,
};

const RED: Rgba = Rgba::new(1.0, 0.0, 0.0, 1.0);
const GREEN: Rgba = Rgba::new(0.0, 1.0, 0.0, 1.0);
const SIZE: SurfaceSize = SurfaceSize { width: 32, height: 16 };

fn pixel(rgba: &[u8], x: u32, y: u32) -> [u8; 4] {
    let at = ((y * SIZE.width + x) * 4) as usize;
    [rgba[at], rgba[at + 1], rgba[at + 2], rgba[at + 3]]
}

#[tokio::test]
async fn a_cell_background_is_painted_over_the_page() {
    let mut renderer = match TerminalRenderer::offscreen(SIZE).await {
        Ok(renderer) => renderer,
        // A machine with no GPU at all (a bare CI runner) has nothing to read.
        Err(RenderError::NoAdapter) => {
            eprintln!("readback: skipped, no GPU adapter on this machine");
            return;
        }
        Err(error) => panic!("offscreen renderer: {error}"),
    };
    let list = DrawList {
        background: RED,
        rects: vec![BgRect { x: 16.0, y: 0.0, width: 16.0, height: 16.0, color: GREEN }],
        ..DrawList::default()
    };
    assert!(renderer.render(&list).expect("render"));
    let rgba = renderer.read_pixels().expect("read pixels");
    assert_eq!(rgba.len(), (SIZE.width * SIZE.height * 4) as usize);
    assert_eq!(pixel(&rgba, 4, 8), [255, 0, 0, 255]);
    assert_eq!(pixel(&rgba, 24, 8), [0, 255, 0, 255]);
}

#[tokio::test]
async fn images_are_drawn_in_their_layer_and_disappear_after_deletion() {
    let mut renderer = match TerminalRenderer::offscreen(SIZE).await {
        Ok(renderer) => renderer,
        Err(RenderError::NoAdapter) => return,
        Err(error) => panic!("offscreen renderer: {error}"),
    };
    let image = ImageQuad {
        rgba: [0, 0, 255, 255].into(),
        pixel_size: [1, 1],
        bounds: [0.0, 0.0, 32.0, 16.0],
        uv: [0.0, 0.0, 1.0, 1.0],
        z: i32::MIN,
    };
    let mut list = DrawList {
        background: RED,
        rects: vec![BgRect { x: 16.0, y: 0.0, width: 16.0, height: 16.0, color: GREEN }],
        images: vec![image],
        ..DrawList::default()
    };
    assert!(renderer.render(&list).unwrap());
    let rgba = renderer.read_pixels().unwrap();
    assert_eq!(pixel(&rgba, 4, 8), [0, 0, 255, 255]);
    assert_eq!(pixel(&rgba, 24, 8), [0, 255, 0, 255]);

    list.images[0].z = 0;
    assert!(renderer.render(&list).unwrap());
    assert_eq!(pixel(&renderer.read_pixels().unwrap(), 24, 8), [0, 0, 255, 255]);

    list.images.clear();
    assert!(renderer.render(&list).unwrap());
    assert_eq!(pixel(&renderer.read_pixels().unwrap(), 24, 8), [0, 255, 0, 255]);
}

/// A dimmed screen is the page laid partly over all of it: a cell's own
/// colour moves toward the page's, and the page itself is unchanged.
#[tokio::test]
async fn a_veil_fades_everything_toward_the_page() {
    let mut renderer = match TerminalRenderer::offscreen(SIZE).await {
        Ok(renderer) => renderer,
        Err(RenderError::NoAdapter) => {
            eprintln!("readback: skipped, no GPU adapter on this machine");
            return;
        }
        Err(error) => panic!("offscreen renderer: {error}"),
    };
    let black = Rgba::new(0.0, 0.0, 0.0, 1.0);
    let list = DrawList {
        background: black,
        rects: vec![BgRect { x: 16.0, y: 0.0, width: 16.0, height: 16.0, color: GREEN }],
        veil: 0.4,
        ..DrawList::default()
    };
    assert!(renderer.render(&list).expect("render"));
    let rgba = renderer.read_pixels().expect("read pixels");
    assert_eq!(pixel(&rgba, 4, 8), [0, 0, 0, 255], "the page stays the page");
    let [red, green, blue, alpha] = pixel(&rgba, 24, 8);
    assert_eq!((red, blue, alpha), (0, 0, 255));
    assert!((100..220).contains(&green), "green, faded toward black: {green}");
}

#[cfg(windows)]
#[tokio::test]
async fn fading_over_glass_leaves_blank_pixels_clear_and_fades_the_caret() {
    use cordis_render::{Caret, CursorQuad};

    let mut renderer = match TerminalRenderer::offscreen(SIZE).await {
        Ok(renderer) => renderer,
        Err(RenderError::NoAdapter) => {
            eprintln!("readback: skipped, no GPU adapter on this machine");
            return;
        }
        Err(error) => panic!("offscreen renderer: {error}"),
    };
    let mut list = DrawList {
        background: Rgba::new(0.13, 0.21, 0.39, 0.0),
        rects: vec![BgRect { x: 16.0, y: 0.0, width: 16.0, height: 16.0, color: GREEN }],
        cursor: Some(CursorQuad {
            x: 16.0,
            y: 0.0,
            width: 2.0,
            height: 16.0,
            color: RED,
            shape: Caret::Beam,
        }),
        ..DrawList::default()
    };
    for (veil, alpha) in [(0.0, 255), (0.4, 153), (0.0, 255)] {
        list.veil = veil;
        assert!(renderer.render(&list).unwrap());
        let rgba = renderer.read_pixels().unwrap();
        assert_eq!(pixel(&rgba, 4, 8), [0; 4], "blank pixels at veil {veil}");
        assert_eq!(pixel(&rgba, 24, 8), [0, alpha, 0, alpha], "cell at veil {veil}");
        assert_eq!(pixel(&rgba, 17, 8), [alpha, 0, 0, alpha], "caret at veil {veil}");
    }
}

#[tokio::test]
#[cfg(windows)]
async fn the_emoji_preference_paints_latin_chinese_and_color_emoji_on_the_same_row() {
    use cordis_render::TextRun;

    let size = SurfaceSize { width: 256, height: 48 };
    let mut renderer = match TerminalRenderer::offscreen(size).await {
        Ok(renderer) => renderer,
        Err(RenderError::NoAdapter) => {
            eprintln!("readback: skipped, no GPU adapter on this machine");
            return;
        }
        Err(error) => panic!("offscreen renderer: {error}"),
    };
    renderer.set_fonts(String::new(), "Segoe UI Emoji".into());
    let metrics = renderer.measure(20.0).expect("measure with an emoji-only face");
    let white = Rgba::new(1.0, 1.0, 1.0, 1.0);
    let black = Rgba::new(0.0, 0.0, 0.0, 1.0);
    let fragments = [("PS", 0, 2), ("中文", 2, 4), ("😀", 6, 2)];
    let list = DrawList {
        background: black,
        texts: fragments
            .iter()
            .map(|(text, start, columns)| TextRun {
                font_size: metrics.size,
                cell_width: metrics.cell_width,
                x: 8.0 + metrics.cell_x(*start),
                y: 8.0,
                width: metrics.cells_width(*columns),
                height: metrics.line_height,
                text: (*text).into(),
                columns: *columns,
                boundaries: Vec::new(),
                baseline: metrics.baseline(),
                color: white,
                bold: false,
                italic: false,
            })
            .collect(),
        ..DrawList::default()
    };
    assert!(renderer.render(&list).unwrap());
    let rgba = renderer.read_pixels().unwrap();
    for (text, start, columns) in fragments {
        let left = 8 + metrics.cell_x(start) as usize;
        let right = left + metrics.cells_width(columns) as usize;
        let area = rgba
            .chunks_exact(size.width as usize * 4)
            .flat_map(|row| row[left * 4..right * 4].chunks_exact(4));
        let colored = text == "😀";
        assert!(
            area.into_iter().any(|pixel| {
                if colored {
                    pixel[0] != pixel[1] || pixel[1] != pixel[2]
                } else {
                    pixel[0] > 64 && pixel[0] == pixel[1] && pixel[1] == pixel[2]
                }
            }),
            "no painted glyphs for {text}"
        );
    }
}
