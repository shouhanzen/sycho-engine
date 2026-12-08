#[cfg(target_os = "macos")]
use std::collections::VecDeque;
use std::sync::Arc;

use engine::embedded::PreviewFrame;
#[cfg(target_os = "macos")]
use engine::shared_surface::Surface;
use engine::surface::SurfaceSize;
use pixels::wgpu;

use super::super::board::Bounds;

const BLIT_SHADER: &str = r#"
struct PreviewUniforms {
    position: vec4<f32>,
    effect: vec4<f32>,
}
@group(0) @binding(0) var<uniform> preview: PreviewUniforms;
@group(0) @binding(1) var image: texture_2d<f32>;
@group(0) @binding(2) var image_sampler: sampler;

struct Vertex {
    @builtin(position) position: vec4<f32>,
    @location(0) uv: vec2<f32>,
}

@vertex fn vertex(@builtin(vertex_index) index: u32) -> Vertex {
    let uv = vec2<f32>(f32(index & 1u), f32(index >> 1u));
    return Vertex(vec4<f32>(preview.position.xy + uv * preview.position.zw, 0.0, 1.0), uv);
}

@fragment fn fragment(input: Vertex) -> @location(0) vec4<f32> {
    let center = textureSample(image, image_sampler, input.uv);
    let blur = preview.effect.x;
    if blur <= 0.0 {
        return center;
    }
    let delta = vec2<f32>(5.0 * blur) / vec2<f32>(textureDimensions(image, 0));
    let x = vec2<f32>(delta.x, 0.0);
    let y = vec2<f32>(0.0, delta.y);
    let uv = input.uv;
    let axial = textureSample(image, image_sampler, uv - x)
        + textureSample(image, image_sampler, uv + x)
        + textureSample(image, image_sampler, uv - y)
        + textureSample(image, image_sampler, uv + y);
    let corners = textureSample(image, image_sampler, uv - x - y)
        + textureSample(image, image_sampler, uv + x - y)
        + textureSample(image, image_sampler, uv - x + y)
        + textureSample(image, image_sampler, uv + x + y);
    let blurred = (4.0 * center + 2.0 * axial + corners) / 16.0;
    return vec4<f32>(blurred.rgb * (1.0 - 0.32 * blur), blurred.a);
}
"#;

struct PreviewTexture {
    texture: wgpu::Texture,
    bindings: wgpu::BindGroup,
}

struct GameImage {
    texture: Arc<PreviewTexture>,
    frame: Arc<PreviewFrame>,
}

pub(super) struct GameBlit {
    pipeline: wgpu::RenderPipeline,
    position: wgpu::Buffer,
    sampler: wgpu::Sampler,
    image: Option<GameImage>,
    #[cfg(target_os = "macos")]
    cached_surfaces: VecDeque<(Arc<Surface>, Arc<PreviewTexture>)>,
    #[cfg(target_os = "macos")]
    rejected_surface: Option<u32>,
}

