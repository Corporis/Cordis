//! The GPU half: a draw list into a `wgpu` pass, glyphs through `glyphon`.
//!
//! `wgpu`, `glyphon` and `cosmic-text` types stop here (spec §8). Callers
//! hand in a [`DrawList`](crate::draw::DrawList) and get pixels; nothing
//! above this module knows what a texture atlas is.
//!
//! Grid alignment is not left to the shaper. A terminal is a grid: every
//! cell is one column wide (or two), and letting the text system choose
//! advances drifts out of alignment within a line of box-drawing characters.
//! `Buffer::set_monospace_width` forces every grapheme to the column pitch we
//! measured, which is the GPU equivalent of `FontMetrics::tracking`.

use unicode_segmentation::UnicodeSegmentation;

use glyphon::{
    Attrs, Buffer, Cache, Color, ColorMode, Family, FontSystem, Metrics, Resolution, Shaping,
    Style, SwashCache, TextArea, TextAtlas, TextBounds, TextRenderer, Viewport, Weight, fontdb,
};

use crate::draw::{DrawList, Rgba, TextRun};
use crate::metrics::FontMetrics;

/// What a surface must tell us before the first frame.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SurfaceSize {
    pub width: u32,
    pub height: u32,
}

#[derive(Debug, thiserror::Error)]
pub enum RenderError {
    #[error("no suitable GPU adapter")]
    NoAdapter,
    #[error("no suitable GPU device: {0}")]
    NoDevice(String),
    #[error("surface configuration failed: {0}")]
    Surface(String),
    #[error("font: {0}")]
    Font(String),
}

/// Font measurements taken from a real face.
///
/// `cosmic-text` shapes; we ask it how far one narrow and one wide character
/// advance at `size`, which is what [`FontMetrics`] needs. A caller that
/// already knows the numbers can use [`FontMetrics::from_advances`] and skip
/// this entirely.
fn family(name: &str) -> Family<'_> {
    if name.is_empty() { Family::Monospace } else { Family::Name(name) }
}

/// The weight to ask of a named family. cosmic-text keeps a named face only
/// when its weight matches exactly (or its `wght` axis covers the request);
/// any other weight falls through to whatever face has it. So the weight of
/// the face CSS would pick in that family is asked for: its bold where it has
/// one, PingFang's semibold, and the one face a stored face id names.
fn requested_weight(fonts: &FontSystem, name: &str, bold: bool) -> Weight {
    let css = if bold { Weight::BOLD } else { Weight::NORMAL };
    if name.is_empty() {
        return css;
    }
    let query =
        fontdb::Query { families: &[Family::Name(name)], weight: css, ..Default::default() };
    let Some(face) = fonts.db().query(&query).and_then(|id| fonts.db().face(id)) else {
        return css;
    };
    if variable_covers(fonts.db(), face.id, css.0) { css } else { face.weight }
}

/// The family double-width text is drawn in: the chosen one, the primary when
/// it has such glyphs, or the platform's. Always one family where there is
/// one — left to fallback, every character is looked for on its own, and a
/// line of Chinese comes out in a Japanese face with the odd Songti glyph.
fn wide_face(fonts: &FontSystem, primary: &str, wide: &str) -> String {
    if !wide.is_empty() {
        return wide.to_owned();
    }
    if !primary.is_empty() && covers(fonts.db(), primary, WIDE_SAMPLE) {
        return primary.to_owned();
    }
    crate::fallback::WIDE_FAMILIES
        .iter()
        .find(|family| covers(fonts.db(), family, WIDE_SAMPLE))
        .map_or_else(|| primary.to_owned(), |family| (*family).to_owned())
}

/// What a double-width cell is measured from.
const WIDE_SAMPLE: char = '中';

/// Whether `family` is installed and has `character`.
fn covers(db: &fontdb::Database, family: &str, character: char) -> bool {
    let query = fontdb::Query { families: &[Family::Name(family)], ..Default::default() };
    db.query(&query)
        .and_then(|id| {
            db.with_face_data(id, |data, index| {
                ttf_parser::Face::parse(data, index)
                    .is_ok_and(|face| face.glyph_index(character).is_some())
            })
        })
        .unwrap_or(false)
}

fn variable_covers(db: &fontdb::Database, id: fontdb::ID, weight: u16) -> bool {
    db.with_face_data(id, |data, index| {
        let Ok(font) = ttf_parser::Face::parse(data, index) else {
            return false;
        };
        let tag = ttf_parser::Tag::from_bytes(b"wght");
        let weight = f32::from(weight);
        font.variation_axes()
            .into_iter()
            .any(|axis| axis.tag == tag && axis.min_value <= weight && weight <= axis.max_value)
    })
    .unwrap_or(false)
}

fn face_matches(fonts: &FontSystem, id: fontdb::ID, name: &str) -> bool {
    fonts.db().face(id).is_some_and(|face| face.families.iter().any(|(family, _)| family == name))
}

pub(crate) fn measure_font(
    fonts: &mut FontSystem,
    size: f32,
    primary: &str,
    wide_family: &str,
) -> Result<FontMetrics, RenderError> {
    let metrics = Metrics::new(size, size * 1.2);

    let measure = |fonts: &mut FontSystem, text: &str, name: &str| -> Result<f32, RenderError> {
        if !name.is_empty()
            && !fonts
                .db()
                .faces()
                .any(|face| face.families.iter().any(|(family, _)| family == name))
        {
            return Err(RenderError::Font(format!("font '{name}' is not installed")));
        }
        let mut buffer = Buffer::new(fonts, metrics);
        let attrs = Attrs::new().family(family(name)).weight(requested_weight(fonts, name, false));
        buffer.set_text(text, &attrs, Shaping::Advanced, None);
        buffer.shape_until_scroll(fonts, false);
        let Some(run) = buffer.layout_runs().next() else {
            return Err(RenderError::Font(format!("font '{name}' produced no glyphs")));
        };
        if !name.is_empty()
            && (run.glyphs.is_empty()
                || run.glyphs.iter().any(|glyph| !face_matches(fonts, glyph.font_id, name)))
        {
            return Err(RenderError::Font(format!("font '{name}' cannot shape {text:?}")));
        }
        Ok(run.line_w)
    };

    let narrow = measure(fonts, "M", primary)?;
    let wide_name = wide_face(fonts, primary, wide_family);
    let wide = measure(fonts, &WIDE_SAMPLE.to_string(), &wide_name)?;
    Ok(FontMetrics::from_advances(size, narrow, wide, size * 1.2))
}

