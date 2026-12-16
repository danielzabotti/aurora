use crate::font::FontAtlas;
use crate::state::{StatusSnapshot, TargetVisualParams, VisualState};
use crate::ui::{self, ConfigCardLayout, UiInteractionState};
use bytemuck::{Pod, Zeroable};
use std::sync::Arc;
use wgpu::util::DeviceExt;
use winit::window::Window;

pub const LOGICAL_HUD_HEIGHT: f64 = 32.0;

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct AuroraUniforms {
    color_a: [f32; 3],
    time: f32,
    color_b: [f32; 3],
    wave_height: f32,
    color_crest: [f32; 3],
    wave_phase: f32,
    pillar_strength: f32,
    horizontal_spread: f32,
    pulse_energy: f32,
    attention_pulse: f32,
    alpha_scale: f32,
    hud_opacity: f32,
    hud_height_px: f32,
    premultiplied: f32,
    aspect: f32,
    width_scale: f32,
    height_scale: f32,
    placement: f32,
    screen_logical_w: f32,
    screen_logical_h: f32,
    hover_visibility: f32,
    glow_scale: f32,
    uv_rect: [f32; 4],
}

#[derive(Debug, Clone, Copy)]
pub struct ViewportGeometry {
    pub mon_w_px: f32,
    pub mon_h_px: f32,
    pub win_off_x_px: f32,
    pub win_off_y_px: f32,
    pub uv_rect: [f32; 4],
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct TextUniforms {
    win_size: [f32; 2],
    win_offset: [f32; 2],
    premultiplied: f32,
    _pad0: f32,
    _pad1: f32,
    _pad2: f32,
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
pub struct GlyphInstance {
    pub rect_px: [f32; 4],
    pub uv_rect: [f32; 4],
    pub color: [f32; 4],
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
pub struct UiQuadInstance {
    pub rect_px: [f32; 4],
    pub color_a: [f32; 4],
    pub color_b: [f32; 4],
    pub border_color: [f32; 4],
    pub params: [f32; 4],
}

pub struct InterpolatedVisual {
    pub color_a: [f32; 3],
    pub color_b: [f32; 3],
    pub color_crest: [f32; 3],
    pub wave_height: f32,
    pub wave_speed: f32,
    pub wave_phase: f32,
    pub smoothed_pulse: f32,
    pub pillar_strength: f32,
    pub horizontal_spread: f32,
    pub attention_pulse: f32,
    pub alpha_scale: f32,
    pub hud_opacity: f32,
    pub spectrum_opacity: f32,
    pub config_opacity: f32,
    pub width_scale: f32,
    pub height_scale: f32,
    pub glow_scale: f32,
    pub hover_visibility: f32,
    pub idle_level: f32,
    pub elapsed: f32,
}

impl InterpolatedVisual {
    pub fn from_target(
        t: &TargetVisualParams,
        hud_enabled: bool,
        spectrum_enabled: bool,
        width_scale: f32,
        height_scale: f32,
        glow_scale: f32,
        config_open: bool,
    ) -> Self {
        Self {
            color_a: t.color_a,
            color_b: t.color_b,
            color_crest: t.color_crest,
            wave_height: t.wave_height,
            wave_speed: t.wave_speed,
            wave_phase: 0.0,
            smoothed_pulse: 0.0,
            pillar_strength: t.pillar_strength,
            horizontal_spread: t.horizontal_spread,
            attention_pulse: t.attention_pulse,
            alpha_scale: t.alpha_scale,
            hud_opacity: if hud_enabled { 1.0 } else { 0.0 },
            spectrum_opacity: if spectrum_enabled { 1.0 } else { 0.0 },
            config_opacity: if config_open { 1.0 } else { 0.0 },
            width_scale,
            height_scale,
            glow_scale,
            hover_visibility: 1.0,
            idle_level: t.idle_level,
            elapsed: 0.0,
        }
    }

    pub fn step(
        &mut self,
        dt: f32,
        target: &TargetVisualParams,
        target_pulse: f32,
        hud_enabled: bool,
        spectrum_enabled: bool,
        width_scale: f32,
        height_scale: f32,
        glow_scale: f32,
        config_open: bool,
        is_hovered: bool,
    ) {
        self.elapsed += dt;
        // Serene ~2s atmospheric transitions between harness states
        let k = 1.0 - (-dt * 1.35).exp();
        for i in 0..3 {
            self.color_a[i] += (target.color_a[i] - self.color_a[i]) * k;
            self.color_b[i] += (target.color_b[i] - self.color_b[i]) * k;
            self.color_crest[i] += (target.color_crest[i] - self.color_crest[i]) * k;
        }
        self.wave_height += (target.wave_height - self.wave_height) * k;
        self.wave_speed += (target.wave_speed - self.wave_speed) * k;
        self.wave_phase = (self.wave_phase + dt * self.wave_speed) % 10000.0;
        self.pillar_strength += (target.pillar_strength - self.pillar_strength) * k;
        self.horizontal_spread += (target.horizontal_spread - self.horizontal_spread) * k;
        self.attention_pulse += (target.attention_pulse - self.attention_pulse) * k;
        self.alpha_scale += (target.alpha_scale - self.alpha_scale) * k;
        self.idle_level += (target.idle_level - self.idle_level) * k;

        let kp = 1.0 - (-dt * 2.5).exp();
        self.smoothed_pulse += (target_pulse - self.smoothed_pulse) * kp;

        let kh = 1.0 - (-dt * 12.0).exp();
        let target_hud = if hud_enabled { 1.0 } else { 0.0 };
        self.hud_opacity += (target_hud - self.hud_opacity) * kh;
        let target_spec = if spectrum_enabled { 1.0 } else { 0.0 };
        self.spectrum_opacity += (target_spec - self.spectrum_opacity) * kh;
        let target_cfg = if config_open { 1.0 } else { 0.0 };
        self.config_opacity += (target_cfg - self.config_opacity) * kh;
        self.width_scale += (width_scale - self.width_scale) * kh;
        self.height_scale += (height_scale - self.height_scale) * kh;
        self.glow_scale += (glow_scale - self.glow_scale) * kh;

        let target_vis = if is_hovered && !config_open { 0.0 } else { 1.0 };
        let kv = if target_vis < 0.5 {
            1.0 - (-dt * 14.0).exp()
        } else {
            1.0 - (-dt * 7.5).exp()
        };
        self.hover_visibility += (target_vis - self.hover_visibility) * kv;
    }

    pub fn is_settled_dimmed_idle(&self, target: &TargetVisualParams, config_open: bool) -> bool {
        !config_open
            && self.config_opacity <= 0.01
            && (self.spectrum_opacity - self.spectrum_opacity.round()).abs() < 0.02
            && (self.hover_visibility - self.hover_visibility.round()).abs() < 0.02
            && target.state == VisualState::Idle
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
    font_atlas: FontAtlas,
    glyph_buf: wgpu::Buffer,
    glyph_capacity: usize,
    glyph_count: u32,

    ui_pipeline: wgpu::RenderPipeline,
    ui_bind_group: wgpu::BindGroup,
    ui_buf: wgpu::Buffer,
    ui_capacity: usize,
    ui_count: u32,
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
                required_limits:
                    wgpu::Limits::downlevel_webgl2_defaults().using_resolution(adapter.limits()),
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
                wave_phase: 0.0,
                pillar_strength: 0.0,
                horizontal_spread: 0.42,
                pulse_energy: 0.0,
                attention_pulse: 0.0,
                alpha_scale: 0.85,
                hud_opacity: 0.0,
                hud_height_px: LOGICAL_HUD_HEIGHT as f32,
                premultiplied: if premultiplied { 1.0 } else { 0.0 },
                aspect: (config.width as f32) / (config.height as f32).max(1.0),
                width_scale: 0.70,
                height_scale: 1.0,
                placement: 0.0,
                screen_logical_w: config.width.max(320) as f32,
                screen_logical_h: config.height.max(320) as f32,
                hover_visibility: 1.0,
                glow_scale: 1.0,
                uv_rect: [0.0, 0.0, 1.0, 1.0],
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
        let font_atlas = FontAtlas::build();
        let atlas_w = font_atlas.width;
        let atlas_h = font_atlas.height;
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
            &font_atlas.pixels,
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
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            ..Default::default()
        });

        let text_uniform_buf = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("text-uniforms"),
            contents: bytemuck::bytes_of(&TextUniforms {
                win_size: [config.width as f32, config.height as f32],
                win_offset: [0.0, 0.0],
                premultiplied: if premultiplied { 1.0 } else { 0.0 },
                _pad0: 0.0,
                _pad1: 0.0,
                _pad2: 0.0,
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

        let glyph_capacity = 1200;
        let glyph_buf = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("glyph-instances"),
            size: (glyph_capacity * std::mem::size_of::<GlyphInstance>()) as u64,
            usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });

        // UI rounded-rect SDF pipeline (reuses text_uniform_buf)
        let ui_bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("ui-bgl"),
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

        let ui_bg = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("ui-bg"),
            layout: &ui_bgl,
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: text_uniform_buf.as_entire_binding(),
            }],
        });

        let ui_pl_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("ui-pl-layout"),
            bind_group_layouts: &[&ui_bgl],
            push_constant_ranges: &[],
        });

        let ui_pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("ui-pipeline"),
            layout: Some(&ui_pl_layout),
            vertex: wgpu::VertexState {
                module: &shader,
                entry_point: Some("vs_ui"),
                buffers: &[wgpu::VertexBufferLayout {
                    array_stride: std::mem::size_of::<UiQuadInstance>() as wgpu::BufferAddress,
                    step_mode: wgpu::VertexStepMode::Instance,
                    attributes: &wgpu::vertex_attr_array![
                        0 => Float32x4,
                        1 => Float32x4,
                        2 => Float32x4,
                        3 => Float32x4,
                        4 => Float32x4,
                    ],
                }],
                compilation_options: Default::default(),
            },
            fragment: Some(wgpu::FragmentState {
                module: &shader,
                entry_point: Some("fs_ui"),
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

        let ui_capacity = 64;
        let ui_buf = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("ui-instances"),
            size: (ui_capacity * std::mem::size_of::<UiQuadInstance>()) as u64,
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
            font_atlas,
            glyph_buf,
            glyph_capacity,
            glyph_count: 0,
            ui_pipeline,
            ui_bind_group: ui_bg,
            ui_buf,
            ui_capacity,
            ui_count: 0,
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
        snap: &StatusSnapshot,
        ui_state: &UiInteractionState,
        width_scale: f32,
        height_scale: f32,
        glow_scale: f32,
        scale_factor: f64,
        vp: ViewportGeometry,
    ) -> Result<(), wgpu::SurfaceError> {
        let inv_scale = 1.0 / scale_factor.max(0.5);
        let uniforms = AuroraUniforms {
            color_a: vis.color_a,
            time: vis.elapsed,
            color_b: vis.color_b,
            wave_height: vis.wave_height,
            color_crest: vis.color_crest,
            wave_phase: vis.wave_phase,
            pillar_strength: vis.pillar_strength,
            horizontal_spread: vis.horizontal_spread,
            pulse_energy: vis.smoothed_pulse,
            attention_pulse: vis.attention_pulse,
            alpha_scale: vis.alpha_scale,
            hud_opacity: vis.hud_opacity,
            hud_height_px: LOGICAL_HUD_HEIGHT as f32,
            premultiplied: if self.premultiplied { 1.0 } else { 0.0 },
            aspect: vp.mon_w_px / vp.mon_h_px.max(1.0),
            width_scale: vis.width_scale,
            height_scale: vis.height_scale,
            placement: snap.placement.shader_code(),
            screen_logical_w: (vp.mon_w_px as f64 * inv_scale) as f32,
            screen_logical_h: (vp.mon_h_px as f64 * inv_scale) as f32,
            hover_visibility: vis.hover_visibility,
            glow_scale: vis.glow_scale,
            uv_rect: vp.uv_rect,
        };
        self.queue
            .write_buffer(&self.aurora_uniform_buf, 0, bytemuck::bytes_of(&uniforms));

        // Build HUD + Status Spectrum + Config Slider instances
        self.glyph_count = 0;
        self.ui_count = 0;
        let eff_hud = vis.hud_opacity * vis.hover_visibility;
        let eff_spec = vis.spectrum_opacity * vis.hover_visibility;
        if eff_hud > 0.02 || vis.config_opacity > 0.01 || eff_spec > 0.01 {
            let text_u = TextUniforms {
                win_size: [self.config.width as f32, self.config.height as f32],
                win_offset: [vp.win_off_x_px, vp.win_off_y_px],
                premultiplied: if self.premultiplied { 1.0 } else { 0.0 },
                _pad0: 0.0,
                _pad1: 0.0,
                _pad2: 0.0,
            };
            self.queue
                .write_buffer(&self.text_uniform_buf, 0, bytemuck::bytes_of(&text_u));

            let mut all_quads = Vec::new();
            let mut all_glyphs = Vec::new();
            if eff_hud > 0.02 {
                let hud_glyphs = build_hud_primitives(
                    &self.font_atlas,
                    vp.mon_w_px,
                    vp.mon_h_px,
                    scale_factor as f32,
                    vis,
                    snap,
                    eff_hud,
                );
                all_glyphs.extend(hud_glyphs);
            }

            if eff_spec > 0.01 {
                let (spec_quads, spec_glyphs) = ui::build_spectrum_card_primitives(
                    &self.font_atlas,
                    vp.mon_w_px,
                    vp.mon_h_px,
                    scale_factor as f32,
                    vis,
                    snap.visual_state,
                    snap.placement,
                    eff_spec,
                );
                all_quads.extend(spec_quads);
                all_glyphs.extend(spec_glyphs);
            }

            if vis.config_opacity > 0.01 {
                let layout =
                    ConfigCardLayout::compute(vp.mon_w_px, vp.mon_h_px, scale_factor as f32);
                let (quads, card_glyphs) = ui::build_config_card_primitives(
                    &self.font_atlas,
                    &layout,
                    ui_state,
                    vis,
                    width_scale,
                    height_scale,
                    glow_scale,
                    snap.hud_enabled,
                    snap.spectrum_enabled,
                    snap.placement,
                );
                all_quads.extend(quads);
                all_glyphs.extend(card_glyphs);
            }

            let q_count = all_quads.len().min(self.ui_capacity);
            if q_count > 0 {
                self.queue.write_buffer(
                    &self.ui_buf,
                    0,
                    bytemuck::cast_slice(&all_quads[..q_count]),
                );
                self.ui_count = q_count as u32;
            }

            let count = all_glyphs.len().min(self.glyph_capacity);
            if count > 0 {
                self.queue.write_buffer(
                    &self.glyph_buf,
                    0,
                    bytemuck::cast_slice(&all_glyphs[..count]),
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

            if self.ui_count > 0 {
                pass.set_pipeline(&self.ui_pipeline);
                pass.set_bind_group(0, &self.ui_bind_group, &[]);
                pass.set_vertex_buffer(0, self.ui_buf.slice(..));
                pass.draw(0..6, 0..self.ui_count);
            }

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

fn build_hud_primitives(
    atlas: &FontAtlas,
    w_px: f32,
    h_px: f32,
    scale: f32,
    vis: &InterpolatedVisual,
    snap: &StatusSnapshot,
    eff_hud: f32,
) -> Vec<GlyphInstance> {
    let mut out = Vec::with_capacity(384);
    let health = if snap.visual_state == VisualState::Intervention {
        "ATTENTION"
    } else {
        "OPTIMAL"
    };
    let left_col = [0.93, 0.97, 1.0, 0.96 * eff_hud];
    let center_col = [
        vis.color_crest[0].max(0.70),
        vis.color_crest[1].max(0.70),
        vis.color_crest[2].max(0.70),
        0.98 * eff_hud,
    ];
    let right_col = [0.78, 0.85, 0.94, 0.92 * eff_hud];

    let hud_h = (LOGICAL_HUD_HEIGHT as f32) * scale;
    let line_h = 15.5 * scale;
    let cw = atlas.advance_for_height(line_h);
    let slide_y = (1.0 - vis.hud_opacity) * hud_h;
    let y0 = h_px - hud_h + (hud_h - line_h) * 0.5 + slide_y;

    let left = format!(
        "AURORA | AGENT HARNESS STATUS • {} ACTIVE • {}",
        snap.active_agents, health
    );
    let center = format!("{} // {}", snap.visual_state.label(), snap.primary_detail);
    let right = format!("{} SESSIONS • BOREALIS V0.1", snap.total_sessions);

    push_text(
        &mut out,
        atlas,
        &left,
        18.0 * scale,
        y0,
        line_h,
        scale,
        left_col,
    );

    let center_w = (center.chars().count() as f32) * cw;
    let center_x = ((w_px - center_w) * 0.5)
        .max(18.0 * scale + (left.chars().count() as f32) * cw + 20.0 * scale);
    push_text(
        &mut out, atlas, &center, center_x, y0, line_h, scale, center_col,
    );

    let right_w = (right.chars().count() as f32) * cw;
    let right_x = (w_px - right_w - 18.0 * scale).max(center_x + center_w + 20.0 * scale);
    if right_x + right_w <= w_px {
        push_text(
            &mut out, atlas, &right, right_x, y0, line_h, scale, right_col,
        );
    }

    out
}

pub fn push_text(
    out: &mut Vec<GlyphInstance>,
    atlas: &FontAtlas,
    text: &str,
    x_start: f32,
    y_start: f32,
    line_h: f32,
    scale: f32,
    color: [f32; 4],
) -> f32 {
    let cw = atlas.advance_for_height(line_h);
    let shadow_off = (1.0 * scale).round().max(1.0);
    let shadow_col = [0.0, 0.01, 0.03, color[3] * 0.72];
    let mut x = x_start.round();
    let y = y_start.round();

    for ch_val in text.chars() {
        if ch_val != ' ' {
            let uv = atlas.glyph_uv_rect(ch_val);
            out.push(GlyphInstance {
                rect_px: [
                    x + shadow_off,
                    y + shadow_off,
                    x + shadow_off + cw,
                    y + shadow_off + line_h,
                ],
                uv_rect: uv,
                color: shadow_col,
            });
            out.push(GlyphInstance {
                rect_px: [x, y, x + cw, y + line_h],
                uv_rect: uv,
                color,
            });
        }
        x += cw;
    }

    (text.chars().count() as f32) * cw
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::AuroraStore;
    use std::time::Instant;

    #[test]
    fn phase_integrates_smoothly_without_jumps_across_state_changes() {
        let store = AuroraStore::new(false, false, 20);
        let t0 = Instant::now();
        let idle = store.resolve_visual(t0);
        let mut vis = InterpolatedVisual::from_target(&idle, false, false, 0.70, 1.0, 1.0, false);

        // Simulate 500s of runtime so elapsed is large
        vis.elapsed = 500.0;
        vis.wave_phase = 160.0;
        let phase_before = vis.wave_phase;

        let mut synthesis = idle;
        synthesis.state = VisualState::Synthesis;
        synthesis.wave_speed = 0.88;
        synthesis.wave_height = 0.72;

        // One 16ms frame after switching from Idle (0.32) to Synthesis (0.88)
        vis.step(
            0.016, &synthesis, 0.28, false, false, 0.70, 1.0, 1.0, false, false,
        );
        let delta = vis.wave_phase - phase_before;
        assert!(
            delta > 0.0 && delta < 0.02,
            "unexpected phase jump: {delta}"
        );
        // State height & pulse should ease gradually rather than snap
        assert!(vis.wave_height < 0.42);
        assert!(vis.smoothed_pulse < 0.03);
    }
}
