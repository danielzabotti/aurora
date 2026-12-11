struct Uniforms {
    color_a: vec3<f32>,
    time: f32,
    color_b: vec3<f32>,
    wave_height: f32,
    color_crest: vec3<f32>,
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
};

@group(0) @binding(0)
var<uniform> u: Uniforms;

struct AuroraVsOut {
    @builtin(position) pos: vec4<f32>,
    @location(0) uv: vec2<f32>,
};

@vertex
fn vs_aurora(@builtin(vertex_index) vid: u32) -> AuroraVsOut {
    // Full-screen triangle covering NDC [-1, 1] x [-1, 1]
    var positions = array<vec2<f32>, 3>(
        vec2<f32>(-1.0, -1.0),
        vec2<f32>(3.0, -1.0),
        vec2<f32>(-1.0, 3.0)
    );
    let p = positions[vid];
    var out: AuroraVsOut;
    out.pos = vec4<f32>(p, 0.0, 1.0);
    // uv.y = 0.0 at bottom screen bezel, uv.y = 1.0 at top of overlay
    out.uv = p * 0.5 + 0.5;
    return out;
}

fn hash21(p: vec2<f32>) -> f32 {
    var p3 = fract(vec3<f32>(p.xyx) * 0.1031);
    p3 += dot(p3, p3.yzx + 33.33);
    return fract((p3.x + p3.y) * p3.z);
}

fn noise2d(p: vec2<f32>) -> f32 {
    let i = floor(p);
    let f = fract(p);
    let u_f = f * f * (3.0 - 2.0 * f);
    let a = hash21(i);
    let b = hash21(i + vec2<f32>(1.0, 0.0));
    let c = hash21(i + vec2<f32>(0.0, 1.0));
    let d = hash21(i + vec2<f32>(1.0, 1.0));
    return mix(mix(a, b, u_f.x), mix(c, d, u_f.x), u_f.y);
}

fn fbm(p_in: vec2<f32>) -> f32 {
    var p = p_in;
    var val = 0.0;
    var amp = 0.5;
    for (var i = 0; i < 4; i++) {
        val += amp * noise2d(p);
        p = p * 2.03 + vec2<f32>(17.1, 31.7);
        amp *= 0.5;
    }
    return val;
}

fn ribbon_profile(x: f32, t: f32, phase: f32, freq: f32) -> f32 {
    // Dual subtle swell silhouette matching the Nano Banana 3 frames
    let swell = 0.55 + 0.45 * abs(sin((x - 0.5) * 6.2 + sin(t * 0.35 + phase) * 0.4));
    let harmonic = 0.5 + 0.30 * sin(x * freq + t * 1.15 + phase)
        + 0.20 * cos(x * (freq * 1.7) - t * 0.85 + phase * 1.3);
    let n = fbm(vec2<f32>(x * 5.2 + phase, t * 0.28 + phase * 0.5));
    return clamp(swell * (0.48 + 0.52 * harmonic) * (0.72 + 0.45 * n), 0.08, 1.15);
}