fn glyph_color(color: Rgba) -> Color {
    let [r, g, b, a] = color.to_bytes();
    Color::rgba(r, g, b, a)
}

/// A solid-colour quad pipeline for cell backgrounds and the caret.
///
/// Not a 2D scene renderer — just the two rectangles a terminal needs under
/// its glyphs. Anything richer would be the layer §22 forbids.
struct QuadPipeline {
    pipeline: wgpu::RenderPipeline,
    vertices: wgpu::Buffer,
    capacity: usize,
    instances: Vec<QuadVertex>,
    /// The target encodes on write, so colours go in linear.
    srgb: bool,
}

/// A palette colour is sRGB. An `*Srgb` target encodes whatever is written
/// to it, so writing sRGB values encodes them twice — `#12141A` comes out
/// as a mid grey. glyphon linearises its own colours; quads and the clear
/// colour are ours to convert.
fn linear(color: Rgba) -> Rgba {
    let channel = |c: f32| {
        if c <= 0.04045 { c / 12.92 } else { ((c + 0.055) / 1.055).powf(2.4) }
    };
    Rgba::new(channel(color.red), channel(color.green), channel(color.blue), color.alpha)
}

#[repr(C)]
#[derive(Clone, Copy, Debug, bytemuck::Pod, bytemuck::Zeroable)]
struct QuadVertex {
    position: [f32; 2],
    color: [f32; 4],
}

const QUAD_SHADER: &str = r#"
struct VsOut {
    @builtin(position) clip: vec4<f32>,
    @location(0) color: vec4<f32>,
}

@vertex
fn vs_main(@location(0) position: vec2<f32>, @location(1) color: vec4<f32>) -> VsOut {
    var out: VsOut;
    // Positions arrive in normalised surface space with y down.
    out.clip = vec4<f32>(
        position.x * 2.0 - 1.0,
        1.0 - position.y * 2.0,
        0.0,
        1.0,
    );
    out.color = color;
    return out;
}

@fragment
fn fs_main(in: VsOut) -> @location(0) vec4<f32> {
    return in.color;
}
"#;

impl QuadPipeline {
    fn new(device: &wgpu::Device, format: wgpu::TextureFormat) -> Self {
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("tether-render quads"),
            source: wgpu::ShaderSource::Wgsl(QUAD_SHADER.into()),
        });
        let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("tether-render quads"),
            bind_group_layouts: &[],
            immediate_size: 0,
        });
        let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("tether-render quads"),
            layout: Some(&layout),
            vertex: wgpu::VertexState {
                module: &shader,
                entry_point: Some("vs_main"),
                compilation_options: Default::default(),
                buffers: &[Some(wgpu::VertexBufferLayout {
                    array_stride: std::mem::size_of::<QuadVertex>() as wgpu::BufferAddress,
                    step_mode: wgpu::VertexStepMode::Vertex,
                    attributes: &wgpu::vertex_attr_array![0 => Float32x2, 1 => Float32x4],
                })],
            },
            fragment: Some(wgpu::FragmentState {
                module: &shader,
                entry_point: Some("fs_main"),
                compilation_options: Default::default(),
                targets: &[Some(wgpu::ColorTargetState {
                    format,
                    blend: Some(wgpu::BlendState::ALPHA_BLENDING),
                    write_mask: wgpu::ColorWrites::ALL,
                })],
            }),
            primitive: wgpu::PrimitiveState::default(),
            depth_stencil: None,
            multisample: wgpu::MultisampleState::default(),
            multiview_mask: None,
            cache: None,
        });

        let capacity = 64 * 6;
        let vertices = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("tether-render quads"),
            size: (capacity * std::mem::size_of::<QuadVertex>()) as u64,
            usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });

        Self { pipeline, vertices, capacity, instances: Vec::new(), srgb: format.is_srgb() }
    }

    fn push_rect(
        &mut self,
        x: f32,
        y: f32,
        width: f32,
        height: f32,
        color: Rgba,
        screen: (f32, f32),
    ) {
        let (sw, sh) = screen;
        if sw <= 0.0 || sh <= 0.0 {
            return;
        }
        let normalise = |px: f32, py: f32| [px / sw, py / sh];
        let color = if self.srgb { linear(color) } else { color };
        let c = [color.red, color.green, color.blue, color.alpha];
        let a = normalise(x, y);
        let b = normalise(x + width, y);
        let d = normalise(x, y + height);
        let e = normalise(x + width, y + height);
        for (p0, p1, p2) in [(a, b, d), (b, e, d)] {
            for position in [p0, p1, p2] {
                self.instances.push(QuadVertex { position, color: c });
            }
        }
    }

    fn upload(&mut self, device: &wgpu::Device, queue: &wgpu::Queue) {
        let needed = self.instances.len();
        if needed > self.capacity {
            self.capacity = needed.next_power_of_two().max(6);
            self.vertices = device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("tether-render quads"),
                size: (self.capacity * std::mem::size_of::<QuadVertex>()) as u64,
                usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            });
        }
        if !self.instances.is_empty() {
            queue.write_buffer(&self.vertices, 0, bytemuck::cast_slice(&self.instances));
        }
    }

    fn draw_range<'pass>(
        &'pass self,
        pass: &mut wgpu::RenderPass<'pass>,
        range: std::ops::Range<u32>,
    ) {
        if self.instances.is_empty() {
            return;
        }
        pass.set_pipeline(&self.pipeline);
        pass.set_vertex_buffer(0, self.vertices.slice(..));
        pass.draw(range, 0..1);
    }

    fn clear(&mut self) {
        self.instances.clear();
    }
}

