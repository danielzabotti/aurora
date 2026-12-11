use crate::font::{self, ATLAS_COLS, ATLAS_ROWS, GLYPH_H, GLYPH_W};
use crate::state::{StatusSnapshot, TargetVisualParams, VisualState};
use bytemuck::{Pod, Zeroable};
use std::sync::Arc;
use wgpu::util::DeviceExt;
use winit::window::Window;

pub const LOGICAL_OVERLAY_HEIGHT: f64 = 140.0;
pub const LOGICAL_HUD_HEIGHT: f64 = 28.0;

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct AuroraUniforms {
    color_a: [f32; 3],
    time: f32,
    color_b: [f32; 3],
    wave_height: f32,
    color_crest: [f32; 3],
    wave_speed: f32,
    pillar_strength: f32,
    horizontal_spread: f32,
    pulse_energy: f32,
    attention_pulse: f32,
    alpha_scale: f32,
    hud_opacity: f32,
    hud_height_uv: f32,
    premultiplied: f32,
    aspect: f32,
    _pad0: f32,
    _pad1: f32,
    _pad2: f32,
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct TextUniforms {
    screen_size: [f32; 2],
    premultiplied: f32,
    _pad: f32,
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct GlyphInstance {
    rect_px: [f32; 4],
    uv_rect: [f32; 4],
    color: [f32; 4],
}

pub struct InterpolatedVisual {
    pub color_a: [f32; 3],
    pub color_b: [f32; 3],
    pub color_crest: [f32; 3],
    pub wave_height: f32,
    pub wave_speed: f32,
    pub pillar_strength: f32,
    pub horizontal_spread: f32,
    pub attention_pulse: f32,
    pub alpha_scale: f32,
    pub hud_opacity: f32,
    pub idle_level: f32,
    pub elapsed: f32,
}

impl InterpolatedVisual {
    pub fn from_target(t: &TargetVisualParams, hud_enabled: bool) -> Self {
        Self {
            color_a: t.color_a,
            color_b: t.color_b,
            color_crest: t.color_crest,
            wave_height: t.wave_height,
            wave_speed: t.wave_speed,
            pillar_strength: t.pillar_strength,
            horizontal_spread: t.horizontal_spread,
            attention_pulse: t.attention_pulse,
            alpha_scale: t.alpha_scale,
            hud_opacity: if hud_enabled { 1.0 } else { 0.0 },
            idle_level: t.idle_level,
            elapsed: 0.0,
        }
    }

    pub fn step(&mut self, dt: f32, target: &TargetVisualParams, hud_enabled: bool) {
        self.elapsed += dt;
        let k = 1.0 - (-dt * 4.5).exp();
        for i in 0..3 {
            self.color_a[i] += (target.color_a[i] - self.color_a[i]) * k;
            self.color_b[i] += (target.color_b[i] - self.color_b[i]) * k;
            self.color_crest[i] += (target.color_crest[i] - self.color_crest[i]) * k;
        }
        self.wave_height += (target.wave_height - self.wave_height) * k;
        self.wave_speed += (target.wave_speed - self.wave_speed) * k;
        self.pillar_strength += (target.pillar_strength - self.pillar_strength) * k;
        self.horizontal_spread += (target.horizontal_spread - self.horizontal_spread) * k;
        self.attention_pulse += (target.attention_pulse - self.attention_pulse) * k;
        self.alpha_scale += (target.alpha_scale - self.alpha_scale) * k;
        self.idle_level += (target.idle_level - self.idle_level) * k;

        let target_hud = if hud_enabled { 1.0 } else { 0.0 };
        let kh = 1.0 - (-dt * 9.0).exp();
        self.hud_opacity += (target_hud - self.hud_opacity) * kh;
    }

    pub fn is_settled_dimmed_idle(&self, target: &TargetVisualParams) -> bool {
        target.state == VisualState::Idle
            && target.idle_level <= 0.15
            && (self.wave_height - target.wave_height).abs() < 0.015
            && (self.hud_opacity - self.hud_opacity.round()).abs() < 0.02
    }
}

pub struct AuroraRenderer {
    surface: wgpu::Surface<'static>,
    device: wgpu::Device,
    queue: wgpu::Queue,
    config: wgpu::SurfaceConfiguration,
    premultiplied: bool,

    aurora_pipeline: wgpu::RenderPipeline,
    aurora_uniform_buf: wgpu::Buffer,
    aurora_bind_group: wgpu::BindGroup,

    text_pipeline: wgpu::RenderPipeline,
    text_uniform_buf: wgpu::Buffer,
    text_bind_group: wgpu::BindGroup,
    glyph_buf: wgpu::Buffer,
    glyph_capacity: usize,
    glyph_count: u32,
}

impl AuroraRenderer {
    pub fn new(window: Arc<Window>) -> Result<Self, String> {
        let size = window.inner_size();
        let instance = wgpu::Instance::new(&wgpu::InstanceDescriptor {
            backends: wgpu::Backends::PRIMARY,
            ..Default::default()
        });

        let surface = instance
            .create_surface(window)
            .map_err(|e| format!("create_surface failed: {e}"))?;

        let adapter = pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
            power_preference: wgpu::PowerPreference::LowPower,
            compatible_surface: Some(&surface),
            force_fallback_adapter: false,
        }))
        .ok_or_else(|| "no compatible GPU adapter found".to_string())?;

        let (device, queue) = pollster::block_on(adapter.request_device(
            &wgpu::DeviceDescriptor {
                label: Some("aurora-device"),
                required_features: wgpu::Features::empty(),
                required_limits: wgpu::Limits::downlevel_webgl2_defaults()
                    .using_resolution(adapter.limits()),
                memory_hints: wgpu::MemoryHints::MemoryUsage,
            },
            None,
        ))
        .map_err(|e| format!("request_device failed: {e}"))?;

        let caps = surface.get_capabilities(&adapter);
        let format = caps
            .formats
            .iter()
            .copied()
            .find(|f| !f.is_srgb())
            .unwrap_or(caps.formats[0]);

        let (alpha_mode, premultiplied) = select_alpha_mode(&caps.alpha_modes);

        let config = wgpu::SurfaceConfiguration {
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
            format,
            width: size.width.max(1),
            height: size.height.max(1),
            present_mode: wgpu::PresentMode::Fifo,
            alpha_mode,
            view_formats: vec![],
            desired_maximum_frame_latency: 2,
        };
        surface.configure(&device, &config);

        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("aurora-shader"),
            source: wgpu::ShaderSource::Wgsl(include_str!("shader.wgsl").into()),
        });

        // Aurora pipeline
        let aurora_uniform_buf = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("aurora-uniforms"),
            contents: bytemuck::bytes_of(&AuroraUniforms {
                color_a: [0.0, 0.96, 0.63],
                time: 0.0,
                color_b: [0.02, 0.59, 0.41],
                wave_height: 0.40,
                color_crest: [0.65, 0.95, 0.82],
                wave_speed: 0.45,
                pillar_strength: 0.0,
                horizontal_spread: 0.42,
                pulse_energy: 0.0,
                attention_pulse: 0.0,
                alpha_scale: 0.85,
                hud_opacity: 0.0,
                hud_height_uv: (LOGICAL_HUD_HEIGHT / LOGICAL_OVERLAY_HEIGHT) as f32,
                premultiplied: if premultiplied { 1.0 } else { 0.0 },
                aspect: (config.width as f32) / (config.height as f32).max(1.0),
                _pad0: 0.0,
                _pad1: 0.0,
                _pad2: 0.0,
            }),
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
        });

        let aurora_bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("aurora-bgl"),
            entries: &[wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: wgpu::ShaderStages::VERTEX_FRAGMENT,
                ty: wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Uniform,
                    has_dynamic_offset: false,
                    min_binding_size: None,
                },
                count: None,
            }],
        });

        let aurora_bg = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("aurora-bg"),
            layout: &aurora_bgl,
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: aurora_uniform_buf.as_entire_binding(),
            }],
        });

        let aurora_pl_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("aurora-pl-layout"),
            bind_group_layouts: &[&aurora_bgl],
            push_constant_ranges: &[],
        });

        let aurora_pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("aurora-pipeline"),
            layout: Some(&aurora_pl_layout),
            vertex: wgpu::VertexState {
                module: &shader,
                entry_point: Some("vs_aurora"),
                buffers: &[],
                compilation_options: Default::default(),
            },
            fragment: Some(wgpu::FragmentState {
                module: &shader,
                entry_point: Some("fs_aurora"),
                targets: &[Some(wgpu::ColorTargetState {
                    format: config.format,
                    blend: Some(wgpu::BlendState::REPLACE),
                    write_mask: wgpu::ColorWrites::ALL,
                })],
                compilation_options: Default::default(),
            }),
            primitive: wgpu::PrimitiveState::default(),
            depth_stencil: None,
            multisample: wgpu::MultisampleState::default(),
            multiview: None,
            cache: None,
        });

        // Font atlas texture & text pipeline
        let atlas_bytes = font::build_atlas_r8();
        let atlas_w = ATLAS_COLS * GLYPH_W;
        let atlas_h = ATLAS_ROWS * GLYPH_H;
        let font_tex = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("aurora-font-atlas"),
            size: wgpu::Extent3d {
                width: atlas_w,
                height: atlas_h,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::R8Unorm,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
        });
        queue.write_texture(
            wgpu::TexelCopyTextureInfo {
                texture: &font_tex,
                mip_level: 0,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            &atlas_bytes,
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(atlas_w),
                rows_per_image: Some(atlas_h),
            },
            wgpu::Extent3d {
                width: atlas_w,
                height: atlas_h,
                depth_or_array_layers: 1,
            },
        );

        let font_view = font_tex.create_view(&wgpu::TextureViewDescriptor::default());
        let font_sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("aurora-font-sampler"),
            mag_filter: wgpu::FilterMode::Nearest,
            min_filter: wgpu::FilterMode::Linear,
            ..Default::default()
        });

        let text_uniform_buf = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("text-uniforms"),
            contents: bytemuck::bytes_of(&TextUniforms {
                screen_size: [config.width as f32, config.height as f32],
                premultiplied: if premultiplied { 1.0 } else { 0.0 },
                _pad: 0.0,
            }),
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
        });

        let text_bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("text-bgl"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::VERTEX_FRAGMENT,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 1,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 2,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
            ],
        });

        let text_bg = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("text-bg"),
            layout: &text_bgl,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: text_uniform_buf.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::TextureView(&font_view),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: wgpu::BindingResource::Sampler(&font_sampler),
                },
            ],
        });

        let text_pl_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("text-pl-layout"),
            bind_group_layouts: &[&text_bgl],
            push_constant_ranges: &[],
        });

        let text_blend = if premultiplied {
            wgpu::BlendState::PREMULTIPLIED_ALPHA_BLENDING
        } else {
            wgpu::BlendState::ALPHA_BLENDING
        };

        let text_pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("text-pipeline"),
            layout: Some(&text_pl_layout),
            vertex: wgpu::VertexState {
                module: &shader,
                entry_point: Some("vs_text"),
                buffers: &[wgpu::VertexBufferLayout {
                    array_stride: std::mem::size_of::<GlyphInstance>() as wgpu::BufferAddress,
                    step_mode: wgpu::VertexStepMode::Instance,
                    attributes: &wgpu::vertex_attr_array![
                        0 => Float32x4,
                        1 => Float32x4,
                        2 => Float32x4,
                    ],
                }],
                compilation_options: Default::default(),
            },
            fragment: Some(wgpu::FragmentState {
                module: &shader,
                entry_point: Some("fs_text"),
                targets: &[Some(wgpu::ColorTargetState {
                    format: config.format,
                    blend: Some(text_blend),
                    write_mask: wgpu::ColorWrites::ALL,
                })],
                compilation_options: Default::default(),
            }),
            primitive: wgpu::PrimitiveState::default(),
            depth_stencil: None,
            multisample: wgpu::MultisampleState::default(),
            multiview: None,
            cache: None,
        });

        let glyph_capacity = 256;
        let glyph_buf = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("glyph-instances"),
            size: (glyph_capacity * std::mem::size_of::<GlyphInstance>()) as u64,
            usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });

        Ok(Self {
            surface,
            device,
            queue,
            config,
            premultiplied,
            aurora_pipeline,
            aurora_uniform_buf,
            aurora_bind_group: aurora_bg,
            text_pipeline,
            text_uniform_buf,
            text_bind_group: text_bg,
            glyph_buf,
            glyph_capacity,
            glyph_count: 0,
        })
    }

    pub fn resize(&mut self, width: u32, height: u32) {
        if width > 0 && height > 0 {
            self.config.width = width;
            self.config.height = height;
            self.surface.configure(&self.device, &self.config);
        }
    }

    pub fn render(
        &mut self,
        vis: &InterpolatedVisual,
        pulse_energy: f32,
        snap: &StatusSnapshot,
        scale_factor: f64,
    ) -> Result<(), wgpu::SurfaceError> {
        let uniforms = AuroraUniforms {
            color_a: vis.color_a,
            time: vis.elapsed,
            color_b: vis.color_b,
            wave_height: vis.wave_height,
            color_crest: vis.color_crest,
            wave_speed: vis.wave_speed,
            pillar_strength: vis.pillar_strength,
            horizontal_spread: vis.horizontal_spread,
            pulse_energy,
            attention_pulse: vis.attention_pulse,
            alpha_scale: vis.alpha_scale,
            hud_opacity: vis.hud_opacity,
            hud_height_uv: (LOGICAL_HUD_HEIGHT / LOGICAL_OVERLAY_HEIGHT) as f32,
            premultiplied: if self.premultiplied { 1.0 } else { 0.0 },
            aspect: (self.config.width as f32) / (self.config.height as f32).max(1.0),
            _pad0: 0.0,
            _pad1: 0.0,
            _pad2: 0.0,
        };
        self.queue
            .write_buffer(&self.aurora_uniform_buf, 0, bytemuck::bytes_of(&uniforms));

        // Build HUD text instances when HUD is visible
        self.glyph_count = 0;
        if vis.hud_opacity > 0.02 {
            let text_u = TextUniforms {
                screen_size: [self.config.width as f32, self.config.height as f32],
                premultiplied: if self.premultiplied { 1.0 } else { 0.0 },
                _pad: 0.0,
            };
            self.queue
                .write_buffer(&self.text_uniform_buf, 0, bytemuck::bytes_of(&text_u));

            let instances = build_hud_glyphs(
                self.config.width as f32,
                self.config.height as f32,
                scale_factor as f32,
                vis,
                snap,
            );
            let count = instances.len().min(self.glyph_capacity);
            if count > 0 {
                self.queue.write_buffer(
                    &self.glyph_buf,
                    0,
                    bytemuck::cast_slice(&instances[..count]),
                );
                self.glyph_count = count as u32;
            }
        }

        let frame = self.surface.get_current_texture()?;
        let view = frame
            .texture
            .create_view(&wgpu::TextureViewDescriptor::default());

        let mut encoder = self
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("aurora-encoder"),
            });

        {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("aurora-pass"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &view,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
                        store: wgpu::StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: None,
                timestamp_writes: None,
                occlusion_query_set: None,
            });

            pass.set_pipeline(&self.aurora_pipeline);
            pass.set_bind_group(0, &self.aurora_bind_group, &[]);
            pass.draw(0..3, 0..1);

            if self.glyph_count > 0 {
                pass.set_pipeline(&self.text_pipeline);
                pass.set_bind_group(0, &self.text_bind_group, &[]);
                pass.set_vertex_buffer(0, self.glyph_buf.slice(..));
                pass.draw(0..6, 0..self.glyph_count);
            }
        }

        self.queue.submit(Some(encoder.finish()));
        frame.present();
        Ok(())
    }
}