@fragment
fn fs_aurora(in: AuroraVsOut) -> @location(0) vec4<f32> {
    let uv = in.uv;
    let t = u.time * u.wave_speed;

    let hud_top = u.hud_height_uv * u.hud_opacity;

    // Optional Frame-1 HUD glass telemetry strip along the bottom edge
    if u.hud_opacity > 0.005 && uv.y <= hud_top {
        let glass = vec3<f32>(0.036, 0.048, 0.075);
        let border_dist = abs(uv.y - hud_top);
        let border_glow = smoothstep(0.012, 0.0, border_dist);
        let grad_t = clamp((uv.x - 0.12) / 0.76, 0.0, 1.0);
        let accent = mix(u.color_a, u.color_b, grad_t);
        let col = mix(glass, mix(accent, u.color_crest, 0.45), border_glow * 0.65);
        let a = (0.88 + 0.10 * border_glow) * u.hud_opacity;
        if u.premultiplied > 0.5 {
            return vec4<f32>(col * a, a);
        }
        return vec4<f32>(col, a);
    }

    // Re-base aurora y=0 to top of HUD (or bottom screen bezel when HUD is off)
    let y = (uv.y - hud_top) / max(0.25, 1.0 - hud_top);

    // Smooth horizontal Gaussian envelope centered at x = 0.5
    let dx = (uv.x - 0.5) / max(0.08, u.horizontal_spread);
    let horiz_env = exp(-dx * dx * 2.15) * smoothstep(0.0, 0.09, uv.x) * smoothstep(1.0, 0.91, uv.x);

    // Subtle attention rhythm when intervention is required, plus activity pulse impulse
    let attn = 1.0 + u.attention_pulse * (0.14 * sin(u.time * 4.4));
    let height_boost = 1.0 + u.pulse_energy * 0.22;
    let base_h = u.wave_height * height_boost * attn * horiz_env;

    // 3 layered northern-light ribbons
    let r1_h = base_h * (0.42 + 0.58 * ribbon_profile(uv.x, t, 0.0, 10.5));
    let r2_h = base_h * (0.34 + 0.66 * ribbon_profile(uv.x, t * 1.12, 2.1, 13.0));
    let r3_h = base_h * (0.28 + 0.54 * ribbon_profile(uv.x, t * 0.88, 4.3, 8.5));

    // Volumetric fill under each ribbon down to the bezel + soft upward atmospheric bloom
    let fill1 = smoothstep(r1_h + 0.015, max(0.0, r1_h - 0.14), y) * smoothstep(-0.02, 0.02, y);
    let fill2 = smoothstep(r2_h + 0.018, max(0.0, r2_h - 0.16), y) * smoothstep(-0.02, 0.02, y);
    let fill3 = smoothstep(r3_h + 0.020, max(0.0, r3_h - 0.18), y) * smoothstep(-0.02, 0.02, y);

    // Crisp luminous ribbon crest lines
    let crest_w = mix(0.008, 0.018, clamp(u.wave_height * 1.4, 0.0, 1.0));
    let crest1 = pow(max(0.0, 1.0 - abs(y - r1_h) / crest_w), 2.4) * smoothstep(0.01, 0.05, base_h);
    let crest2 = pow(max(0.0, 1.0 - abs(y - r2_h) / (crest_w * 1.25)), 2.6) * smoothstep(0.01, 0.05, base_h);
    let crest3 = pow(max(0.0, 1.0 - abs(y - r3_h) / (crest_w * 1.5)), 2.8) * smoothstep(0.01, 0.05, base_h);

    // Atmospheric upward glow emerging from the bottom bezel
    let halo_h = max(0.05, base_h * 1.75);
    let halo = exp(-y / halo_h) * smoothstep(0.0, 0.015, y + 0.01) * (0.45 + 0.55 * horiz_env);

    // Vertical aurora curtains / light pillars (prominent during Multi-Agent Synthesis)
    let curtain_noise = fbm(vec2<f32>(uv.x * 26.0 + sin(u.time * 0.45) * 0.8, y * 1.4 - u.time * 0.35));
    let curtain_rays = pow(clamp((curtain_noise - 0.34) * 1.65, 0.0, 1.0), 1.8);
    let pillar_fade = smoothstep(0.0, 0.08, y) * exp(-y * 2.5);
    let pillars = curtain_rays * pillar_fade * horiz_env * u.pillar_strength;

    // Color blend across the horizontal bar + noise shimmer
    let color_shift = clamp((uv.x - 0.25) * 2.0 + 0.12 * sin(uv.x * 8.0 + t * 0.6), 0.0, 1.0);
    let body_color = mix(u.color_a, u.color_b, color_shift);
    let ribbon_col = mix(body_color, u.color_crest, 0.35);

    // Subtle 2px bottom-bezel anchor line so the light feels seated beneath the monitor bezel
    let bezel_line = exp(-y * 55.0) * horiz_env * (0.45 + 0.35 * u.pulse_energy);

    var rgb = body_color * (halo * 0.55 + fill1 * 0.48 + fill2 * 0.36 + fill3 * 0.28);
    rgb += ribbon_col * (pillars * 0.95);
    rgb += u.color_crest * (crest1 * 0.95 + crest2 * 0.65 + crest3 * 0.45 + bezel_line * 0.70);

    // Subtle glow boost during active pulses
    rgb *= (1.0 + u.pulse_energy * 0.20);

    // Strict top-edge fade so alpha hits 0.0 well before uv.y = 1.0 (zero window seam)
    let top_fade = smoothstep(1.0, 0.70, uv.y);

    let raw_alpha = (
        halo * 0.52
        + fill1 * 0.38
        + fill2 * 0.28
        + fill3 * 0.20
        + crest1 * 0.78
        + crest2 * 0.50
        + crest3 * 0.32
        + pillars * 0.72
        + bezel_line * 0.65
    ) * u.alpha_scale * top_fade;

    let alpha = clamp(raw_alpha, 0.0, 0.98);
    let final_rgb = clamp(rgb * top_fade, vec3<f32>(0.0), vec3<f32>(1.0));

    if u.premultiplied > 0.5 {
        return vec4<f32>(final_rgb * alpha, alpha);
    }
    return vec4<f32>(final_rgb, alpha);
}