/// A terminal surface: device, swapchain-sized target, glyph atlas.
///
/// Construction needs a window handle only so `wgpu` can make a surface; the
/// draw path itself is toolkit-free. An offscreen target is the same type
/// with a texture instead of a surface — which is how the headless tests
/// exercise a frame (spec §15).
pub struct TerminalRenderer {
    #[cfg(feature = "diagnostics")]
    gpu_timers: Vec<crate::diagnostics::GpuTimer>,
    device: wgpu::Device,
    queue: wgpu::Queue,
    surface: Option<wgpu::Surface<'static>>,
    offscreen: Option<wgpu::Texture>,
    readback: Option<wgpu::Buffer>,
    layout: crate::layout::LayoutCache,
    font_generation: u64,
    config: wgpu::SurfaceConfiguration,
    fonts: FontSystem,
    swash: SwashCache,
    atlas: TextAtlas,
    text: TextRenderer,
    viewport: Viewport,
    quads: QuadPipeline,
    images: Option<crate::images::Images>,
    buffers: Vec<Buffer>,
    /// What each cached buffer was shaped from. A keystroke changes one run;
    /// reshaping the rest of the screen on the UI thread is how typing stalls.
    buffer_keys: Vec<BufferKey>,
    font_family: String,
    wide_font_family: String,
    /// [`wide_face`] of the two, until either or the catalogue changes.
    wide_face: Option<String>,
    size: SurfaceSize,
    baseline_cache: Option<(u32, u32, f32)>,
    metrics_cache: Option<(u32, FontMetrics)>,
    /// The least margin round the grid, in pixels. `Some` centres the grid
    /// and carries its edge backgrounds out to the surface's edges; `None`
    /// draws it at the corner, for a consumer that lays out its own margin.
    padding: Option<f32>,
    device_error: std::sync::Arc<std::sync::Mutex<Option<String>>>,
}

impl TerminalRenderer {
    /// Attaches the shared renderer to a host-owned Win32 window.
    ///
    /// Backend policy and native surface construction stay inside this crate;
    /// bindings do not construct GPU instances. The native host owns scheduling,
    /// input and DPI, and supplies physical-pixel sizes and font measurements.
    ///
    /// # Safety
    ///
    /// The host creates/destroys the live HWND on its owning UI thread, serializes
    /// rendering/resizing, and drops this renderer before destroying the window.
    pub async unsafe fn attach_hwnd(hwnd: isize, size: SurfaceSize) -> Result<Self, RenderError> {
        let instance = crate::platform::instance();
        // SAFETY: forwarded unchanged from this method's host lifetime contract.
        unsafe { Self::from_hwnd(&instance, hwnd, size) }.await
    }

    /// Creates a renderer for a window the caller already owns.
    ///
    /// This lower-level Rust entry point accepts a wgpu surface target. Native
    /// SDK bindings use attachment methods instead, keeping wgpu types out of
    /// the C#/Swift API.
    pub async fn new(
        instance: &wgpu::Instance,
        target: wgpu::SurfaceTarget<'static>,
        size: SurfaceSize,
    ) -> Result<Self, RenderError> {
        let surface = instance
            .create_surface(target)
            .map_err(|error| RenderError::Surface(error.to_string()))?;
        Self::with_surface(instance, surface, size).await
    }

    /// Creates a renderer for a Win32 `HWND`.
    ///
    /// The caller keeps the window alive; the surface does not own it. This is
    /// the seam a WinUI host uses — the handle is a pointer-sized integer, not
    /// a UI toolkit type (spec §8).
    ///
    /// # Safety
    ///
    /// `hwnd` must be a valid `HWND` that outlives the returned renderer.
    pub async unsafe fn from_hwnd(
        instance: &wgpu::Instance,
        hwnd: isize,
        size: SurfaceSize,
    ) -> Result<Self, RenderError> {
        // SAFETY: the host guarantees that the window outlives this renderer.
        let surface = unsafe { crate::platform::surface_from_hwnd(instance, hwnd) }?;
        Self::with_surface(instance, surface, size).await
    }

    /// Creates a renderer for an existing presentation surface.
    /// This lower-level Rust integration point is not an offscreen renderer.
    pub async fn with_surface(
        instance: &wgpu::Instance,
        surface: wgpu::Surface<'static>,
        size: SurfaceSize,
    ) -> Result<Self, RenderError> {
        Self::initialize(instance, Some(surface), size).await
    }

    /// Headless GPU target. Uses exactly the same layout, atlas and render pass.
    pub async fn offscreen(size: SurfaceSize) -> Result<Self, RenderError> {
        Self::initialize(&crate::platform::instance(), None, size).await
    }

