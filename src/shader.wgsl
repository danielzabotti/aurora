struct Uniforms {
    color_a: vec3<f32>,
    time: f32,
    color_b: vec3<f32>,
    wave_height: f32,
    color_crest: vec3<f32>,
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
    uv_rect: vec4<f32>,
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
    if u.hover_visibility <= 0.003 {
        return vec4<f32>(0.0, 0.0, 0.0, 0.0);
    }

    let suv = vec2<f32>(
        mix(u.uv_rect.x, u.uv_rect.z, in.uv.x),
        mix(u.uv_rect.y, u.uv_rect.w, in.uv.y)
    );

    let screen_w = max(320.0, u.screen_logical_w);
    let screen_h = max(320.0, u.screen_logical_h);
    let bottom_px = suv.y * screen_h;
    let hud_vis_px = u.hud_height_px * u.hud_opacity;

    let half_w = max(0.06, u.width_scale * 0.5);
    let t = u.wave_phase;

    // Optional Frame-1 HUD glass telemetry strip always anchored at the bottom bezel,
    // sliding smoothly upward from bottom_px = 0 as hud_opacity increases
    if u.hud_opacity > 0.005 && bottom_px <= hud_vis_px {
        let hud_nx = abs(suv.x - 0.5) / half_w;
        let hud_bell = clamp(1.0 - hud_nx * hud_nx, 0.0, 1.0);
        let hud_taper = smoothstep(0.0, 0.08, suv.x) * smoothstep(1.0, 0.92, suv.x);
        let hud_horiz_env = pow(hud_bell, 1.75) * hud_taper;

        let glass = vec3<f32>(0.036, 0.048, 0.075);
        let border_dist_px = abs(bottom_px - hud_vis_px);
        let border_glow = smoothstep(2.0, 0.0, border_dist_px) * hud_horiz_env;
        let grad_t = clamp((suv.x - 0.12) / 0.76, 0.0, 1.0);
        let accent = mix(u.color_a, u.color_b, grad_t);
        let col = mix(glass, mix(accent, u.color_crest, 0.45), border_glow * 0.65);
        let a = (0.88 + 0.10 * border_glow) * clamp(u.hud_opacity * 1.15, 0.0, 1.0) * u.hover_visibility;
        if u.premultiplied > 0.5 {
            return vec4<f32>(col * a, a);
        }
        return vec4<f32>(col, a);
    }

    var along = suv.x;
    var away_px = bottom_px - hud_vis_px;
    if u.placement > 0.5 && u.placement < 1.5 {
        // Top edge: bezel is at suv.y = 1.0, grows downward
        along = suv.x;
        away_px = (1.0 - suv.y) * screen_h;
    } else if u.placement > 1.5 && u.placement < 2.5 {
        // Left edge: bezel is at suv.x = 0.0, grows rightward
        along = 1.0 - suv.y;
        away_px = suv.x * screen_w;
    } else if u.placement > 2.5 {
        // Right edge: bezel is at suv.x = 1.0, grows leftward
        along = 1.0 - suv.y;
        away_px = (1.0 - suv.x) * screen_w;
    }

    let eff_h_scale = max(0.20, u.height_scale);
    let glow_amt = clamp(u.glow_scale, 0.0, 2.0);
    let max_y_reach = 1.65 + 1.45 * glow_amt;
    let max_reach_px = 140.0 * eff_h_scale * max_y_reach;
    if away_px < 0.0 || away_px >= max_reach_px {
        return vec4<f32>(0.0, 0.0, 0.0, 0.0);
    }

    // Finite-support C^2 horizontal/vertical bell + screen-edge taper so edges disappear cleanly
    let nx = abs(along - 0.5) / half_w;
    let bell = clamp(1.0 - nx * nx, 0.0, 1.0);
    let screen_taper = smoothstep(0.0, 0.08, along) * smoothstep(1.0, 0.92, along);
    let horiz_env = pow(bell, 1.75) * screen_taper;

    if horiz_env <= 0.0005 {
        return vec4<f32>(0.0, 0.0, 0.0, 0.0);
    }

    // Normalized aurora height away from anchored edge (or top of bottom HUD)
    let raw_y = away_px / 140.0;
    let y = raw_y / eff_h_scale;

    // Subtle attention rhythm when intervention is required, plus gentle activity pulse
    let attn = 1.0 + u.attention_pulse * (0.09 * sin(u.time * 2.2));
    let height_boost = 1.0 + u.pulse_energy * 0.10;
    let base_h = u.wave_height * height_boost * attn * horiz_env;

    // 3 layered northern-light ribbons
    let r1_h = base_h * (0.42 + 0.58 * ribbon_profile(along, t, 0.0, 10.5));
    let r2_h = base_h * (0.34 + 0.66 * ribbon_profile(along, t * 1.12, 2.1, 13.0));
    let r3_h = base_h * (0.28 + 0.54 * ribbon_profile(along, t * 0.88, 4.3, 8.5));

    // Volumetric fill under each ribbon down to the bezel + soft upward atmospheric bloom
    let fill1 = smoothstep(r1_h + 0.015, max(0.0, r1_h - 0.14), y) * smoothstep(-0.02, 0.02, y) * horiz_env;
    let fill2 = smoothstep(r2_h + 0.018, max(0.0, r2_h - 0.16), y) * smoothstep(-0.02, 0.02, y) * horiz_env;
    let fill3 = smoothstep(r3_h + 0.020, max(0.0, r3_h - 0.18), y) * smoothstep(-0.02, 0.02, y) * horiz_env;

    // Crisp luminous ribbon crest lines
    let crest_w = mix(0.008, 0.018, clamp(u.wave_height * 1.4, 0.0, 1.0));
    let crest1 = pow(max(0.0, 1.0 - abs(y - r1_h) / crest_w), 2.4) * smoothstep(0.01, 0.05, base_h);
    let crest2 = pow(max(0.0, 1.0 - abs(y - r2_h) / (crest_w * 1.25)), 2.6) * smoothstep(0.01, 0.05, base_h);
    let crest3 = pow(max(0.0, 1.0 - abs(y - r3_h) / (crest_w * 1.5)), 2.8) * smoothstep(0.01, 0.05, base_h);

    // Outer contour of the solid ribbons — carries full swell + wave curvature
    let contour_h = max(r1_h, max(r2_h, r3_h));
    let glow_contour = mix(base_h * 0.82, contour_h, 0.82);

    // Outer bloom begins at full strength right at the curved solid crest (y = glow_contour)
    // and decays smoothly along the exact same curvature
    let bloom_span = max(
        0.012,
        glow_contour * ((0.50 + 1.35 * glow_amt) + 0.35 * u.pillar_strength)
    );
    let over_y = max(0.0, y - glow_contour);
    let over_t = clamp(over_y / bloom_span, 0.0, 1.0);
    let bloom_curve = pow(1.0 - pow(over_t, 1.55), 2.8);
    let inner_taper = mix(1.0, 0.86, clamp(y / max(0.014, glow_contour), 0.0, 1.0));
    let glow_gain = pow(glow_amt, 0.80);
    let halo = inner_taper * bloom_curve * smoothstep(0.0, 0.015, y + 0.01) * horiz_env * glow_gain;

    // Vertical aurora curtains / light pillars (prominent during Multi-Agent Synthesis)
    let curtain_noise = fbm(vec2<f32>(along * 26.0 + sin(t * 0.45) * 0.8, y * 1.4 - t * 0.35));
    let curtain_rays = pow(clamp((curtain_noise - 0.34) * 1.65, 0.0, 1.0), 1.8);
    let pillar_outer = max(0.02, glow_contour + bloom_span);
    let pillar_t = clamp(y / pillar_outer, 0.0, 1.0);
    let pillar_fade = smoothstep(0.0, 0.08, y) * exp(-pillar_t * 1.10) * pow(1.0 - pillar_t, 2.4);
    let pillars = curtain_rays * pillar_fade * horiz_env * u.pillar_strength;

    // Color blend across the bar + noise shimmer
    let color_shift = clamp((along - 0.25) * 2.0 + 0.12 * sin(along * 8.0 + t * 0.6), 0.0, 1.0);
    let body_color = mix(u.color_a, u.color_b, color_shift);
    let glow_color = mix(body_color, u.color_crest, 0.18);
    let ribbon_col = mix(body_color, u.color_crest, 0.35);

    // Subtle 2px bezel anchor line so the light feels seated beneath the monitor edge
    let bezel_line = exp(-raw_y * 55.0) * horiz_env * (0.45 + 0.35 * u.pulse_energy);

    var rgb = glow_color * (halo * 0.78) + body_color * (fill1 * 0.48 + fill2 * 0.36 + fill3 * 0.28);
    rgb += ribbon_col * (pillars * 0.95);
    rgb += u.color_crest * (crest1 * 0.95 + crest2 * 0.65 + crest3 * 0.45 + bezel_line * 0.70);

    // Subtle glow boost during active pulses
    rgb *= (1.0 + u.pulse_energy * 0.20);

    // Far-boundary safety guard inside max_y_reach
    let top_fade = pow(clamp((max_y_reach - y) / 0.35, 0.0, 1.0), 2.5);

    let raw_alpha = (
        halo * 0.66
        + fill1 * 0.38
        + fill2 * 0.28
        + fill3 * 0.20
        + crest1 * 0.78
        + crest2 * 0.50
        + crest3 * 0.32
        + pillars * 0.72
        + bezel_line * 0.65
    ) * u.alpha_scale * top_fade * u.hover_visibility;

    if raw_alpha <= 0.0004 {
        return vec4<f32>(0.0, 0.0, 0.0, 0.0);
    }
    let dither = (hash21(in.pos.xy + fract(u.time) * 13.7) - 0.5) * (0.9 / 255.0) * smoothstep(0.0, 0.006, raw_alpha);
    let alpha = clamp(raw_alpha + dither, 0.0, 0.98);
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
    win_size: vec2<f32>,
    win_offset: vec2<f32>,
    premultiplied: f32,
    _pad0: f32,
    _pad1: f32,
    _pad2: f32,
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
    let px = mix(inst.rect_px.xy, inst.rect_px.zw, c) - text_u.win_offset;
    let ndc_x = (px.x / text_u.win_size.x) * 2.0 - 1.0;
    let ndc_y = 1.0 - (px.y / text_u.win_size.y) * 2.0;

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

// -----------------------------------------------------------------------------
// Instanced rounded-rectangle SDF pass for the interactive dimension slider card
// -----------------------------------------------------------------------------

struct UiQuadInstance {
    @location(0) rect_px: vec4<f32>,
    @location(1) color_a: vec4<f32>,
    @location(2) color_b: vec4<f32>,
    @location(3) border_color: vec4<f32>,
    @location(4) params: vec4<f32>, // corner_radius_px, border_width_px, 0, 0
};

struct UiVsOut {
    @builtin(position) pos: vec4<f32>,
    @location(0) local_px: vec2<f32>,
    @location(1) half_size: vec2<f32>,
    @location(2) color_a: vec4<f32>,
    @location(3) color_b: vec4<f32>,
    @location(4) border_color: vec4<f32>,
    @location(5) params: vec4<f32>,
    @location(6) t_x: f32,
};

@vertex
fn vs_ui(@builtin(vertex_index) vid: u32, inst: UiQuadInstance) -> UiVsOut {
    var corners = array<vec2<f32>, 6>(
        vec2<f32>(0.0, 0.0),
        vec2<f32>(1.0, 0.0),
        vec2<f32>(0.0, 1.0),
        vec2<f32>(1.0, 0.0),
        vec2<f32>(1.0, 1.0),
        vec2<f32>(0.0, 1.0)
    );
    let c = corners[vid];
    // Expand quad by 1.5px around edges for crisp SDF anti-aliasing
    let rect = inst.rect_px + vec4<f32>(-1.5, -1.5, 1.5, 1.5);
    let px = mix(rect.xy, rect.zw, c);
    let win_px = px - text_u.win_offset;
    let ndc_x = (win_px.x / text_u.win_size.x) * 2.0 - 1.0;
    let ndc_y = 1.0 - (win_px.y / text_u.win_size.y) * 2.0;

    let center = (inst.rect_px.xy + inst.rect_px.zw) * 0.5;
    let half_size = (inst.rect_px.zw - inst.rect_px.xy) * 0.5;

    var out: UiVsOut;
    out.pos = vec4<f32>(ndc_x, ndc_y, 0.0, 1.0);
    out.local_px = px - center;
    out.half_size = half_size;
    out.color_a = inst.color_a;
    out.color_b = inst.color_b;
    out.border_color = inst.border_color;
    out.params = inst.params;
    out.t_x = clamp((px.x - inst.rect_px.x) / max(1.0, inst.rect_px.z - inst.rect_px.x), 0.0, 1.0);
    return out;
}

fn sd_round_box(p: vec2<f32>, b: vec2<f32>, r: f32) -> f32 {
    let rr = min(r, min(b.x, b.y));
    let q = abs(p) - b + vec2<f32>(rr, rr);
    return min(max(q.x, q.y), 0.0) + length(max(q, vec2<f32>(0.0))) - rr;
}

@fragment
fn fs_ui(in: UiVsOut) -> @location(0) vec4<f32> {
    let d = sd_round_box(in.local_px, in.half_size, in.params.x);
    let outer_cov = smoothstep(0.75, -0.75, d);
    let border_w = in.params.y;
    let inner_cov = smoothstep(0.75, -0.75, d + border_w);

    let fill_col = mix(in.color_a, in.color_b, in.t_x);
    let rgb = mix(in.border_color.rgb, fill_col.rgb, inner_cov);
    let a = mix(in.border_color.a, fill_col.a, inner_cov) * outer_cov;

    if text_u.premultiplied > 0.5 {
        return vec4<f32>(rgb * a, a);
    }
    return vec4<f32>(rgb, a);
}