// -----------------------------------------------------------------------------
// Instanced crisp monospace glyph pass for the optional Frame-1 HUD strip
// -----------------------------------------------------------------------------

struct TextUniforms {
    screen_size: vec2<f32>,
    premultiplied: f32,
    _pad: f32,
};

@group(0) @binding(0)
var<uniform> text_u: TextUniforms;
@group(0) @binding(1)
var t_font: texture_2d<f32>;
@group(0) @binding(2)
var s_font: sampler;

struct GlyphInstance {
    @location(0) rect_px: vec4<f32>, // x0, y0, x1, y1 (screen px from top-left)
    @location(1) uv_rect: vec4<f32>, // u0, v0, u1, v1
    @location(2) color: vec4<f32>,   // r, g, b, a
};

struct TextVsOut {
    @builtin(position) pos: vec4<f32>,
    @location(0) uv: vec2<f32>,
    @location(1) color: vec4<f32>,
};

@vertex
fn vs_text(@builtin(vertex_index) vid: u32, inst: GlyphInstance) -> TextVsOut {
    var corners = array<vec2<f32>, 6>(
        vec2<f32>(0.0, 0.0),
        vec2<f32>(1.0, 0.0),
        vec2<f32>(0.0, 1.0),
        vec2<f32>(1.0, 0.0),
        vec2<f32>(1.0, 1.0),
        vec2<f32>(0.0, 1.0)
    );
    let c = corners[vid];
    let px = mix(inst.rect_px.xy, inst.rect_px.zw, c);
    let ndc_x = (px.x / text_u.screen_size.x) * 2.0 - 1.0;
    let ndc_y = 1.0 - (px.y / text_u.screen_size.y) * 2.0;

    var out: TextVsOut;
    out.pos = vec4<f32>(ndc_x, ndc_y, 0.0, 1.0);
    out.uv = mix(inst.uv_rect.xy, inst.uv_rect.zw, c);
    out.color = inst.color;
    return out;
}

@fragment
fn fs_text(in: TextVsOut) -> @location(0) vec4<f32> {
    let sample_a = textureSample(t_font, s_font, in.uv).r;
    let a = sample_a * in.color.a;
    if text_u.premultiplied > 0.5 {
        return vec4<f32>(in.color.rgb * a, a);
    }
    return vec4<f32>(in.color.rgb, a);
}