    async fn initialize(
        instance: &wgpu::Instance,
        surface: Option<wgpu::Surface<'static>>,
        size: SurfaceSize,
    ) -> Result<Self, RenderError> {
        let adapter = instance
            .request_adapter(&wgpu::RequestAdapterOptions {
                power_preference: wgpu::PowerPreference::LowPower,
                compatible_surface: surface.as_ref(),
                force_fallback_adapter: false,
                apply_limit_buckets: true,
            })
            .await
            .map_err(|error| {
                tracing::debug!(%error, "no suitable GPU adapter");
                RenderError::NoAdapter
            })?;

        #[cfg(feature = "diagnostics")]
        crate::diagnostics::adapter(&adapter.get_info());
        #[cfg(feature = "diagnostics")]
        let requested = adapter.features() & wgpu::Features::TIMESTAMP_QUERY;
        #[cfg(not(feature = "diagnostics"))]
        let requested = wgpu::Features::empty();
        let (device, queue) = adapter
            .request_device(&wgpu::DeviceDescriptor {
                label: Some("tether-render"),
                required_features: requested,
                required_limits: wgpu::Limits::downlevel_webgl2_defaults()
                    .using_resolution(adapter.limits()),
                experimental_features: wgpu::ExperimentalFeatures::disabled(),
                memory_hints: wgpu::MemoryHints::default(),
                trace: Default::default(),
            })
            .await
            .map_err(|error| RenderError::NoDevice(error.to_string()))?;

        let device_error = std::sync::Arc::new(std::sync::Mutex::new(None));
        let lost = std::sync::Arc::clone(&device_error);
        device.set_device_lost_callback(move |reason, message| {
            *lost.lock().expect("device error") =
                Some(format!("device lost: {reason:?}: {message}"));
        });
        let uncaptured = std::sync::Arc::clone(&device_error);
        device.on_uncaptured_error(std::sync::Arc::new(move |error: wgpu::Error| {
            *uncaptured.lock().expect("device error") = Some(error.to_string());
        }));

        let capabilities = surface.as_ref().map(|surface| surface.get_capabilities(&adapter));
        let format = capabilities
            .as_ref()
            .and_then(|caps| {
                caps.formats
                    .iter()
                    .copied()
                    .find(|format| !format.is_srgb())
                    .or_else(|| caps.formats.first().copied())
            })
            .unwrap_or(wgpu::TextureFormat::Bgra8Unorm);
        let usage = wgpu::TextureUsages::RENDER_ATTACHMENT;
        #[cfg(feature = "diagnostics")]
        let usage = if std::env::var_os("TETHER_RENDER_CAPTURE").is_some()
            && capabilities
                .as_ref()
                .is_some_and(|c| c.usages.contains(wgpu::TextureUsages::COPY_SRC))
        {
            usage | wgpu::TextureUsages::COPY_SRC
        } else {
            usage
        };
        let config = wgpu::SurfaceConfiguration {
            usage,
            format,
            width: size.width.max(1),
            height: size.height.max(1),
            // Fifo, not mailbox. Mailbox is a flip-model present; on the GL
            // fallback a child window presents that to nowhere.
            present_mode: wgpu::PresentMode::AutoVsync,
            desired_maximum_frame_latency: 2,
            alpha_mode: capabilities
                .as_ref()
                .and_then(|c| {
                    // Allow the native compositor to honor background alpha;
                    // opaque mode discards the window's transparent pixels.
                    c.alpha_modes
                        .iter()
                        .copied()
                        .find(|mode| *mode == wgpu::CompositeAlphaMode::PostMultiplied)
                        .or_else(|| c.alpha_modes.first().copied())
                })
                .unwrap_or(wgpu::CompositeAlphaMode::Opaque),
            color_space: wgpu::SurfaceColorSpace::Srgb,
            view_formats: vec![],
        };
        if let Some(surface) = &surface {
            surface.configure(&device, &config);
        }

        let cache = Cache::new(&device);
        // Store premultiplied sRGB bytes, matching native UI compositors.
        // Encoding a linear blend into an sRGB attachment raises RGB without
        // raising alpha, producing bright/color fringes on transparent text.
        let mut atlas = TextAtlas::with_color_mode(
            &device,
            &queue,
            &cache,
            format,
            if format.is_srgb() { ColorMode::Accurate } else { ColorMode::Web },
        );
        let text = TextRenderer::new(&mut atlas, &device, wgpu::MultisampleState::default(), None);
        let viewport = Viewport::new(&device, &cache);
        let quads = QuadPipeline::new(&device, format);

        let (fonts, font_generation) = crate::fonts::snapshot();
        Ok(Self {
            #[cfg(feature = "diagnostics")]
            gpu_timers: (0..4).filter_map(|_| crate::diagnostics::GpuTimer::new(&device)).collect(),
            device,
            queue,
            surface,
            config,
            fonts,
            font_generation,
            layout: Default::default(),
            offscreen: None,
            readback: None,
            font_family: String::new(),
            wide_font_family: String::new(),
            wide_face: None,
            baseline_cache: None,
            metrics_cache: None,
            padding: None,
            device_error,
            swash: SwashCache::new(),
            atlas,
            text,
            viewport,
            quads,
            images: None,
            buffers: Vec::new(),
            buffer_keys: Vec::new(),
            size,
        })
    }

    pub fn size(&self) -> SurfaceSize {
        self.size
    }

    /// Explicit GPU completion for tests/evaluation. Native frame submission
    /// never calls this and does not wait for presentation or readback.
    pub fn wait_idle(&self) -> Result<(), RenderError> {
        self.device
            .poll(wgpu::PollType::Wait {
                submission_index: None,
                timeout: Some(std::time::Duration::from_secs(5)),
            })
            .map(|_| ())
            .map_err(|error| RenderError::Surface(error.to_string()))
    }

