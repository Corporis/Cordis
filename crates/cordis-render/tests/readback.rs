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
