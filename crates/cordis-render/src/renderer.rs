//! The GPU half: a draw list into a `wgpu` pass, glyphs through `glyphon`.
//!
//! `wgpu`, `glyphon` and `cosmic-text` types stop here (spec §8). Callers
//! hand in a [`DrawList`](crate::draw::DrawList) and get pixels; nothing
//! above this module knows what a texture atlas is.
//!
//! Grid alignment is not left to the shaper. A terminal is a grid, and each
//! glyph is placed on the cell it belongs to ([`crate::shaping`]).

use glyphon::{
    Attrs, Buffer, Cache, ColorMode, FontSystem, Metrics, Resolution, Shaping, TextAtlas, Viewport,
};

use crate::draw::{DrawList, Rgba};
use crate::fonts::{covers, face_id};
use crate::metrics::FontMetrics;
use crate::shaping::{
    WIDE_SAMPLE, default_wide_face, face_matches, family, requested_weight, wide_face,
};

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
    #[cfg(windows)]
    #[error("the terminal drawing surface was lost: {0}")]
    SurfaceLost(String),
    #[error("font: {0}")]
    Font(String),
}

/// Font measurements taken from a real face.
///
/// `cosmic-text` shapes; we ask it how far one narrow and one wide character
/// advance at `size`, and read the primary face's ascent, descent, line gap,
/// underline and strike, which is what [`FontMetrics`] needs. A caller that
/// already knows the numbers can use [`FontMetrics::from_advances`] and skip
/// this entirely.
pub(crate) fn measure_font(
    fonts: &mut FontSystem,
    size: f32,
    primary: &str,
    wide_family: &str,
) -> Result<FontMetrics, RenderError> {
    let metrics = Metrics::new(size, size * 1.2);

    let measure = |fonts: &mut FontSystem,
                   text: &str,
                   name: &str|
     -> Result<(f32, glyphon::fontdb::ID), RenderError> {
        if !name.is_empty() && face_id(fonts.db(), name).is_none() {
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
        let Some(glyph) = run.glyphs.first() else {
            return Err(RenderError::Font(format!("font '{name}' produced no glyphs")));
        };
        Ok((run.line_w, glyph.font_id))
    };

    let (narrow, face) = measure(fonts, "M", primary)?;
    // The chosen face can be emoji-only. Use an installed CJK face for this
    // measurement and keep the chosen face for shaping the actual text.
    let wide_name = if wide_family.is_empty() {
        default_wide_face(fonts, primary)
    } else if face_id(fonts.db(), wide_family).is_none() {
        return Err(RenderError::Font(format!("font '{wide_family}' is not installed")));
    } else if covers(fonts.db(), wide_family, WIDE_SAMPLE) {
        Some(wide_family)
    } else {
        default_wide_face(fonts, primary)
    };
    let wide = match wide_name {
        Some(name) => measure(fonts, &WIDE_SAMPLE.to_string(), name)?.0,
        None => narrow * 2.0,
    };
    let vertical = fonts.db().with_face_data(face, |data, index| {
        let font = ttf_parser::Face::parse(data, index).ok()?;
        let scale = size / f32::from(font.units_per_em());
        let pixels = |units: i16| f32::from(units) * scale;
        let line = |metrics: Option<ttf_parser::LineMetrics>| {
            metrics
                .filter(|line| line.thickness > 0)
                .map(|line| (-pixels(line.position), pixels(line.thickness)))
        };
        let extent = (pixels(font.ascender()), -pixels(font.descender()), pixels(font.line_gap()));
        Some((extent, line(font.underline_metrics()), line(font.strikeout_metrics())))
    });
    Ok(match vertical.flatten() {
        Some((extent, underline, strike)) if extent.0 + extent.1 > 0.0 => {
            FontMetrics::from_face(size, (narrow, wide), extent, underline, strike)
        }
        _ => FontMetrics::from_advances(size, narrow, wide, size * 1.2),
    })
}

/// A solid-colour quad pipeline for cell backgrounds and the caret.
///
/// Not a 2D scene renderer — just the two rectangles a terminal needs under
/// its glyphs. Anything richer would be the layer §22 forbids.
struct QuadPipeline {
    pipeline: wgpu::RenderPipeline,
    #[cfg(windows)]
    fade_pipeline: wgpu::RenderPipeline,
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
            label: Some("cordis-render quads"),
            source: wgpu::ShaderSource::Wgsl(QUAD_SHADER.into()),
        });
        let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("cordis-render quads"),
            bind_group_layouts: &[],
            immediate_size: 0,
        });
        let create_pipeline = |label, blend| {
            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some(label),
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
                        blend: Some(blend),
                        write_mask: wgpu::ColorWrites::ALL,
                    })],
                }),
                primitive: wgpu::PrimitiveState::default(),
                depth_stencil: None,
                multisample: wgpu::MultisampleState::default(),
                multiview_mask: None,
                cache: None,
            })
        };
        let pipeline = create_pipeline("cordis-render quads", wgpu::BlendState::ALPHA_BLENDING);
        #[cfg(windows)]
        let fade_pipeline = {
            // The target holds premultiplied pixels. Scale color and alpha
            // together to fade the contents over the host's glass backdrop.
            let fade = wgpu::BlendComponent {
                src_factor: wgpu::BlendFactor::Zero,
                dst_factor: wgpu::BlendFactor::OneMinusSrcAlpha,
                operation: wgpu::BlendOperation::Add,
            };
            create_pipeline(
                "cordis-render glass fade",
                wgpu::BlendState { color: fade, alpha: fade },
            )
        };

        let capacity = 64 * 6;
        let vertices = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("cordis-render quads"),
            size: (capacity * std::mem::size_of::<QuadVertex>()) as u64,
            usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });

        Self {
            pipeline,
            #[cfg(windows)]
            fade_pipeline,
            vertices,
            capacity,
            instances: Vec::new(),
            srgb: format.is_srgb(),
        }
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
                label: Some("cordis-render quads"),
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
        self.draw_with(pass, range, &self.pipeline);
    }

    fn draw_with<'pass>(
        &'pass self,
        pass: &mut wgpu::RenderPass<'pass>,
        range: std::ops::Range<u32>,
        pipeline: &'pass wgpu::RenderPipeline,
    ) {
        if range.is_empty() {
            return;
        }
        pass.set_pipeline(pipeline);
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
    #[cfg(windows)]
    reconfigured_after_outdated: bool,
    offscreen: Option<wgpu::Texture>,
    readback: Option<wgpu::Buffer>,
    layout: crate::layout::LayoutCache,
    font_generation: u64,
    config: wgpu::SurfaceConfiguration,
    /// Shared with every renderer in the process ([`crate::fonts::Shaper`]).
    shaper: crate::fonts::Shaper,
    atlas: TextAtlas,
    /// Each row's shaped runs and prepared glyphs ([`crate::text_rows`]).
    text: crate::text_rows::TextRows,
    viewport: Viewport,
    quads: QuadPipeline,
    images: Option<crate::images::Images>,
    font_family: String,
    wide_font_family: String,
    /// [`wide_face`] of the two, until either or the catalogue changes.
    wide_face: Option<String>,
    size: SurfaceSize,
    metrics_cache: Option<(u32, FontMetrics)>,
    /// The least margin round the grid, in pixels. `Some` centres the grid
    /// and carries its edge backgrounds out to the surface's edges; `None`
    /// draws it at the corner, for a consumer that lays out its own margin.
    padding: Option<f32>,
    /// Laid over each frame drawn ([`DrawList::veil`]).
    veil: f32,
    device_error: std::sync::Arc<std::sync::Mutex<Option<String>>>,
}