    /// Read the last offscreen frame as tightly packed RGBA8. Window drawing
    /// never waits for readback; this explicit operation is for pixel tests.
    pub fn read_pixels(&mut self) -> Result<Vec<u8>, RenderError> {
        let texture = self
            .offscreen
            .as_ref()
            .ok_or_else(|| RenderError::Surface("no offscreen frame".into()))?;
        let width = self.config.width;
        let height = self.config.height;
        let pitch = (width * 4).div_ceil(256) * 256;
        let bytes = u64::from(pitch) * u64::from(height);
        if self.readback.as_ref().is_none_or(|buffer| buffer.size() != bytes) {
            self.readback = Some(self.device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("terminal snapshot"),
                size: bytes,
                usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
                mapped_at_creation: false,
            }));
        }
        let buffer = self.readback.as_ref().expect("readback buffer");
        let mut encoder = self.device.create_command_encoder(&Default::default());
        encoder.copy_texture_to_buffer(
            texture.as_image_copy(),
            wgpu::TexelCopyBufferInfo {
                buffer,
                layout: wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(pitch),
                    rows_per_image: Some(height),
                },
            },
            wgpu::Extent3d { width, height, depth_or_array_layers: 1 },
        );
        let (sender, receiver) = std::sync::mpsc::channel();
        encoder.map_buffer_on_submit(buffer, wgpu::MapMode::Read, .., move |result| {
            let _ = sender.send(result);
        });
        self.queue.submit(Some(encoder.finish()));
        self.wait_idle()?;
        receiver
            .recv()
            .map_err(|e| RenderError::Surface(e.to_string()))?
            .map_err(|e| RenderError::Surface(e.to_string()))?;
        let mapped =
            buffer.slice(..).get_mapped_range().map_err(|e| RenderError::Surface(e.to_string()))?;
        let mut rgba = Vec::with_capacity(width as usize * height as usize * 4);
        for row in mapped.chunks(pitch as usize).take(height as usize) {
            for pixel in row[..width as usize * 4].as_chunks::<4>().0 {
                rgba.extend_from_slice(&[pixel[2], pixel[1], pixel[0], pixel[3]]);
            }
        }
        drop(mapped);
        buffer.unmap();
        Ok(rgba)
    }

    pub fn resize(&mut self, size: SurfaceSize) {
        self.size = SurfaceSize { width: size.width.max(1), height: size.height.max(1) };
        self.config.width = self.size.width;
        self.config.height = self.size.height;
        self.layout.invalidate();
        if let Some(surface) = &self.surface {
            surface.configure(&self.device, &self.config);
        }
    }

    /// Common frame entry point for every native host.
    ///
    /// Geometry, overlays, shaping and submission belong to the renderer, not
    /// its C#/Swift bindings. Font size and surface dimensions are physical
    /// pixels; the host converts native DIP/point units exactly once.
    /// `Ok(true)` means a target was drawn: a presented swapchain image, or
    /// the offscreen texture. `Ok(false)` means the compositor skipped the
    /// acquire. The layout cache is already updated; the caller keeps its
    /// damage and tries again.
    pub fn draw_frame(
        &mut self,
        frame: &crate::Frame,
        palette: &crate::Palette,
        overlay: &crate::Overlay,
        font_size: f32,
    ) -> Result<bool, RenderError> {
        self.draw_update(frame, palette, overlay, font_size, None)
    }

    /// `None` rebuilds all rows; an empty slice updates only pointer/caret marks.
    pub fn draw_update(
        &mut self,
        frame: &crate::Frame,
        palette: &crate::Palette,
        overlay: &crate::Overlay,
        font_size: f32,
        dirty: Option<&[u32]>,
    ) -> Result<bool, RenderError> {
        #[cfg(feature = "diagnostics")]
        let layout_started = std::time::Instant::now();
        let metrics = self.measure(font_size)?;
        let placement = self.padding.map(|inset| crate::Placement {
            inset,
            width: self.config.width as f32,
            height: self.config.height as f32,
        });
        let list = self.layout.prepare_placed(frame, &metrics, palette, overlay, dirty, placement);
        #[cfg(feature = "diagnostics")]
        crate::diagnostics::record(
            "metrics_layout_ms",
            layout_started.elapsed().as_secs_f64() * 1000.0,
        );
        self.render(&list)
    }

    /// Draws one prepared frame.
    ///
    /// Background quads first, glyphs over them, the caret last — the same
    /// paint order [`crate::layout::prepare`] emits.
    /// `Ok(false)` is a skipped acquire (timeout or occlusion), not a presented
    /// frame. An offscreen target has no swapchain and returns `Ok(true)`.
    pub fn render(&mut self, list: &DrawList) -> Result<bool, RenderError> {
        if let Some(error) = self.device_error.lock().expect("device error").as_ref() {
            return Err(RenderError::Surface(error.clone()));
        }
        // Release the previous frame's atlas pins, including when presentation
        // was skipped while hidden. glyphon can then evict unused glyphs.
        self.atlas.trim();
        #[cfg(feature = "diagnostics")]
        let render_started = std::time::Instant::now();
        #[cfg(feature = "diagnostics")]
        let text_started = std::time::Instant::now();
        #[cfg(feature = "diagnostics")]
        let _ = self.device.poll(wgpu::PollType::Poll);
        let screen = (self.config.width as f32, self.config.height as f32);
        self.viewport.update(
            &self.queue,
            Resolution { width: self.config.width, height: self.config.height },
        );
        if !list.images.is_empty() {
            self.images
                .get_or_insert_with(|| crate::images::Images::new(&self.device, self.config.format))
                .prepare(&self.device, &self.queue, &list.images, screen);
        } else if let Some(images) = &mut self.images {
            images.prepare(&self.device, &self.queue, &[], screen);
        }

        self.quads.clear();
        for rect in &list.rects {
            self.quads.push_rect(rect.x, rect.y, rect.width, rect.height, rect.color, screen);
        }

        // Glyphs. One `Buffer` per run, placed by `left`/`top`. Unchanged
        // runs keep the buffer shaped last frame.
        self.sync_buffers(&list.texts);

        // All fragments in a terminal row share the primary font's baseline.
        // Independently centering fallback fonts makes mixed text jump vertically.
        let baseline = list
            .texts
            .first()
            .map(|run| {
                let key = (run.font_size.to_bits(), run.height.to_bits());
                if let Some((size, height, baseline)) = self.baseline_cache
                    && (size, height) == key
                {
                    return baseline;
                }
                let baseline =
                    font_baseline(&mut self.fonts, run.font_size, run.height, &self.font_family);
                self.baseline_cache = Some((key.0, key.1, baseline));
                baseline
            })
            .unwrap_or(0.0);
        let areas: Vec<TextArea<'_>> = list
            .texts
            .iter()
            .zip(self.buffers.iter())
            .map(|(run, buffer)| TextArea {
                buffer,
                left: run.x,
                top: text_top(run, buffer, baseline),
                scale: 1.0,
                bounds: TextBounds {
                    left: run.x.floor() as i32,
                    top: run.y.floor() as i32,
                    right: (run.x + run.width).ceil() as i32,
                    bottom: (run.y + run.height).ceil() as i32,
                },
                default_color: glyph_color(run.color),
                custom_glyphs: &[],
            })
            .collect();

        self.text
            .prepare(
                &self.device,
                &self.queue,
                &mut self.fonts,
                &mut self.atlas,
                &self.viewport,
                areas,
                &mut self.swash,
            )
            .map_err(|error| RenderError::Surface(error.to_string()))?;

        let backgrounds_end = self.quads.instances.len() as u32;
        // Decorations use the same geometry on every platform.
        for run in &list.texts {
            if run.underline {
                self.quads.push_rect(
                    run.x,
                    run.y + run.height * 0.85,
                    run.width,
                    1.0,
                    run.underline_color.unwrap_or(run.color),
                    screen,
                );
            }
            if run.strikethrough {
                self.quads.push_rect(
                    run.x,
                    run.y + run.height * 0.55,
                    run.width,
                    1.0,
                    run.color,
                    screen,
                );
            }
        }
        let caret_start = self.quads.instances.len() as u32;
        if let Some(cursor) = &list.cursor {
            self.quads.push_rect(
                cursor.x,
                cursor.y,
                cursor.width,
                cursor.height,
                cursor.color,
                screen,
            );
        }
        self.quads.upload(&self.device, &self.queue);

        #[cfg(feature = "diagnostics")]
        crate::diagnostics::record(
            "text_prepare_ms",
            text_started.elapsed().as_secs_f64() * 1000.0,
        );
        #[cfg(feature = "diagnostics")]
        let acquire_started = std::time::Instant::now();
        let frame = if let Some(surface) = &self.surface {
            Some(match surface.get_current_texture() {
                wgpu::CurrentSurfaceTexture::Success(frame)
                | wgpu::CurrentSurfaceTexture::Suboptimal(frame) => frame,
                // The compositor is not asking for a frame. The layout cache
                // already holds this draw. Tell the caller it was not
                // presented, so damage stays unacknowledged.
                wgpu::CurrentSurfaceTexture::Timeout | wgpu::CurrentSurfaceTexture::Occluded => {
                    #[cfg(feature = "diagnostics")]
                    crate::diagnostics::record("skipped_surface", 1.0);
                    return Ok(false);
                }
                wgpu::CurrentSurfaceTexture::Outdated
                | wgpu::CurrentSurfaceTexture::Lost
                | wgpu::CurrentSurfaceTexture::Validation => {
                    return Err(RenderError::Surface("surface outdated or lost".into()));
                }
            })
        } else {
            None
        };
        #[cfg(feature = "diagnostics")]
        let acquire_ms = acquire_started.elapsed().as_secs_f64() * 1000.0;
        #[cfg(feature = "diagnostics")]
        crate::diagnostics::record("surface_acquire_ms", acquire_ms);
        #[cfg(feature = "diagnostics")]
        let gpu_timer = self.gpu_timers.iter().find(|timer| timer.available());
        if frame.is_none()
            && self.offscreen.as_ref().is_none_or(|texture| {
                texture.width() != self.config.width || texture.height() != self.config.height
            })
        {
            self.offscreen = Some(self.device.create_texture(&wgpu::TextureDescriptor {
                label: Some("tether-offscreen"),
                size: wgpu::Extent3d {
                    width: self.config.width,
                    height: self.config.height,
                    depth_or_array_layers: 1,
                },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: self.config.format,
                usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
                view_formats: &[],
            }));
        }
        let texture =
            frame.as_ref().map(|f| &f.texture).or(self.offscreen.as_ref()).expect("render target");
        let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
        let mut clear =
            if self.config.format.is_srgb() { linear(list.background) } else { list.background };
        // Blending produces premultiplied pixels. The clear must follow the
        // same contract: nonzero RGB at alpha zero adds a grey/color wash
        // when Core Animation composites the transparent terminal layer.
        clear.red *= clear.alpha;
        clear.green *= clear.alpha;
        clear.blue *= clear.alpha;
        let mut encoder = self.device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("tether-render"),
        });

        {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("tether-render"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &view,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color {
                            r: clear.red as f64,
                            g: clear.green as f64,
                            b: clear.blue as f64,
                            a: clear.alpha as f64,
                        }),
                        store: wgpu::StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: None,
                #[cfg(not(feature = "diagnostics"))]
                timestamp_writes: None,
                #[cfg(feature = "diagnostics")]
                timestamp_writes: gpu_timer.map(|timer| wgpu::RenderPassTimestampWrites {
                    query_set: &timer.query,
                    beginning_of_pass_write_index: Some(0),
                    end_of_pass_write_index: Some(1),
                }),
                occlusion_query_set: None,
                multiview_mask: None,
            });

            if let Some(images) = &self.images {
                images.draw(&mut pass, i32::MIN..=i32::MIN / 2 - 1);
            }
            self.quads.draw_range(&mut pass, 0..backgrounds_end);
            if let Some(images) = &self.images {
                images.draw(&mut pass, i32::MIN / 2..=-1);
            }
            self.quads.draw_range(&mut pass, backgrounds_end..caret_start);
            self.text
                .render(&self.atlas, &self.viewport, &mut pass)
                .map_err(|error| RenderError::Surface(error.to_string()))?;
            if let Some(images) = &self.images {
                images.draw(&mut pass, 0..=i32::MAX);
            }
            self.quads.draw_range(&mut pass, caret_start..self.quads.instances.len() as u32);
        }

        #[cfg(feature = "diagnostics")]
        {
            if let Some(timer) = gpu_timer {
                timer.resolve(&mut encoder, self.queue.get_timestamp_period());
            } else {
                crate::diagnostics::record("gpu_sample_missing", 1.0);
            }
            if std::env::var_os("TETHER_RENDER_CAPTURE").is_some() {
                if self.config.usage.contains(wgpu::TextureUsages::COPY_SRC) {
                    crate::diagnostics::capture(&self.device, &mut encoder, texture, &self.config);
                } else {
                    crate::diagnostics::record("capture_unsupported_surface", 1.0);
                }
            }
        }
        self.queue.submit(Some(encoder.finish()));
        #[cfg(feature = "diagnostics")]
        let present_started = std::time::Instant::now();
        if let Some(frame) = frame {
            self.queue.present(frame);
        }
        #[cfg(feature = "diagnostics")]
        {
            let present_ms = present_started.elapsed().as_secs_f64() * 1000.0;
            crate::diagnostics::record("present_call_ms", present_ms);
            crate::diagnostics::record(
                "render_cpu_work_ms",
                render_started.elapsed().as_secs_f64() * 1000.0 - acquire_ms - present_ms,
            );
        }
        Ok(true)
    }

    /// The least margin at the sides of the grid, in pixels: `Some` centres
    /// the grid across and rests it on the bottom edge, and carries its edge
    /// backgrounds to the surface's edges. A margin that is not a finite,
    /// non-negative number of pixels is none.
    pub fn set_padding(&mut self, padding: Option<f32>) {
        self.padding = padding.filter(|value| value.is_finite() && *value >= 0.0);
    }

    pub fn set_fonts(&mut self, primary: String, wide: String) {
        let primary = crate::fonts::family_name(&primary);
        let wide = crate::fonts::family_name(&wide);
        if self.font_family == primary && self.wide_font_family == wide {
            return;
        }
        self.layout.invalidate();
        self.baseline_cache = None;
        self.metrics_cache = None;
        self.font_family = primary;
        self.wide_font_family = wide;
        self.wide_face = None;
        self.buffers.clear();
        self.buffer_keys.clear();
    }

    pub fn measure(&mut self, size: f32) -> Result<FontMetrics, RenderError> {
        if self.font_generation != crate::fonts::generation() {
            (self.fonts, self.font_generation) = crate::fonts::snapshot();
            self.wide_face = None;
            self.layout.invalidate();
            self.baseline_cache = None;
            self.metrics_cache = None;
            self.buffer_keys.clear();
            self.buffers.clear();
            self.swash = SwashCache::new();
            self.atlas = TextAtlas::with_color_mode(
                &self.device,
                &self.queue,
                &Cache::new(&self.device),
                self.config.format,
                if self.config.format.is_srgb() { ColorMode::Accurate } else { ColorMode::Web },
            );
        }
        if let Some((key, metrics)) = self.metrics_cache
            && key == size.to_bits()
        {
            return Ok(metrics);
        }
        let metrics =
            measure_font(&mut self.fonts, size, &self.font_family, &self.wide_font_family)?;
        self.metrics_cache = Some((size.to_bits(), metrics));
        Ok(metrics)
    }

    /// Shapes only the runs whose text or metrics changed.
    fn sync_buffers(&mut self, runs: &[TextRun]) {
        let mut old: std::collections::HashMap<BufferKey, Vec<Buffer>> = Default::default();
        for (key, buffer) in
            std::mem::take(&mut self.buffer_keys).into_iter().zip(std::mem::take(&mut self.buffers))
        {
            old.entry(key).or_default().push(buffer);
        }
        let wide = self.wide_face.get_or_insert_with(|| {
            wide_face(&self.fonts, &self.font_family, &self.wide_font_family)
        });
        for run in runs {
            let key = BufferKey::of(run);
            let buffer = old
                .get_mut(&key)
                .and_then(Vec::pop)
                .unwrap_or_else(|| build_buffer(&mut self.fonts, run, &self.font_family, wide));
            self.buffer_keys.push(key);
            self.buffers.push(buffer);
        }
    }
}

