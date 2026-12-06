//! Upload and composite the visible terminal images.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use wgpu::util::{DeviceExt, TextureDataOrder};

use crate::ImageQuad;

type TextureKey = (usize, [u32; 2]);

struct Texture {
    _pixels: Arc<[u8]>,
    binding: wgpu::BindGroup,
}

pub(crate) struct Images {
    pipeline: wgpu::RenderPipeline,
    layout: wgpu::BindGroupLayout,
    sampler: wgpu::Sampler,
    format: wgpu::TextureFormat,
    textures: HashMap<TextureKey, Texture>,
    vertices: Option<wgpu::Buffer>,
    draws: Vec<(i32, TextureKey)>,
}

#[repr(C)]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
struct Vertex {
    position: [f32; 2],
    uv: [f32; 2],
}

const SHADER: &str = r#"
struct VertexOut {
    @builtin(position) clip: vec4<f32>,
    @location(0) uv: vec2<f32>,
}

@group(0) @binding(0) var image: texture_2d<f32>;
@group(0) @binding(1) var image_sampler: sampler;

@vertex
fn vs_main(@location(0) position: vec2<f32>, @location(1) uv: vec2<f32>) -> VertexOut {
    return VertexOut(vec4<f32>(position, 0.0, 1.0), uv);
}

@fragment
fn fs_main(input: VertexOut) -> @location(0) vec4<f32> {
    return textureSample(image, image_sampler, input.uv);
}
"#;

impl Images {
    pub(crate) fn new(device: &wgpu::Device, target: wgpu::TextureFormat) -> Self {
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("terminal images"),
            source: wgpu::ShaderSource::Wgsl(SHADER.into()),
        });
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("terminal image texture"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 1,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
            ],
        });
        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("terminal images"),
            bind_group_layouts: &[Some(&layout)],
            immediate_size: 0,
        });
        let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("terminal images"),
            layout: Some(&pipeline_layout),
            vertex: wgpu::VertexState {
                module: &shader,
                entry_point: Some("vs_main"),
                compilation_options: Default::default(),
                buffers: &[Some(wgpu::VertexBufferLayout {
                    array_stride: std::mem::size_of::<Vertex>() as u64,
                    step_mode: wgpu::VertexStepMode::Vertex,
                    attributes: &wgpu::vertex_attr_array![0 => Float32x2, 1 => Float32x2],
                })],
            },
            fragment: Some(wgpu::FragmentState {
                module: &shader,
                entry_point: Some("fs_main"),
                compilation_options: Default::default(),
                targets: &[Some(wgpu::ColorTargetState {
                    format: target,
                    blend: Some(wgpu::BlendState::ALPHA_BLENDING),
                    write_mask: wgpu::ColorWrites::ALL,
                })],
            }),
            primitive: Default::default(),
            depth_stencil: None,
            multisample: Default::default(),
            multiview_mask: None,
            cache: None,
        });
        let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            ..Default::default()
        });
        let format = if target.is_srgb() {
            wgpu::TextureFormat::Rgba8UnormSrgb
        } else {
            wgpu::TextureFormat::Rgba8Unorm
        };
        Self {
            pipeline,
            layout,
            sampler,
            format,
            textures: HashMap::new(),
            vertices: None,
            draws: Vec::new(),
        }
    }

    pub(crate) fn prepare(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        images: &[ImageQuad],
        screen: (f32, f32),
    ) {
        self.draws.clear();
        let mut vertices = Vec::new();
        let mut visible = HashSet::new();
        let limit = device.limits().max_texture_dimension_2d;
        let mut images: Vec<_> = images.iter().collect();
        images.sort_by_key(|image| image.z);
        for image in images {
            let [width, height] = image.pixel_size;
            if width == 0
                || height == 0
                || width > limit
                || height > limit
                || u64::from(width) * u64::from(height) * 4 != image.rgba.len() as u64
            {
                continue;
            }
            // The cache owns a reference, so the pointer cannot be recycled
            // while a texture using it exists.
            let key = (image.rgba.as_ptr() as usize, image.pixel_size);
            visible.insert(key);
            self.textures.entry(key).or_insert_with(|| {
                let texture = device.create_texture_with_data(
                    queue,
                    &wgpu::TextureDescriptor {
                        label: Some("terminal image"),
                        size: wgpu::Extent3d { width, height, depth_or_array_layers: 1 },
                        mip_level_count: 1,
                        sample_count: 1,
                        dimension: wgpu::TextureDimension::D2,
                        format: self.format,
                        usage: wgpu::TextureUsages::TEXTURE_BINDING,
                        view_formats: &[],
                    },
                    TextureDataOrder::LayerMajor,
                    &image.rgba,
                );
                let view = texture.create_view(&Default::default());
                let binding = device.create_bind_group(&wgpu::BindGroupDescriptor {
                    label: Some("terminal image"),
                    layout: &self.layout,
                    entries: &[
                        wgpu::BindGroupEntry {
                            binding: 0,
                            resource: wgpu::BindingResource::TextureView(&view),
                        },
                        wgpu::BindGroupEntry {
                            binding: 1,
                            resource: wgpu::BindingResource::Sampler(&self.sampler),
                        },
                    ],
                });
                Texture { _pixels: image.rgba.clone(), binding }
            });
            self.draws.push((image.z, key));
            let [left, top, right, bottom] = image.bounds;
            let [u0, v0, u1, v1] = image.uv;
            let x = |pixel: f32| pixel * 2.0 / screen.0 - 1.0;
            let y = |pixel: f32| 1.0 - pixel * 2.0 / screen.1;
            let top_left = Vertex { position: [x(left), y(top)], uv: [u0, v0] };
            let top_right = Vertex { position: [x(right), y(top)], uv: [u1, v0] };
            let bottom_left = Vertex { position: [x(left), y(bottom)], uv: [u0, v1] };
            let bottom_right = Vertex { position: [x(right), y(bottom)], uv: [u1, v1] };
            vertices.extend([
                top_left,
                top_right,
                bottom_left,
                top_right,
                bottom_right,
                bottom_left,
            ]);
        }
        self.textures.retain(|key, _| visible.contains(key));
        self.vertices = (!vertices.is_empty()).then(|| {
            device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: Some("terminal image vertices"),
                contents: bytemuck::cast_slice(&vertices),
                usage: wgpu::BufferUsages::VERTEX,
            })
        });
    }

    pub(crate) fn draw(
        &self,
        pass: &mut wgpu::RenderPass<'_>,
        layer: std::ops::RangeInclusive<i32>,
    ) {
        let Some(vertices) = &self.vertices else { return };
        pass.set_pipeline(&self.pipeline);
        pass.set_vertex_buffer(0, vertices.slice(..));
        for (index, (z, key)) in self.draws.iter().enumerate() {
            if layer.contains(z) {
                pass.set_bind_group(0, &self.textures[key].binding, &[]);
                let start = index as u32 * 6;
                pass.draw(start..start + 6, 0..1);
            }
        }
    }
}