impl TerminalRenderer {
    /// Creates a renderer for a window the caller already owns.
    ///
    /// This lower-level Rust entry point accepts a wgpu surface target; a host
    /// that holds a native layer or window uses the attachment methods instead.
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
                label: Some("cordis-render"),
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
        let usage = if std::env::var_os("CORDIS_RENDER_CAPTURE").is_some()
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
                    // DXGI composition accepts premultiplied pixels, which
                    // is what the draw pass produces.
                    if adapter.get_info().backend == wgpu::Backend::Dx12
                        && c.alpha_modes.contains(&wgpu::CompositeAlphaMode::PreMultiplied)
                    {
                        return Some(wgpu::CompositeAlphaMode::PreMultiplied);
                    }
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
            let validation = device.push_error_scope(wgpu::ErrorFilter::Validation);
            surface.configure(&device, &config);
            if let Some(error) = validation.pop().await {
                return Err(RenderError::Surface(error.to_string()));
            }
            if let Some(error) = device_error.lock().expect("device error").as_ref() {
                return Err(RenderError::Surface(error.clone()));
            }
        }

        let cache = Cache::new(&device);
        // Store premultiplied sRGB bytes, matching native UI compositors.
        // Encoding a linear blend into an sRGB attachment raises RGB without
        // raising alpha, producing bright/color fringes on transparent text.
        let atlas = TextAtlas::with_color_mode(
            &device,
            &queue,
            &cache,
            format,
            if format.is_srgb() { ColorMode::Accurate } else { ColorMode::Web },
        );
        let viewport = Viewport::new(&device, &cache);
        let quads = QuadPipeline::new(&device, format);

        let (shaper, font_generation) = crate::fonts::shared();
        Ok(Self {
            #[cfg(feature = "diagnostics")]
            gpu_timers: (0..4).filter_map(|_| crate::diagnostics::GpuTimer::new(&device)).collect(),
            device,
            queue,
            surface,
            #[cfg(windows)]
            reconfigured_after_outdated: false,
            config,
            shaper,
            font_generation,
            layout: Default::default(),
            offscreen: None,
            readback: None,
            font_family: String::new(),
            wide_font_family: String::new(),
            wide_face: None,
            metrics_cache: None,
            padding: None,
            veil: 0.0,
            device_error,
            atlas,
            text: Default::default(),
            viewport,
            quads,
            images: None,
            size,
        })
    }

    pub fn size(&self) -> SurfaceSize {
        self.size
    }

    fn presentation_error(&self, error: String) -> RenderError {
        #[cfg(windows)]
        if self.surface.is_some() {
            return RenderError::SurfaceLost(error);
        }
        RenderError::Surface(error)
    }

    /// Explicit GPU completion for tests and opt-in frame capture.
    pub fn wait_idle(&self) -> Result<(), RenderError> {
        self.device
            .poll(wgpu::PollType::Wait {
                submission_index: None,
                timeout: Some(std::time::Duration::from_secs(5)),
            })
            .map(|_| ())
            .map_err(|error| RenderError::Surface(error.to_string()))
    }

    /// Read the last offscreen frame as tightly packed RGBA8 for pixel tests.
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
        let size = SurfaceSize { width: size.width.max(1), height: size.height.max(1) };
        self.size = size;
        if self.config.width == size.width && self.config.height == size.height {
            return;
        }
        self.config.width = size.width;
        self.config.height = size.height;
        self.layout.invalidate();
        #[cfg(windows)]
        {
            self.reconfigured_after_outdated = false;
        }
        if let Some(surface) = &self.surface {
            surface.configure(&self.device, &self.config);
        }
    }

    /// Common frame entry point for every native host.
    ///
    /// Geometry, overlays, shaping and submission belong to the renderer, not
    /// its host. Font size and surface dimensions are physical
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
        let opaque;
        let palette = if self.surface.is_some()
            && self.config.alpha_mode == wgpu::CompositeAlphaMode::Opaque
        {
            opaque = crate::Palette {
                background: palette.background.with_alpha(1.0),
                cell_background_opacity: 1.0,
                ..*palette
            };
            &opaque
        } else {
            palette
        };
        let metrics = self.measure(font_size)?;
        let placement = self.padding.map(|inset| crate::Placement {
            inset,
            width: self.config.width as f32,
            height: self.config.height as f32,
        });
        let (mut list, bands) =
            self.layout.prepare_placed(frame, &metrics, palette, overlay, dirty, placement);
        list.veil = self.veil;
        #[cfg(feature = "diagnostics")]
        crate::diagnostics::record(
            "metrics_layout_ms",
            layout_started.elapsed().as_secs_f64() * 1000.0,
        );
        self.draw(&list, Some(&bands))
    }

    /// Draws one prepared frame.
    ///
    /// Background quads first, glyphs over them, the caret last — the same
    /// paint order [`crate::layout::prepare`] emits.
    /// `Ok(false)` is a skipped acquire (timeout or occlusion), not a presented
    /// frame. An offscreen target has no swapchain and returns `Ok(true)`.
    pub fn render(&mut self, list: &DrawList) -> Result<bool, RenderError> {
        self.draw(list, None)
    }

    /// [`Self::render`], told which rows' texts changed since the last
    /// frame: the others keep their glyphs. `None` prepares every text.
    fn draw(
        &mut self,
        list: &DrawList,
        bands: Option<&[crate::layout::TextBand]>,
    ) -> Result<bool, RenderError> {
        if let Some(error) = self.device_error.lock().expect("device error").as_ref() {
            return Err(self.presentation_error(error.clone()));
        }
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
        // A block is the cell's background while the caret is on it: under
        // the glyph, which the layout draws again in a colour that reads.
        let block = list.cursor.filter(|cursor| cursor.shape == crate::frame::Caret::Block);
        if let Some(cursor) = &block {
            self.quads.push_rect(
                cursor.x,
                cursor.y,
                cursor.width,
                cursor.height,
                cursor.color,
                screen,
            );
        }

        // Glyphs. Each run is one or more buffers placed by `left`/`top`;
        // a row that did not change keeps its buffers and its vertices. The
        // shared shaper is held only until the glyphs are in the atlas,
        // never across the acquire.
        let shaper = self.shaper.clone();
        let mut held = shaper.lock();
        let shaping = &mut *held;
        let wide = self.wide_face.get_or_insert_with(|| {
            wide_face(&shaping.fonts, &self.font_family, &self.wide_font_family)
        });
        let faces = crate::text_rows::Faces { primary: &self.font_family, wide };
        let mut gpu = crate::text_rows::Gpu {
            device: &self.device,
            queue: &self.queue,
            atlas: &mut self.atlas,
            viewport: &self.viewport,
        };
        self.text
            .prepare(&mut gpu, shaping, &list.texts, bands, &faces)
            .map_err(|error| RenderError::Surface(error.to_string()))?;
        drop(held);

        let backgrounds_end = self.quads.instances.len() as u32;
        // Figures are text drawn as rects: over the selection, with the glyphs.
        for figure in &list.figures {
            self.quads.push_rect(
                figure.x,
                figure.y,
                figure.width,
                figure.height,
                figure.color,
                screen,
            );
        }
        let caret_start = self.quads.instances.len() as u32;
        if let Some(cursor) = list.cursor.as_ref().filter(|_| block.is_none()) {
            self.quads.push_rect(
                cursor.x,
                cursor.y,
                cursor.width,
                cursor.height,
                cursor.color,
                screen,
            );
        }
        // A Windows glass page already lives behind the entire terminal.
        // Fade the completed contents so empty cells keep that same backdrop.
        let fade_on_glass = cfg!(windows) && list.background.alpha == 0.0 && list.veil > 0.0;
        let veil_start = self.quads.instances.len() as u32;
        // Over everything, the caret included: the page, partly, or a fade.
        if list.veil > 0.0 {
            let veil = list.background.with_alpha(list.veil.min(1.0));
            self.quads.push_rect(0.0, 0.0, screen.0, screen.1, veil, screen);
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
                | wgpu::CurrentSurfaceTexture::Suboptimal(frame) => {
                    #[cfg(windows)]
                    {
                        self.reconfigured_after_outdated = false;
                    }
                    frame
                }
                // The compositor is not asking for a frame. The layout cache
                // already holds this draw. Tell the caller it was not
                // presented, so damage stays unacknowledged.
                wgpu::CurrentSurfaceTexture::Timeout | wgpu::CurrentSurfaceTexture::Occluded => {
                    #[cfg(feature = "diagnostics")]
                    crate::diagnostics::record("skipped_surface", 1.0);
                    return Ok(false);
                }
                #[cfg(windows)]
                wgpu::CurrentSurfaceTexture::Outdated if !self.reconfigured_after_outdated => {
                    // This surface can still be used. Retry on the next draw,
                    // with a new swapchain but the same device and glyph atlas.
                    self.reconfigured_after_outdated = true;
                    surface.configure(&self.device, &self.config);
                    return Ok(false);
                }
                #[cfg(windows)]
                wgpu::CurrentSurfaceTexture::Validation => {
                    let error = self
                        .device_error
                        .lock()
                        .expect("device error")
                        .clone()
                        .unwrap_or_else(|| "could not acquire a frame".into());
                    return Err(self.presentation_error(error));
                }
                wgpu::CurrentSurfaceTexture::Outdated | wgpu::CurrentSurfaceTexture::Lost => {
                    return Err(self.presentation_error("surface outdated or lost".into()));
                }
                #[cfg(not(windows))]
                wgpu::CurrentSurfaceTexture::Validation => {
                    return Err(self.presentation_error("surface outdated or lost".into()));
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
                label: Some("cordis-offscreen"),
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
        // when the platform composites the transparent terminal layer.
        clear.red *= clear.alpha;
        clear.green *= clear.alpha;
        clear.blue *= clear.alpha;
        let mut encoder = self.device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("cordis-render"),
        });

        {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("cordis-render"),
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
            let end = self.quads.instances.len() as u32;
            let paint_end = if fade_on_glass { veil_start } else { end };
            self.quads.draw_range(&mut pass, caret_start..paint_end);
            #[cfg(windows)]
            if fade_on_glass {
                self.quads.draw_with(&mut pass, veil_start..end, &self.quads.fade_pipeline);
            }
        }

        #[cfg(feature = "diagnostics")]
        let capture_pending = {
            if let Some(timer) = gpu_timer {
                timer.resolve(&mut encoder, self.queue.get_timestamp_period());
            } else {
                crate::diagnostics::record("gpu_sample_missing", 1.0);
            }
            if self.config.usage.contains(wgpu::TextureUsages::COPY_SRC) {
                crate::diagnostics::capture(&self.device, &mut encoder, texture, &self.config)
            } else {
                if std::env::var_os("CORDIS_RENDER_CAPTURE").is_some() {
                    crate::diagnostics::record("capture_unsupported_surface", 1.0);
                }
                false
            }
        };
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
            // An idle terminal may submit no further frame to poll the readback.
            if capture_pending && self.wait_idle().is_err() {
                crate::diagnostics::record("capture_wait_error", 1.0);
            }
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

    /// How much of the page lies over each frame from now on: 0 for none.
    /// A value that is not a number between 0 and 1 is none.
    pub fn set_veil(&mut self, veil: f32) {
        self.veil = if (0.0..=1.0).contains(&veil) { veil } else { 0.0 };
    }

    pub fn set_fonts(&mut self, primary: String, wide: String) {
        let primary = crate::fonts::family_name(&primary);
        let wide = crate::fonts::family_name(&wide);
        if self.font_family == primary && self.wide_font_family == wide {
            return;
        }
        self.layout.invalidate();
        self.metrics_cache = None;
        self.font_family = primary;
        self.wide_font_family = wide;
        self.wide_face = None;
        self.text.forget();
    }

    pub fn measure(&mut self, size: f32) -> Result<FontMetrics, RenderError> {
        if self.font_generation != crate::fonts::generation() {
            (self.shaper, self.font_generation) = crate::fonts::shared();
            self.wide_face = None;
            self.layout.invalidate();
            self.metrics_cache = None;
            // The rows' glyphs were prepared in the atlas this replaces.
            self.text.forget();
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
        let metrics = measure_font(
            &mut self.shaper.lock().fonts,
            size,
            &self.font_family,
            &self.wide_font_family,
        )?;
        self.metrics_cache = Some((size.to_bits(), metrics));
        Ok(metrics)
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_missing_face_is_not_sized_from_a_fallback() {
        let mut fonts = crate::fonts::snapshot();
        let error = measure_font(&mut fonts, 13.0, "Cordis Missing Face", "").unwrap_err();
        assert!(matches!(error, RenderError::Font(_)), "{error}");
        let error = measure_font(&mut fonts, 13.0, "", "Cordis Missing Face").unwrap_err();
        assert!(matches!(error, RenderError::Font(_)), "{error}");
    }

    /// The row is the primary face's ascent, descent and gap in whole
    /// pixels, and its baseline, underline and strike lie inside it.
    #[test]
    fn a_row_is_the_face_s_own_height_in_whole_pixels() {
        let mut fonts = crate::fonts::snapshot();
        for size in [13.0, 19.5, 26.0, 31.0] {
            let metrics = measure_font(&mut fonts, size, "", "").expect("measured");
            assert_eq!(metrics.line_height, metrics.line_height.round(), "at {size}");
            assert!(metrics.line_height >= size, "a row holds an em at {size}");
            assert!(metrics.line_height <= size * 1.5, "and not much more at {size}");
            let lines = metrics.lines();
            assert_eq!(lines.baseline, lines.baseline.round());
            assert!(lines.baseline > size * 0.5 && lines.baseline < metrics.line_height);
            assert!(lines.underline >= lines.baseline, "the underline under the baseline");
            assert!(lines.underline + lines.underline_thickness <= metrics.line_height);
            assert!(lines.strike < lines.baseline, "the strike above it");
        }
    }

    /// A Latin face with no wide one chosen is still measured, and drawn
    /// with the platform's wide family.
    #[test]
    #[cfg(target_os = "macos")]
    fn a_latin_face_is_measured_beside_the_platforms_wide_one() {
        let mut fonts = crate::fonts::snapshot();
        let chosen = measure_font(&mut fonts, 13.0, "Courier New", "").expect("measured");
        assert!(chosen.cell_width > 0.0);
        assert_eq!(wide_face(&fonts, "Courier New", "Songti SC"), "Songti SC");
    }

    #[test]
    #[cfg(windows)]
    fn a_windows_emoji_face_keeps_the_grid_measurable() {
        let mut fonts = crate::fonts::snapshot();
        let emoji = "Segoe UI Emoji";
        assert!(!covers(fonts.db(), emoji, WIDE_SAMPLE));
        let defaults = measure_font(&mut fonts, 19.5, "", "").unwrap();
        let metrics = measure_font(&mut fonts, 19.5, "", emoji).unwrap();
        assert_eq!(defaults, metrics);
        assert_eq!(wide_face(&fonts, "", emoji), emoji);
    }
}