impl Drop for TerminalRenderer {
    fn drop(&mut self) {
        if self.wait_idle().is_err() {
            tracing::warn!("GPU drain timed out while closing terminal surface");
            #[cfg(feature = "diagnostics")]
            crate::diagnostics::record("drain_error", 1.0);
        }
        #[cfg(feature = "diagnostics")]
        crate::diagnostics::flush();
    }
}

/// The parts of a run that decide how it is shaped. Position does not: the
/// same buffer is placed at a new `left`/`top` when a row only scrolls.
#[derive(PartialEq, Eq, Hash)]
struct BufferKey {
    font_size: u32,
    cell_width: u32,
    text: String,
    width: u32,
    height: u32,
    color: [u8; 4],
    bold: bool,
    italic: bool,
}
impl BufferKey {
    fn of(run: &TextRun) -> Self {
        Self {
            font_size: run.font_size.to_bits(),
            cell_width: run.cell_width.to_bits(),
            text: run.text.clone(),
            width: run.width.to_bits(),
            height: run.height.to_bits(),
            color: run.color.to_bytes(),
            bold: run.bold,
            italic: run.italic,
        }
    }
}

// Measure once per grid/font change, using the same centering as the shaper.
fn font_baseline(fonts: &mut FontSystem, size: f32, height: f32, primary: &str) -> f32 {
    let mut buffer = Buffer::new(fonts, Metrics::new(size, height));
    let attrs =
        Attrs::new().family(family(primary)).weight(requested_weight(fonts, primary, false));
    buffer.set_text("Mg", &attrs, Shaping::Advanced, None);
    buffer.shape_until_scroll(fonts, false);
    buffer.layout_runs().next().map_or(size, |line| line.line_y)
}

