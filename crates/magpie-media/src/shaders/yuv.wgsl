// Quad vertex shader and fragment shader for planar YUV textures,
// driven by the ShaderUniforms uniform block.
//
// The vertex positions the quad strictly inside
// rect_origin_px..rect_origin_px + rect_size_px, mapped to clip space
// over viewport_size_px. Pixels outside that rect (letterbox bars)
// render as bg_color.

struct ShaderUniforms {
    format: u32,
    color_range: u32,
    color_matrix: u32,
    corner_radius_px: f32,
    rect_origin_px: vec2<f32>,
    rect_size_px: vec2<f32>,
    viewport_size_px: vec2<f32>,
    uv_scale: vec2<f32>,
    bg_color: vec4<f32>,
    convert_srgb_to_linear: u32,
    _pad: vec3<u32>,
}

@group(0) @binding(0) var<uniform> params: ShaderUniforms;
@group(0) @binding(1) var y_tex: texture_2d<f32>;
@group(0) @binding(2) var u_or_uv_tex: texture_2d<f32>;
@group(0) @binding(3) var v_tex: texture_2d<f32>;
@group(0) @binding(4) var tex_sampler: sampler;

struct VertexOut {
    @builtin(position) position: vec4<f32>,
    @location(0) uv: vec2<f32>,
}

/// Converts a viewport-space point to clip space.
fn viewport_to_clip(vx: f32, vy: f32) -> vec2<f32> {
    let pos = vec2<f32>(
        2.0 * (vx / params.viewport_size_px.x) - 1.0,
        1.0 - 2.0 * (vy / params.viewport_size_px.y),
    );
    return pos;
}

@vertex
fn vs_main(@builtin(vertex_index) vi: u32) -> VertexOut {
    // Quad corners in viewport space, then mapped to clip space.
    let origin = params.rect_origin_px;
    let size = params.rect_size_px;
    let c0 = viewport_to_clip(origin.x, origin.y);
    let c1 = viewport_to_clip(origin.x + size.x, origin.y);
    let c2 = viewport_to_clip(origin.x + size.x, origin.y + size.y);
    let c3 = viewport_to_clip(origin.x, origin.y + size.y);
    var out: VertexOut;
    out.position = vec4<f32>(0.0, 0.0, 0.0, 1.0);
    out.uv = vec2<f32>(0.0, 0.0);
    if (vi == 0u) {
        out.position = vec4<f32>(c0.x, c0.y, 0.0, 1.0);
        out.uv = vec2<f32>(0.0, 0.0);
    } else if (vi == 1u) {
        out.position = vec4<f32>(c1.x, c1.y, 0.0, 1.0);
        out.uv = vec2<f32>(1.0, 0.0);
    } else if (vi == 2u) {
        out.position = vec4<f32>(c2.x, c2.y, 0.0, 1.0);
        out.uv = vec2<f32>(1.0, 1.0);
    } else {
        out.position = vec4<f32>(c3.x, c3.y, 0.0, 1.0);
        out.uv = vec2<f32>(0.0, 1.0);
    }
    return out;
}

/// Decodes an sRGB-encoded value (0..=1) to linear light, mirroring
/// `srgb_to_linear` in `math.rs`.
fn srgb_to_linear(c: f32) -> f32 {
    if (c <= 0.04045) {
        return c / 12.92;
    }
    return pow((c + 0.055) / 1.055, 2.4);
}

/// Coverage of the video rect with the configured corner radius.
///
/// When `radius <= 0.0` this is a sharp rect: 1 inside, 0 outside.
/// When `radius > 0.0` this is a simplified signed-distance approximation:
/// 1 inside the rect bounds, 0 outside, with a transition band of width
/// `radius` around the rect boundary.
fn rounded_rect_alpha(x: f32, y: f32, origin: vec2<f32>, size: vec2<f32>, radius: f32) -> f32 {
    let inside = (x >= origin.x && x <= origin.x + size.x && y >= origin.y && y <= origin.y + size.y);
    let dx = select(x < origin.x, origin.x - x, select(x > origin.x + size.x, x - (origin.x + size.x), 0.0));
    let dy = select(y < origin.y, origin.y - y, select(y > origin.y + size.y, y - (origin.y + size.y), 0.0));
    let alpha = select(inside || (dx <= radius && dy <= radius), 1.0, 0.0);
    return alpha;
}