fn select_alpha_mode(modes: &[wgpu::CompositeAlphaMode]) -> (wgpu::CompositeAlphaMode, bool) {
    if modes.contains(&wgpu::CompositeAlphaMode::PreMultiplied) {
        (wgpu::CompositeAlphaMode::PreMultiplied, true)
    } else if modes.contains(&wgpu::CompositeAlphaMode::PostMultiplied) {
        (wgpu::CompositeAlphaMode::PostMultiplied, false)
    } else if modes.contains(&wgpu::CompositeAlphaMode::Inherit) {
        (wgpu::CompositeAlphaMode::Inherit, true)
    } else {
        (modes[0], true)
    }
}

fn build_hud_glyphs(
    w_px: f32,
    h_px: f32,
    scale: f32,
    vis: &InterpolatedVisual,
    snap: &StatusSnapshot,
) -> Vec<GlyphInstance> {
    let mut out = Vec::with_capacity(192);
    let hud_h = (LOGICAL_HUD_HEIGHT as f32) * scale;
    let cw = (GLYPH_W as f32) * scale * 0.9;
    let ch = (GLYPH_H as f32) * scale * 0.85;
    let y0 = h_px - hud_h + (hud_h - ch) * 0.5;

    let health = if snap.visual_state == VisualState::Intervention {
        "ATTENTION"
    } else {
        "OPTIMAL"
    };
    let left = format!(
        "AURORA | AGENT HARNESS STATUS • {} ACTIVE • {}",
        snap.active_agents, health
    );
    let center = format!("{} // {}", snap.visual_state.label(), snap.primary_detail);
    let right = format!("{} SESSIONS • BOREALIS V0.1", snap.total_sessions);

    let left_col = [0.88, 0.93, 0.98, 0.92 * vis.hud_opacity];
    let center_col = [
        vis.color_crest[0].max(0.65),
        vis.color_crest[1].max(0.65),
        vis.color_crest[2].max(0.65),
        0.95 * vis.hud_opacity,
    ];
    let right_col = [0.64, 0.72, 0.82, 0.85 * vis.hud_opacity];

    push_text(&mut out, &left, 18.0 * scale, y0, cw, ch, left_col);

    let center_w = (center.chars().count() as f32) * cw;
    let center_x = ((w_px - center_w) * 0.5).max(18.0 * scale + (left.chars().count() as f32) * cw + 20.0 * scale);
    push_text(&mut out, &center, center_x, y0, cw, ch, center_col);

    let right_w = (right.chars().count() as f32) * cw;
    let right_x = (w_px - right_w - 18.0 * scale).max(center_x + center_w + 20.0 * scale);
    if right_x + right_w <= w_px {
        push_text(&mut out, &right, right_x, y0, cw, ch, right_col);
    }

    out
}

fn push_text(
    out: &mut Vec<GlyphInstance>,
    text: &str,
    mut x: f32,
    y: f32,
    cw: f32,
    ch: f32,
    color: [f32; 4],
) {
    for ch_val in text.chars() {
        let uv = font::glyph_uv_rect(ch_val);
        out.push(GlyphInstance {
            rect_px: [x, y, x + cw, y + ch],
            uv_rect: uv,
            color,
        });
        x += cw;
    }
}