fn text_top(run: &TextRun, buffer: &Buffer, baseline: f32) -> f32 {
    run.y + baseline - buffer.layout_runs().next().map_or(baseline, |line| line.line_y)
}

/// One run shaped into a buffer, spaced to the grid. `wide` is the family
/// double-width runs are drawn in ([`wide_face`]).
fn build_buffer(fonts: &mut FontSystem, run: &TextRun, primary: &str, wide: &str) -> Buffer {
    // Draw at exactly the size used to measure the cell grid.
    let font_size = run.font_size;
    let metrics = Metrics::new(font_size, run.height);
    let mut buffer = Buffer::new(fonts, metrics);
    let characters = run.text.graphemes(true).count().max(1) as f32;
    let pitch = run.width / characters;
    // cosmic-text 0.19 stores this as an em width: layout divides it by the
    // font size and snaps each glyph's pixel advance to that quotient.
    // Passing the pixel pitch snaps to `pitch / font_size` (a fraction of a
    // pixel). A prompt of twenty characters then ends two cells short of the
    // cursor, which is drawn on the cell grid. Multiplying back by the font
    // size makes the snap grid one column.
    buffer.set_monospace_width(Some(pitch * font_size));
    // A tab in a cell is one column: the cursor jump already left blank
    // cells after it. cosmic-text's default stop is eight columns, so the
    // glyph after a tab lands past the run and the clip drops it. tmux
    // moves with tabs, and that is the line that comes out in pieces.
    buffer.set_tab_width(1);

    let chosen = if pitch > run.cell_width * 1.5 && !wide.is_empty() { wide } else { primary };
    let mut attrs = Attrs::new()
        .family(family(chosen))
        .weight(requested_weight(fonts, chosen, run.bold))
        .color(glyph_color(run.color));
    if run.italic {
        attrs = attrs.style(Style::Italic);
    }

    buffer.set_text(&run.text, &attrs, Shaping::Advanced, None);
    buffer.shape_until_scroll(fonts, false);
    buffer
}

#[cfg(test)]
fn glyph_xs(text: &str, pitch: f32, height: f32) -> Vec<f32> {
    let (mut fonts, _) = crate::fonts::snapshot();
    let run = TextRun {
        font_size: height / 1.2,
        cell_width: pitch,
        x: 0.0,
        y: 0.0,
        width: pitch * text.chars().count() as f32,
        height,
        text: text.to_owned(),
        color: Rgba::new(1.0, 1.0, 1.0, 1.0),
        bold: false,
        italic: false,
        underline: false,
        underline_color: None,
        strikethrough: false,
    };
    let buffer = build_buffer(&mut fonts, &run, "", "");
    let mut xs = Vec::new();
    for layout in buffer.layout_runs() {
        for glyph in layout.glyphs {
            xs.push(glyph.x);
        }
    }
    xs
}