/// Samples the planes at the uv spanning the video rect and converts
/// YUV to the shader color (sRGB-encoded per `math.rs` convention).
fn video_color(uv: vec2<f32>) -> vec4<f32> {
    // Sample the Y plane.
    let y_tx = floor(uv.x * y_tex.width);
    let y_ty = floor(uv.y * y_tex.height);
    let y_texel = textureSample(y_tex, tex_sampler, vec2<f32>(y_tx, y_ty));
    // Sample U from u_or_uv_tex. V comes from v_tex for Yuv420p and
    // from the same interleaved texel for Nv12.
    let u_tx = floor(uv.x * u_or_uv_tex.width);
    let u_ty = floor(uv.y * u_or_uv_tex.height);
    let u_texel = textureSample(u_or_uv_tex, tex_sampler, vec2<f32>(u_tx, u_ty));
    let v_tx = floor(uv.x * v_tex.width);
    let v_ty = floor(uv.y * v_tex.height);
    let v_texel = textureSample(v_tex, tex_sampler, vec2<f32>(v_tx, v_ty));
    let u = u_texel.x;
    let v = select(params.format == 0u, v_texel.x, u_texel.y);
    // Range expansion: limited range offsets Y by 16/255 and scales the
    // chroma offset by 255/224; full range centers chroma on 0.5.
    let y_limited = (y_texel.x - 16.0 / 255.0) * (255.0 / 219.0);
    let y_full = y_texel.x;
    let y_lin = select(params.color_range == 0u, y_limited, y_full);
    let u_limited = (u - 128.0 / 255.0) * (255.0 / 224.0);
    let u_full = u - 0.5;
    let u_off = select(params.color_range == 0u, u_limited, u_full);
    let v_limited = (v - 128.0 / 255.0) * (255.0 / 224.0);
    let v_full = v - 0.5;
    let v_off = select(params.color_range == 0u, v_limited, v_full);
    // Color matrix (BT.709 default).
    let r_bt709 = y_lin + 1.5748 * v_off;
    let r_bt601 = y_lin + 1.402 * v_off;
    let r = select(params.color_matrix == 0u, r_bt709, r_bt601);
    let g_bt709 = y_lin - 0.1873 * u_off - 0.4681 * v_off;
    let g_bt601 = y_lin - 0.344136 * u_off - 0.714136 * v_off;
    let g = select(params.color_matrix == 0u, g_bt709, g_bt601);
    let b_bt709 = y_lin + 1.8558 * u_off;
    let b_bt601 = y_lin + 1.772 * u_off;
    let b = select(params.color_matrix == 0u, b_bt709, b_bt601);
    // Clamp to [0,1] and apply the optional srgb_to_linear decode.
    var color = vec4<f32>(clamp(r, 0.0, 1.0), clamp(g, 0.0, 1.0), clamp(b, 0.0, 1.0), 1.0);
    if (params.convert_srgb_to_linear != 0u) {
        color = vec4<f32>(srgb_to_linear(color.x), srgb_to_linear(color.y), srgb_to_linear(color.z), 1.0);
    }
    return color;
}

@fragment
fn fs_main(@builtin(position) clip_pos: vec4<f32>) -> @location(0) vec4<f32> {
    // Map the clip-space fragment position back to viewport space.
    let clip = clip_pos.xy;
    let vx = (clip.x * 0.5 + 0.5) * params.viewport_size_px.x;
    let vy = (1.0 - clip.y * 0.5) * params.viewport_size_px.y;
    let origin = params.rect_origin_px;
    let size = params.rect_size_px;
    // The video rect occupies origin..origin+size; letterbox bars outside.
    let in_rect = (vx >= origin.x && vx <= origin.x + size.x) && (vy >= origin.y && vy <= origin.y + size.y);
    // UV spanning the video rect, scaled by uv_scale.
    let uv = vec2<f32>((vx - origin.x) / size.x, (vy - origin.y) / size.y) * params.uv_scale;
    let uv_c = vec2<f32>(clamp(uv.x, 0.0, 1.0), clamp(uv.y, 0.0, 1.0));
    var color: vec4<f32> = params.bg_color;
    if (in_rect) {
        color = video_color(uv_c);
    }
    // Corner radius blending; radius 0.0 gives the sharp rect.
    let alpha = rounded_rect_alpha(vx, vy, origin, size, params.corner_radius_px);
    return mix(color, params.bg_color, alpha);
}