impl GameBlit {
    pub(super) fn new(device: &wgpu::Device, format: wgpu::TextureFormat) -> Self {
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("editor game image shader"),
            source: wgpu::ShaderSource::Wgsl(BLIT_SHADER.into()),
        });
        let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("editor game image"),
            layout: None,
            vertex: wgpu::VertexState {
                module: &shader,
                entry_point: "vertex",
                buffers: &[],
            },
            fragment: Some(wgpu::FragmentState {
                module: &shader,
                entry_point: "fragment",
                targets: &[Some(format.into())],
            }),
            primitive: wgpu::PrimitiveState {
                topology: wgpu::PrimitiveTopology::TriangleStrip,
                ..Default::default()
            },
            depth_stencil: None,
            multisample: wgpu::MultisampleState::default(),
            multiview: None,
        });
        let position = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("editor game image position"),
            size: 32,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            min_filter: wgpu::FilterMode::Nearest,
            mag_filter: wgpu::FilterMode::Nearest,
            ..Default::default()
        });
        Self {
            pipeline,
            position,
            sampler,
            image: None,
            #[cfg(target_os = "macos")]
            cached_surfaces: VecDeque::new(),
            #[cfg(target_os = "macos")]
            rejected_surface: None,
        }
    }

    pub(super) fn upload(&mut self, context: &pixels::PixelsContext, frame: &Arc<PreviewFrame>) {
        if self
            .image
            .as_ref()
            .is_some_and(|image| Arc::ptr_eq(&image.frame, frame))
        {
            return;
        }
        #[cfg(target_os = "macos")]
        if let Some(remote) = &frame.surface {
            let id = remote.surface.id();
            let cached = self
                .cached_surfaces
                .iter()
                .position(|(surface, _)| surface.id() == id);
            let texture = if let Some(index) = cached {
                self.cached_surfaces.remove(index).unwrap().1
            } else {
                if self.rejected_surface == Some(id) {
                    return;
                }
                let texture = match remote.surface.sampled_texture(&context.device, frame.size) {
                    Ok(texture) => texture,
                    Err(err) => {
                        eprintln!("editor could not import the shared preview, using RGBA: {err}");
                        self.rejected_surface = Some(id);
                        remote.use_rgba();
                        return;
                    }
                };
                Arc::new(self.bind_texture(&context.device, texture))
            };
            self.cached_surfaces
                .push_back((remote.surface.clone(), texture.clone()));
            if self.cached_surfaces.len() > 3 {
                self.cached_surfaces.pop_front();
            }
            self.image = Some(GameImage {
                texture,
                frame: frame.clone(),
            });
            return;
        }
        #[cfg(target_os = "macos")]
        self.cached_surfaces.clear();

        let size = wgpu::Extent3d {
            width: frame.size.width,
            height: frame.size.height,
            depth_or_array_layers: 1,
        };
        let existing = self.image.as_ref().filter(|image| {
            if image.frame.size != frame.size {
                return false;
            }
            #[cfg(target_os = "macos")]
            if image.frame.surface.is_some() {
                return false;
            }
            true
        });
        let texture = if let Some(image) = existing {
            image.texture.clone()
        } else {
            let texture = context.device.create_texture(&wgpu::TextureDescriptor {
                label: Some("game preview RGBA texture"),
                size,
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: wgpu::TextureFormat::Rgba8UnormSrgb,
                usage: wgpu::TextureUsages::COPY_DST | wgpu::TextureUsages::TEXTURE_BINDING,
                view_formats: &[],
            });
            Arc::new(self.bind_texture(&context.device, texture))
        };
        context.queue.write_texture(
            texture.texture.as_image_copy(),
            &frame.pixels,
            wgpu::ImageDataLayout {
                offset: 0,
                bytes_per_row: Some(frame.size.width * 4),
                rows_per_image: None,
            },
            size,
        );
        self.image = Some(GameImage {
            texture,
            frame: frame.clone(),
        });
    }

    pub(super) fn clear(&mut self) {
        self.image = None;
        #[cfg(target_os = "macos")]
        {
            self.cached_surfaces.clear();
            self.rejected_surface = None;
        }
    }

    pub(super) fn frame(&self) -> Option<&Arc<PreviewFrame>> {
        self.image.as_ref().map(|image| &image.frame)
    }

    fn bind_texture(&self, device: &wgpu::Device, texture: wgpu::Texture) -> PreviewTexture {
        let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
        let bindings = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("game preview image bindings"),
            layout: &self.pipeline.get_bind_group_layout(0),
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: self.position.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::TextureView(&view),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: wgpu::BindingResource::Sampler(&self.sampler),
                },
            ],
        });
        PreviewTexture { texture, bindings }
    }

    pub(super) fn place(&self, queue: &wgpu::Queue, rect: Bounds, surface: SurfaceSize, blur: f32) {
        let sx = 2.0 / f64::from(surface.width);
        let sy = 2.0 / f64::from(surface.height);
        let position = [
            (rect.x * sx - 1.0) as f32,
            (1.0 - rect.y * sy) as f32,
            (rect.w * sx) as f32,
            (-rect.h * sy) as f32,
            blur,
            0.0,
            0.0,
            0.0,
        ];
        queue.write_buffer(&self.position, 0, bytemuck::cast_slice(&position));
    }

    pub(super) fn draw(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        target: &wgpu::TextureView,
        visible: &[Bounds],
    ) {
        let Some(image) = &self.image else { return };
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("editor game preview"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: target,
                resolve_target: None,
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Load,
                    store: true,
                },
            })],
            depth_stencil_attachment: None,
        });
        pass.set_pipeline(&self.pipeline);
        pass.set_bind_group(0, &image.texture.bindings, &[]);
        for rect in visible {
            pass.set_scissor_rect(rect.x as u32, rect.y as u32, rect.w as u32, rect.h as u32);
            pass.draw(0..4, 0..1);
        }
    }
}