#[test]
fn unique_face_id_keeps_its_own_weight_when_the_run_is_bold() {
    let language = fontdb::Language::English_UnitedStates;
    let face = |families: Vec<&str>, postscript: &str, weight: fontdb::Weight| fontdb::FaceInfo {
        id: fontdb::ID::dummy(),
        source: fontdb::Source::Binary(std::sync::Arc::new(Vec::<u8>::new())),
        index: 0,
        families: families.into_iter().map(|name| (name.to_owned(), language)).collect(),
        post_script_name: postscript.to_owned(),
        style: fontdb::Style::Normal,
        weight,
        stretch: fontdb::Stretch::Normal,
        monospaced: true,
    };
    let mut db = fontdb::Database::new();
    db.push_face_info(face(
        vec!["Menlo", "Menlo-Regular"],
        "Menlo-Regular",
        fontdb::Weight::NORMAL,
    ));
    db.push_face_info(face(vec!["Menlo", "Menlo-Bold"], "Menlo-Bold", fontdb::Weight::BOLD));
    let fonts = FontSystem::new_with_locale_and_db("en-US".into(), db);
    assert_eq!(requested_weight(&fonts, "Menlo-Regular", true), Weight::NORMAL);
    assert_eq!(requested_weight(&fonts, "Menlo-Bold", false), Weight::BOLD);
    assert_eq!(requested_weight(&fonts, "Menlo", true), Weight::BOLD);
    assert_eq!(requested_weight(&fonts, "Menlo", false), Weight::NORMAL);
    assert_eq!(requested_weight(&fonts, "", true), Weight::BOLD);
}

#[test]
fn a_missing_face_is_not_sized_from_a_fallback() {
    let (mut fonts, _) = crate::fonts::snapshot();
    let error = measure_font(&mut fonts, 13.0, "Tether Missing Face", "").unwrap_err();
    assert!(matches!(error, RenderError::Font(_)), "{error}");
}

#[test]
fn a_tab_stays_in_its_own_cell() {
    let height = 13.0 * 1.2;
    let pitch = 8.0;
    // The spaces are the columns the cursor jumped. The tab must not jump
    // again, or TEXT is drawn past the end of the run and clipped.
    let text = "S1\t     TEXT";
    let xs = glyph_xs(text, pitch, height);
    assert_eq!(xs.len(), text.chars().count(), "xs {xs:?}");
    for (i, x) in xs.iter().enumerate() {
        let expect = i as f32 * pitch;
        assert!((x - expect).abs() < 0.51, "glyph {i} at {x} expected {expect}");
    }
}

#[test]
fn shaped_glyphs_stay_on_the_cell_pitch() {
    let height = 13.0 * 1.2;
    let pitch = 8.0;
    let xs = glyph_xs("PS C:\\Users\\Roy> hello", pitch, height);
    for (i, x) in xs.iter().enumerate() {
        let expect = i as f32 * pitch;
        assert!((x - expect).abs() < 0.51, "glyph {i} at {x} expected {expect}");
    }
    let wide = glyph_xs("你好", pitch * 2.0, height);
    assert_eq!(wide.len(), 2, "wide xs {wide:?}");
    for (i, x) in wide.iter().enumerate() {
        let expect = i as f32 * pitch * 2.0;
        assert!((x - expect).abs() < 0.51, "wide glyph {i} at {x} expected {expect}");
    }
}

#[test]
#[cfg(windows)]
fn mixed_font_fragments_share_the_row_baseline() {
    let mut fonts = FontSystem::new();
    for size in [13.0, 19.5, 26.0, 32.0] {
        let measured =
            measure_font(&mut fonts, size, "Consolas", "Microsoft YaHei UI").expect("measure font");
        let baseline = font_baseline(&mut fonts, size, measured.line_height, "Consolas");
        for (text, columns) in [("A", 1.0), ("中文", 2.0), ("，", 2.0), ("É", 1.0), ("汉", 2.0)]
        {
            for (bold, italic) in [(false, false), (true, false), (false, true)] {
                let run = TextRun {
                    font_size: size,
                    cell_width: measured.cell_width,
                    x: 0.0,
                    y: 37.0,
                    width: text.graphemes(true).count() as f32 * columns * measured.cell_width,
                    height: measured.line_height,
                    text: text.into(),
                    color: Rgba::new(0.0, 0.0, 0.0, 1.0),
                    bold,
                    italic,
                    underline: false,
                    underline_color: None,
                    strikethrough: false,
                };
                let buffer = build_buffer(&mut fonts, &run, "Consolas", "Microsoft YaHei UI");
                let line = buffer.layout_runs().next().expect("shaped fragment");
                let actual = text_top(&run, &buffer, baseline) + line.line_y;
                assert!((actual - (run.y + baseline)).abs() < 0.001, "{text} at {size}: {actual}");
                for glyph in line.glyphs {
                    assert_eq!(glyph.font_size, size, "{text} must retain its size");
                }
            }
        }
    }
}

#[cfg(all(test, target_os = "macos"))]
fn wide_run(text: &str, bold: bool) -> TextRun {
    TextRun {
        font_size: 26.0,
        cell_width: 15.65,
        x: 0.0,
        y: 0.0,
        width: 31.3 * text.chars().count() as f32,
        height: 31.2,
        text: text.into(),
        color: Rgba::new(1.0, 1.0, 1.0, 1.0),
        bold,
        italic: false,
        underline: false,
        underline_color: None,
        strikethrough: false,
    }
}

/// With no font chosen, a line of Chinese was drawn character by character in
/// whichever monospaced face had each one: BIZ UDGothic, and Songti for the
/// simplified forms it lacks.
#[test]
#[cfg(target_os = "macos")]
fn chinese_is_one_face_at_one_size_whatever_the_primary() {
    let (mut fonts, _) = crate::fonts::snapshot();
    for primary in ["", "Menlo", "Menlo-Regular"] {
        let wide = wide_face(&fonts, primary, "");
        for bold in [false, true] {
            let run = wide_run("审稿人如果想控制玻璃化对输运的影响，。「」", bold);
            let buffer = build_buffer(&mut fonts, &run, primary, &wide);
            let line = buffer.layout_runs().next().expect("shaped line");
            for glyph in line.glyphs {
                assert!(
                    face_matches(&fonts, glyph.font_id, &wide),
                    "{primary:?} bold {bold}: {:?} is not in {wide}",
                    &line.text[glyph.start..glyph.end]
                );
                assert_eq!(glyph.font_id, line.glyphs[0].font_id, "one weight");
                assert_eq!(glyph.font_size, run.font_size);
            }
        }
    }
}

/// A Latin face with no wide one chosen is still measured, and drawn with the
/// platform's wide family.
#[test]
#[cfg(target_os = "macos")]
fn a_latin_face_is_measured_beside_the_platforms_wide_one() {
    let (mut fonts, _) = crate::fonts::snapshot();
    let chosen = measure_font(&mut fonts, 13.0, "Courier New", "").expect("measured");
    assert!(chosen.cell_width > 0.0);
    assert_eq!(wide_face(&fonts, "Courier New", "Songti SC"), "Songti SC");
}
