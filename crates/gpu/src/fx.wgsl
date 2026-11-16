// FilmCraft GPU effect stage: the standard effects of `filmcraft_render::gpufx::FxOp`, one
// compute pass each, reading the working image (`src`, linear premultiplied RGBA f32) and writing
// the next one (`dst`). The math mirrors `FxOp::apply` (the CPU reference) operation by
// operation; parameters arrive evaluated (keyframes, defaults and clamps applied on the CPU).

struct U {
    i0: vec4<u32>,  // op, width, height, unused
    i1: vec4<u32>,  // integer parameters (box radius, repeat, steps, channel, rect…)
    p0: vec4<f32>,
    p1: vec4<f32>,
    p2: vec4<f32>,
    p3: vec4<f32>,
    p4: vec4<f32>,
    p5: vec4<f32>,
    p6: vec4<f32>,
    p7: vec4<f32>,
};

@group(0) @binding(0) var<uniform> u: U;
@group(0) @binding(1) var src: texture_2d<f32>;
@group(0) @binding(2) var dst: texture_storage_2d<rgba32float, write>;
// Unsharp Mask: the image before blurring.
@group(0) @binding(3) var aux: texture_2d<f32>;
// Skin Smooth: two more images a pass reads. Color Grading: aux is its curve table, aux2 a 3D LUT.
@group(0) @binding(4) var aux2: texture_2d<f32>;
@group(0) @binding(5) var aux3: texture_2d<f32>;

const OP_BRIGHTNESS_CONTRAST: u32 = 1u;
const OP_PROC_AMP: u32 = 2u;
const OP_TINT: u32 = 3u;
const OP_BLACK_WHITE: u32 = 4u;
const OP_COLOR_BALANCE: u32 = 5u;
const OP_LEAVE_COLOR: u32 = 6u;
const OP_CHANGE_TO_COLOR: u32 = 7u;
const OP_COLOR_PASS: u32 = 8u;
const OP_GAMMA: u32 = 9u;
const OP_LEVELS: u32 = 10u;
const OP_EXTRACT: u32 = 11u;
const OP_INVERT: u32 = 12u;
const OP_INVERT_ALPHA: u32 = 13u;
const OP_POSTERIZE: u32 = 14u;
const OP_ASC_CDL: u32 = 15u;
const OP_CHANNEL_MIX: u32 = 16u;
const OP_COLOR_REPLACE: u32 = 17u;
const OP_ALPHA_ADJUST: u32 = 18u;
const OP_VIGNETTE: u32 = 19u;
const OP_BOX: u32 = 20u;
const OP_DIRECTIONAL: u32 = 22u;
const OP_UNSHARP: u32 = 23u;
const OP_CROP: u32 = 24u;
const OP_RESAMPLE: u32 = 25u;
const OP_HFLIP: u32 = 26u;
const OP_VFLIP: u32 = 27u;
const OP_MIRROR: u32 = 28u;
const OP_OFFSET: u32 = 29u;
const OP_VIDEO_LIMITER: u32 = 30u;
const OP_LUMETRI: u32 = 31u;
const OP_BOKEH_DOWN: u32 = 32u;
const OP_BOKEH_BOOST: u32 = 33u;
const OP_BOKEH: u32 = 34u;
const OP_BOKEH_UP: u32 = 35u;
const OP_THREE_WAY: u32 = 36u;
const OP_GRAIN: u32 = 37u;
const OP_SKIN_PREP_A: u32 = 38u;
const OP_SKIN_PREP_B: u32 = 39u;
const OP_SKIN_COEF: u32 = 40u;
const OP_SKIN_BOX: u32 = 42u;
const OP_SKIN_MATTE: u32 = 43u;
const OP_SKIN_COMPOSE: u32 = 44u;
const OP_SKIN_FINAL: u32 = 45u;
const OP_LUMETRI_ADV: u32 = 46u;
const OP_HSL_KEY: u32 = 47u;
const OP_HSL_APPLY: u32 = 48u;

fn size() -> vec2<i32> {
    return vec2<i32>(i32(u.i0.y), i32(u.i0.z));
}

fn ld(p: vec2<i32>) -> vec4<f32> {
    return textureLoad(src, p, 0);
}

// `Image::get_or_clear`
fn ld_or_clear(p: vec2<i32>) -> vec4<f32> {
    let s = size();
    if p.x < 0 || p.y < 0 || p.x >= s.x || p.y >= s.y {
        return vec4(0.0);
    }
    return textureLoad(src, p, 0);
}

// `Image::sample_bilinear`: pixel centres at +0.5, transparent outside.
fn sample_bilinear(x: f32, y: f32) -> vec4<f32> {
    let fx = x - 0.5;
    let fy = y - 0.5;
    let x0 = floor(fx);
    let y0 = floor(fy);
    let tx = fx - x0;
    let ty = fy - y0;
    let i = vec2<i32>(i32(x0), i32(y0));
    let a = ld_or_clear(i);
    let b = ld_or_clear(i + vec2(1, 0));
    let c = ld_or_clear(i + vec2(0, 1));
    let d = ld_or_clear(i + vec2(1, 1));
    let top = a + (b - a) * tx;
    let bot = c + (d - c) * tx;
    return top + (bot - top) * ty;
}

// `Image::sample_bilinear_clamped`
fn sample_clamped(x: f32, y: f32) -> vec4<f32> {
    let s = size();
    let fx = clamp(x - 0.5, 0.0, f32(s.x) - 1.0);
    let fy = clamp(y - 0.5, 0.0, f32(s.y) - 1.0);
    let x0 = i32(floor(fx));
    let y0 = i32(floor(fy));
    let x1 = min(x0 + 1, s.x - 1);
    let y1 = min(y0 + 1, s.y - 1);
    let tx = fx - f32(x0);
    let ty = fy - f32(y0);
    let a = ld(vec2(x0, y0));
    let b = ld(vec2(x1, y0));
    let c = ld(vec2(x0, y1));
    let d = ld(vec2(x1, y1));
    let top = a + (b - a) * tx;
    let bot = c + (d - c) * tx;
    return top + (bot - top) * ty;
}

// ---- Bokeh Blur works on the top-left `r` pixels of the textures (the halved image)

// `Image::get_clamped` within `r`
fn ld_in(p: vec2<i32>, r: vec2<i32>) -> vec4<f32> {
    return textureLoad(src, clamp(p, vec2(0), r - 1), 0);
}

// `Image::get_or_clear` within `r`
fn ld_or_clear_in(p: vec2<i32>, r: vec2<i32>) -> vec4<f32> {
    if p.x < 0 || p.y < 0 || p.x >= r.x || p.y >= r.y {
        return vec4(0.0);
    }
    return textureLoad(src, p, 0);
}

// `Image::sample_bilinear` within `r`
fn sample_bilinear_in(x: f32, y: f32, r: vec2<i32>) -> vec4<f32> {
    let fx = x - 0.5;
    let fy = y - 0.5;
    let x0 = floor(fx);
    let y0 = floor(fy);
    let tx = fx - x0;
    let ty = fy - y0;
    let i = vec2<i32>(i32(x0), i32(y0));
    let a = ld_or_clear_in(i, r);
    let b = ld_or_clear_in(i + vec2(1, 0), r);
    let c = ld_or_clear_in(i + vec2(0, 1), r);
    let d = ld_or_clear_in(i + vec2(1, 1), r);
    let top = a + (b - a) * tx;
    let bot = c + (d - c) * tx;
    return top + (bot - top) * ty;
}

// Bokeh Blur's passes (`vfx::bokeh`); i1.xy = the size of the image they read.
fn bokeh(op: u32, p: vec2<i32>) -> vec4<f32> {
    let r = vec2<i32>(i32(u.i1.x), i32(u.i1.y));
    switch op {
        case OP_BOKEH_DOWN: {
            // `Image::downsample2`: the mean of each 2x2 block (edge-clamped)
            let o = max(r / 2, vec2(1));
            if p.x >= o.x || p.y >= o.y {
                return vec4(0.0);
            }
            let q = p * 2;
            return (ld_in(q, r) + ld_in(q + vec2(1, 0), r) + ld_in(q + vec2(0, 1), r) + ld_in(q + vec2(1, 1), r)) * 0.25;
        }
        case OP_BOKEH_BOOST: {
            if p.x >= r.x || p.y >= r.y {
                return vec4(0.0);
            }
            let o = ld(p);
            if o.a <= 1e-6 {
                return o;
            }
            let l = luma709(enc(o.rgb / o.a));
            let k = 1.0 + u.p0.x * smoothstep_fx(u.p0.y, 1.0, l);
            return vec4(o.rgb * k, o.a);
        }
        case OP_BOKEH: {
            // the iris gather through its kernel (`vfx::bokeh_kernel`): i1.z entries in aux,
            // 64 a row, each (dx, dy, weight); the reads edge-clamped within the halved image
            if p.x >= r.x || p.y >= r.y {
                return vec4(0.0);
            }
            var acc = vec4(0.0);
            for (var k = 0u; k < u.i1.z; k++) {
                let c = textureLoad(aux, vec2(i32(k % 64u), i32(k / 64u)), 0);
                acc += ld_in(p + vec2<i32>(c.xy), r) * c.z;
            }
            return acc;
        }
        default: {
            // OP_BOKEH_UP: `Image::transformed` by the scale back to the whole image
            let pc = vec2<f32>(p) + 0.5;
            let uu = u.p0.x * pc.x + u.p0.z;
            let vv = u.p0.y * pc.y + u.p0.w;
            if uu < -1.0 || vv < -1.0 || uu > f32(r.x) + 1.0 || vv > f32(r.y) + 1.0 {
                return vec4(0.0);
            }
            return sample_bilinear_in(uu, vv, r);
        }
    }
}

// ---- colour helpers (`filmcraft_color`, `effects::enc` / `dec`)

fn linear_to_srgb1(v: f32) -> f32 {
    if v <= 0.0031308 {
        return v * 12.92;
    }
    return 1.055 * pow(v, 1.0 / 2.4) - 0.055;
}

fn srgb_to_linear1(v: f32) -> f32 {
    if v <= 0.04045 {
        return v / 12.92;
    }
    return pow((v + 0.055) / 1.055, 2.4);
}

fn enc(c: vec3<f32>) -> vec3<f32> {
    let m = max(c, vec3(0.0));
    return vec3(linear_to_srgb1(m.x), linear_to_srgb1(m.y), linear_to_srgb1(m.z));
}

fn dec(c: vec3<f32>) -> vec3<f32> {
    let m = clamp(c, vec3(0.0), vec3(1.0));
    return vec3(srgb_to_linear1(m.x), srgb_to_linear1(m.y), srgb_to_linear1(m.z));
}

fn luma709(c: vec3<f32>) -> f32 {
    return 0.2126 * c.x + 0.7152 * c.y + 0.0722 * c.z;
}

// `f32::powf` for x >= 0 (WGSL leaves pow(0, y) undefined).
fn powf(x: f32, y: f32) -> f32 {
    if x == 0.0 {
        if y == 0.0 {
            return 1.0;
        }
        if y > 0.0 {
            return 0.0;
        }
        return 3.0e38;
    }
    return pow(x, y);
}

// `f32::round`: halves away from zero (WGSL `round` rounds them to even).
fn round_away(x: f32) -> f32 {
    let a = abs(x);
    let f = floor(a);
    let r = select(f, f + 1.0, a - f >= 0.5);
    return select(r, -r, x < 0.0);
}

// `rem_euclid(1.0)`
fn fract_euclid(x: f32) -> f32 {
    return x - floor(x);
}

// `vfx::smoothstep` (not WGSL's: a degenerate edge pair divides by 1e-6)
fn smoothstep_fx(e0: f32, e1: f32, x: f32) -> f32 {
    let t = clamp((x - e0) / max(e1 - e0, 1e-6), 0.0, 1.0);
    return t * t * (3.0 - 2.0 * t);
}

fn rgb_to_hsl(c: vec3<f32>) -> vec3<f32> {
    let r = c.x; let g = c.y; let b = c.z;
    let mx = max(max(r, g), b);
    let mn = min(min(r, g), b);
    let l = (mx + mn) / 2.0;
    if abs(mx - mn) < 1e-7 {
        return vec3(0.0, 0.0, l);
    }
    let d = mx - mn;
    var s: f32;
    if l > 0.5 {
        s = d / (2.0 - mx - mn);
    } else {
        s = d / (mx + mn);
    }
    var h: f32;
    if mx == r {
        h = (g - b) / d + select(0.0, 6.0, g < b);
    } else if mx == g {
        h = (b - r) / d + 2.0;
    } else {
        h = (r - g) / d + 4.0;
    }
    return vec3(h / 6.0, s, l);
}

fn hsl_channel(p: f32, q: f32, t0: f32) -> f32 {
    let t = fract_euclid(t0);
    if t < 1.0 / 6.0 {
        return p + (q - p) * 6.0 * t;
    }
    if t < 0.5 {
        return q;
    }
    if t < 2.0 / 3.0 {
        return p + (q - p) * (2.0 / 3.0 - t) * 6.0;
    }
    return p;
}

fn hsl_to_rgb(h: f32, s: f32, l: f32) -> vec3<f32> {
    if s <= 0.0 {
        return vec3(l);
    }
    var q: f32;
    if l < 0.5 {
        q = l * (1.0 + s);
    } else {
        q = l + s - l * s;
    }
    let p = 2.0 * l - q;
    return vec3(hsl_channel(p, q, h + 1.0 / 3.0), hsl_channel(p, q, h), hsl_channel(p, q, h - 1.0 / 3.0));
}

fn linear_to_enc_limiter(v: f32) -> f32 {
    if v <= 1.0 {
        return linear_to_srgb1(max(v, 0.0));
    }
    return 1.0 + (v - 1.0) / 2.4;
}

fn enc_to_linear_limiter(v: f32) -> f32 {
    if v <= 1.0 {
        return srgb_to_linear1(max(v, 0.0));
    }
    return 1.0 + (v - 1.0) * 2.4;
}

fn knee_limiter(v: f32, max_val: f32, comp: f32) -> f32 {
    let k = max_val * (1.0 - comp);
    if comp <= 0.0 || v <= k {
        return min(v, max_val);
    }
    let r = max_val - k;
    return k + r * (1.0 - exp(-(v - k) / r));
}

fn to_rgb_709(y: f32, cb: f32, cr: f32) -> vec3<f32> {
    let kr = 0.2126;
    let kb = 0.0722;
    let kg = 1.0 - kr - kb;
    let r = y + 2.0 * (1.0 - kr) * cr;
    let b = y + 2.0 * (1.0 - kb) * cb;
    let g = (y - kr * r - kb * b) / kg;
    return vec3(r, g, b);
}

fn limit_video(v: vec3<f32>, max_val: f32, comp: f32, axis: u32) -> vec3<f32> {
    let kr = 0.2126;
    let kb = 0.0722;
    let kg = 1.0 - kr - kb;
    var y = kr * v.x + kg * v.y + kb * v.z;
    var cb = (v.z - y) / (2.0 * (1.0 - kb));
    var cr = (v.x - y) / (2.0 * (1.0 - kr));

    if axis != 1u {
        y = knee_limiter(max(y, 0.0), max_val, comp);
    }

    if axis != 0u {
        let rgb = to_rgb_709(y, cb, cr);
        var s = 1.0;
        let d = rgb - vec3(y);

        if rgb.x > max_val && d.x > 1e-6 {
            s = min(s, max((max_val - y) / d.x, 0.0));
        }
        if rgb.x < 0.0 && d.x < -1e-6 {
            s = min(s, max(y / (-d.x), 0.0));
        }

        if rgb.y > max_val && d.y > 1e-6 {
            s = min(s, max((max_val - y) / d.y, 0.0));
        }
        if rgb.y < 0.0 && d.y < -1e-6 {
            s = min(s, max(y / (-d.y), 0.0));
        }

        if rgb.z > max_val && d.z > 1e-6 {
            s = min(s, max((max_val - y) / d.z, 0.0));
        }
        if rgb.z < 0.0 && d.z < -1e-6 {
            s = min(s, max(y / (-d.z), 0.0));
        }

        if axis == 3u && s < 1.0 - 1e-4 {
            s = min(knee_limiter(s, 1.0, max(comp, 0.03)), 1.0);
        }
        cb *= s;
        cr *= s;
    }

    let out_rgb = to_rgb_709(y, cb, cr);
    return clamp(out_rgb, vec3(0.0), vec3(max_val));
}

// ---- per-pixel colour effects on straight colour (`Image::map_rgb`)

fn color_op(op: u32, c: vec3<f32>) -> vec3<f32> {
    switch op {
        case OP_BRIGHTNESS_CONTRAST: {
            let br = u.p0.x; let co = u.p0.y;
            return dec((enc(c) - 0.5) * co + 0.5 + br);
        }
        case OP_PROC_AMP: {
            let br = u.p0.x; let co = u.p0.y; let hue = u.p0.z; let sat = u.p0.w;
            var hsl = rgb_to_hsl(enc(c));
            hsl.x = fract_euclid(hsl.x + hue);
            hsl.y = clamp(hsl.y * sat, 0.0, 1.0);
            return dec((hsl_to_rgb(hsl.x, hsl.y, hsl.z) - 0.5) * co + 0.5 + br);
        }
        case OP_TINT: {
            let bl = u.p0.xyz; let wh = u.p1.xyz; let amt = u.p0.w;
            let l = linear_to_srgb1(max(luma709(c), 0.0));
            let t = bl + (wh - bl) * l;
            let e = enc(c);
            return dec(e + (t - e) * amt);
        }
        case OP_BLACK_WHITE: {
            return vec3(luma709(c));
        }
        case OP_COLOR_BALANCE: {
            let e = enc(c);
            let l = 0.2126 * e.x + 0.7152 * e.y + 0.0722 * e.z;
            let ws = (1.0 - l) * (1.0 - l);
            let wh = l * l;
            let wm = 1.0 - ws - wh;
            var o = e + u.p0.xyz * ws + u.p1.xyz * max(wm, 0.0) + u.p2.xyz * wh;
            if u.i1.x != 0u {
                let l2 = 0.2126 * o.x + 0.7152 * o.y + 0.0722 * o.z;
                o = o + (l - l2);
            }
            return dec(o);
        }
        case OP_THREE_WAY: {
            if u.i1.x != 0u {
                return c;
            }
            let e = enc(c);
            let l = 0.2126 * e.x + 0.7152 * e.y + 0.0722 * e.z;
            let ts = clamp((l - u.p3.x) / max(u.p3.y - u.p3.x, 1e-4), 0.0, 1.0);
            let th = clamp((l - u.p3.z) / max(u.p3.w - u.p3.z, 1e-4), 0.0, 1.0);
            var ws = 1.0 - ts * ts * (3.0 - 2.0 * ts);
            var wh = th * th * (3.0 - 2.0 * th);
            var wm = max(1.0 - ws - wh, 0.0);
            let total = ws + wm + wh;
            ws = ws / total;
            wh = wh / total;
            wm = wm / total;
            let lvl = u.p0.w * ws + u.p1.w * wm + u.p2.w * wh;
            let o = e + u.p0.xyz * ws + u.p1.xyz * wm + u.p2.xyz * wh + vec3(lvl);
            let l2 = 0.2126 * o.x + 0.7152 * o.y + 0.0722 * o.z;
            // no upper clamp: HDR values keep their headroom
            let r = max(vec3(l2) + (o - vec3(l2)) * u.p4.x, vec3(0.0));
            return vec3(srgb_to_linear1(r.x), srgb_to_linear1(r.y), srgb_to_linear1(r.z));
        }
        case OP_LEAVE_COLOR: {
            let amt = u.p0.x; let kh = u.p0.y; let tol = u.p0.z; let soft = u.p0.w;
            let h = rgb_to_hsl(enc(c)).x;
            let d = min(abs(h - kh), 1.0 - abs(h - kh)) * 2.0;
            let keep = 1.0 - clamp((d - tol) / soft, 0.0, 1.0);
            let l = luma709(c);
            let k = amt * (1.0 - keep);
            return c + (l - c) * k;
        }
        case OP_CHANGE_TO_COLOR: {
            let fh = u.p0.x; let th = u.p0.y; let tol = u.p0.z; let soft = u.p0.w;
            var hsl = rgb_to_hsl(enc(c));
            let d = min(abs(hsl.x - fh), 1.0 - abs(hsl.x - fh));
            let w = 1.0 - clamp((d - tol) / soft, 0.0, 1.0);
            hsl.x = fract_euclid(hsl.x + (th - fh) * w);
            return dec(hsl_to_rgb(hsl.x, hsl.y, hsl.z));
        }
        case OP_COLOR_PASS: {
            let e = enc(c);
            let k = e - u.p0.xyz;
            let d = sqrt(k.x * k.x + k.y * k.y + k.z * k.z);
            let passes = (d <= u.p0.w * 1.2) != (u.i1.x != 0u);
            if passes {
                return c;
            }
            return vec3(luma709(c));
        }
        case OP_GAMMA: {
            let e = enc(c);
            let g = u.p0.x;
            return dec(vec3(powf(max(e.x, 0.0), g), powf(max(e.y, 0.0), g), powf(max(e.z, 0.0), g)));
        }
        case OP_LEVELS: {
            let ib = u.p0.x; let iw = u.p0.y; let ob = u.p0.z; let ow = u.p0.w; let g = u.p1.x;
            let v = clamp((enc(c) - ib) / (iw - ib), vec3(0.0), vec3(1.0));
            return dec(ob + vec3(powf(v.x, g), powf(v.y, g), powf(v.z, g)) * (ow - ob));
        }
        case OP_EXTRACT: {
            let lo = u.p0.x; let hi = u.p0.y; let soft = u.p0.z;
            let l = linear_to_srgb1(max(luma709(c), 0.0));
            // Hard cutoffs avoid both division by zero and an artificial narrow fade
            // that amplifies transfer-function rounding relative to the CPU reference.
            var inside = select(0.0, 1.0, l > lo && l < hi);
            if soft > 0.0 {
                inside = min(clamp((l - lo) / soft, 0.0, 1.0), clamp((hi - l) / soft, 0.0, 1.0));
            }
            return vec3(select(inside, 1.0 - inside, u.i1.x != 0u));
        }
        case OP_INVERT: {
            let ch = u.i1.x;
            let blend = u.p0.x;
            let e = enc(c);
            var o = e;
            if ch == 0u || ch == 1u { o.x = 1.0 - e.x; }
            if ch == 0u || ch == 2u { o.y = 1.0 - e.y; }
            if ch == 0u || ch == 3u { o.z = 1.0 - e.z; }
            return dec(o + (e - o) * blend);
        }
        case OP_POSTERIZE: {
            let n = u.p0.x;
            let e = enc(c) * n;
            return dec(vec3(round_away(e.x), round_away(e.y), round_away(e.z)) / n);
        }
        case OP_ASC_CDL: {
            let e = enc(c);
            let s = u.p0.xyz; let o = u.p1.xyz; let pw = max(u.p2.xyz, vec3(0.0)); let sat = u.p0.w;
            let q = clamp(e * s + o, vec3(0.0), vec3(1.0));
            let v = vec3(powf(q.x, pw.x), powf(q.y, pw.y), powf(q.z, pw.z));
            let l = luma709(v);
            return dec(clamp(l + sat * (v - l), vec3(0.0), vec3(1.0)));
        }
        case OP_CHANNEL_MIX: {
            let v = enc(c);
            let r = u.p0; let g = u.p1; let b = u.p2;
            return dec(clamp(vec3(r.x * v.x + r.y * v.y + r.z * v.z + r.w, g.x * v.x + g.y * v.y + g.z * v.z + g.w, b.x * v.x + b.y * v.y + b.z * v.z + b.w), vec3(0.0), vec3(1.0)));
        }
        case OP_COLOR_REPLACE: {
            let v = enc(c);
            let t = u.p0.xyz; let sim = u.p0.w;
            let dd = v - t;
            let d = sqrt(dd.x * dd.x + dd.y * dd.y + dd.z * dd.z);
            let k = 1.0 - smoothstep_fx(sim * 0.85, max(sim, 1e-4), d);
            if k <= 0.0 {
                return c;
            }
            var repl = u.p1.xyz;
            if u.i1.x == 0u {
                let rh = u.p2.xyz;
                repl = hsl_to_rgb(rh.x, rh.y, rgb_to_hsl(v).z);
            }
            return dec(v + (repl - v) * k);
        }
        default: {
            return c;
        }
    }
}

// ---- Color Grading's LUTs, curves, wheels and HSL Secondary (`effects::Advanced`, `effects::Hsl`)

// One node of the LUT texture (`fx.rs` lut_texture): (r, g, b) at x = r + (b % cols) * size, y = g + (b / cols) * size.
fn lut_at(r: i32, g: i32, b: i32, n: i32, cols: i32) -> vec3<f32> {
    return textureLoad(aux2, vec2<i32>(r + (b % cols) * n, g + (b / cols) * n), 0).xyz;
}

// `Lut3d::apply`: tetrahedral interpolation over the LUT's domain. `size_u` nodes per side, `cols_u` slabs per row.
fn lut_apply(c: vec3<f32>, size_u: u32, cols_u: u32, dmin: vec3<f32>, dmax: vec3<f32>) -> vec3<f32> {
    let n = i32(size_u);
    let cols = i32(cols_u);
    let t = clamp((c - dmin) / (dmax - dmin), vec3(0.0), vec3(1.0)) * f32(n - 1);
    let i = min(vec3<i32>(t), vec3(n - 2));
    let f = t - vec3<f32>(i);
    let fr = f.x;
    let fg = f.y;
    let fb = f.z;
    let c000 = lut_at(i.x, i.y, i.z, n, cols);
    let c111 = lut_at(i.x + 1, i.y + 1, i.z + 1, n, cols);
    var ca: vec3<f32>;
    var cb: vec3<f32>;
    var w: vec4<f32>;
    if fr > fg {
        if fg > fb {
            ca = lut_at(i.x + 1, i.y, i.z, n, cols); cb = lut_at(i.x + 1, i.y + 1, i.z, n, cols); w = vec4(1.0 - fr, fr - fg, fg - fb, fb);
        } else if fr > fb {
            ca = lut_at(i.x + 1, i.y, i.z, n, cols); cb = lut_at(i.x + 1, i.y, i.z + 1, n, cols); w = vec4(1.0 - fr, fr - fb, fb - fg, fg);
        } else {
            ca = lut_at(i.x, i.y, i.z + 1, n, cols); cb = lut_at(i.x + 1, i.y, i.z + 1, n, cols); w = vec4(1.0 - fb, fb - fr, fr - fg, fg);
        }
    } else if fb > fg {
        ca = lut_at(i.x, i.y, i.z + 1, n, cols); cb = lut_at(i.x, i.y + 1, i.z + 1, n, cols); w = vec4(1.0 - fb, fb - fg, fg - fr, fr);
    } else if fb > fr {
        ca = lut_at(i.x, i.y + 1, i.z, n, cols); cb = lut_at(i.x, i.y + 1, i.z + 1, n, cols); w = vec4(1.0 - fg, fg - fb, fb - fr, fr);
    } else {
        ca = lut_at(i.x, i.y + 1, i.z, n, cols); cb = lut_at(i.x + 1, i.y + 1, i.z, n, cols); w = vec4(1.0 - fg, fg - fr, fr - fb, fb);
    }
    return w.x * c000 + w.y * ca + w.z * cb + w.w * c111;
}

// A curve of the table in `aux` (1024 entries per row), `Advanced::apply`'s `sample` for SDR.
fn curve_at(row: i32, x: f32) -> f32 {
    let q = clamp(x, 0.0, 1.0) * 1023.0;
    let i = i32(q);
    let j = min(i + 1, 1023);
    let a = textureLoad(aux, vec2<i32>(i, row), 0).x;
    let b = textureLoad(aux, vec2<i32>(j, row), 0).x;
    return a + (b - a) * (q - f32(i));
}

fn s_curve3(c: vec3<f32>, k: f32) -> vec3<f32> {
    let x = clamp(c, vec3(0.0), vec3(1.0));
    return x + (x * x * (vec3(3.0) - 2.0 * x) - x) * k;
}

// `effects::apply_look`: the procedural Looks, on display-encoded colour.
fn apply_look(look: u32, c: vec3<f32>) -> vec3<f32> {
    let l = luma709(c);
    switch look {
        case 1u: {
            return s_curve3(c + vec3(0.0, 0.08, 0.1) * (1.0 - l) + vec3(0.1, 0.04, -0.06) * l, 0.35);
        }
        case 2u: {
            let m = vec3(c.x * 1.06 + 0.02, c.y * 1.0 + 0.01, c.z * 0.9);
            return (m + (vec3(l) - m) * 0.15) * 0.94 + vec3(0.04);
        }
        case 3u: {
            return s_curve3(vec3(c.x * 0.9, c.y * 0.98, c.z * 1.1 + 0.02), 0.2);
        }
        case 4u: {
            return s_curve3(c + (vec3(l) - c) * 0.55, 0.6);
        }
        case 5u: {
            return vec3(0.08) + (c + (vec3(l) - c) * 0.25) * 0.84;
        }
        case 6u: {
            return s_curve3(vec3(l), 0.3);
        }
        case 7u: {
            return s_curve3(vec3(c.x * 1.1 + 0.03, c.y * 1.02 + 0.01, c.z * 0.82), 0.15);
        }
        case 8u: {
            return vec3(c.x * 0.75, c.y * 0.85, c.z * 1.15) * 0.8;
        }
        default: {
            return c;
        }
    }
}

// The stage after the basic pass: Look, Wheels, Curves, then the hue / saturation curves (`Advanced::apply`, SDR). i1: the
// curves present (bit i of the table's row i), the procedural Look, the Look LUT's size and slabs per row; p0.x the Look
// intensity, p0.y 1 with Wheels, p1..p3 the wheels (rgb, lightness), p6 / p7 the Look LUT's domain.
fn adv_op(c: vec3<f32>) -> vec3<f32> {
    var v = enc(c);
    let mask = u.i1.x;
    let look_k = u.p0.x;
    if u.i1.z != 0u {
        let lk = lut_apply(clamp(v, vec3(0.0), vec3(1.0)), u.i1.z, u.i1.w, u.p6.xyz, u.p7.xyz);
        v = v + (lk - v) * look_k;
    } else if u.i1.y > 0u {
        let lk = apply_look(u.i1.y, v);
        v = v + (lk - v) * look_k;
    }
    if u.p0.y > 0.5 {
        let l = clamp(luma709(v), 0.0, 1.0);
        let wsh = (1.0 - l) * (1.0 - l);
        let whi = l * l;
        let wmid = max(1.0 - wsh - whi, 0.0);
        v = v + (u.p1.xyz * 0.3 + vec3(u.p1.w * 0.3)) * wsh;
        v = v + (u.p2.xyz * 0.3 + vec3(u.p2.w * 0.3)) * wmid;
        v = v * (vec3(1.0) + (u.p3.xyz * 0.5 + vec3(u.p3.w * 0.5)) * whi);
    }
    if (mask & 1u) != 0u {
        v = vec3(curve_at(0, v.x), curve_at(0, v.y), curve_at(0, v.z));
    }
    if (mask & 2u) != 0u {
        v.x = curve_at(1, v.x);
    }
    if (mask & 4u) != 0u {
        v.y = curve_at(2, v.y);
    }
    if (mask & 8u) != 0u {
        v.z = curve_at(3, v.z);
    }
    if (mask & 0x1F0u) != 0u {
        let uu = clamp(v, vec3(0.0), vec3(1.0));
        var h = rgb_to_hsl(uu);
        let h0 = h.x;
        let s0 = h.y;
        let l0 = h.z;
        if (mask & 32u) != 0u {
            let t = h.x + (curve_at(5, h0) - 0.5);
            h.x = t - floor(t);
        }
        var sm = 1.0;
        if (mask & 16u) != 0u {
            sm = sm * (curve_at(4, h0) * 2.0);
        }
        if (mask & 128u) != 0u {
            sm = sm * (curve_at(7, l0) * 2.0);
        }
        if (mask & 256u) != 0u {
            sm = sm * (curve_at(8, s0) * 2.0);
        }
        h.y = clamp(h.y * sm, 0.0, 1.0);
        if (mask & 64u) != 0u {
            h.z = clamp(h.z + (curve_at(6, h0) - 0.5) * 0.5, 0.0, 1.0);
        }
        v = hsl_to_rgb(h.x, h.y, h.z);
    }
    return dec(v);
}

// HSL Secondary's key of one pixel's encoded colour (`effects::hsl_key`).
fn hsl_key(v: vec3<f32>, hc: f32, hr: f32, smin: f32, lmin: f32, lmax: f32, soft: f32) -> f32 {
    let h = rgb_to_hsl(v);
    let d = abs(h.x - hc);
    let dh = min(d, 1.0 - d);
    let mh = 1.0 - clamp((dh - hr / 2.0) / soft, 0.0, 1.0);
    let ms = clamp((h.y - smin) / soft, 0.0, 1.0);
    let ml = min(clamp((h.z - lmin) / soft, 0.0, 1.0), clamp((lmax - h.z) / soft, 0.0, 1.0));
    return mh * ms * ml;
}

fn lumetri_op(c0: vec3<f32>, p: vec2<i32>) -> vec3<f32> {
    let s = size();
    let creative_on = u.i1.x != 0u;
    let vignette_on = u.i1.y != 0u;

    // Input LUT, on the encoded picture, before the white balance (i1.zw: its size and slabs per row, 0: none)
    var c = c0;
    if u.i1.z != 0u {
        c = dec(lut_apply(clamp(enc(c0), vec3(0.0), vec3(1.0)), u.i1.z, u.i1.w, u.p6.xyz, u.p7.xyz));
    }

    // white balance + exposure in linear light
    let ge = u.p0.xyz;
    let lin = c * ge;
    var v = enc(lin);

    // whites / blacks: endpoints
    let b0 = u.p0.w;
    let w0 = u.p1.x;
    let denom = max(w0 - b0, 1e-3);
    v = (v - vec3(b0)) / denom;

    // highlights / shadows: luma-weighted lift/compress, hue preserving
    let sh_k = u.p1.y;
    let hl_k = u.p1.z;
    let l = luma709(v);
    let ws_val = clamp(1.0 - l, 0.0, 1.0);
    let ws = ws_val * ws_val * ws_val;
    let whl_val = clamp(l, 0.0, 1.0);
    let whl = whl_val * whl_val * whl_val;
    let nl = max(l + sh_k * ws + hl_k * whl, 0.0);
    // below a luma of 0.02 (LIFT_LUMA_FLOOR in effects.rs) the hue-preserving scale nl / l is held
    // at that luma's and the rest of the lift is added equally (lift_scale in effects.rs)
    var k = 1.0;
    if l > 1e-5 {
        k = min(nl / l, 1.0 + max(nl - l, 0.0) / 0.02);
    }
    let add = nl - max(l, 0.0) * k;
    v = v * k + vec3(add);

    // contrast: smooth S-curve around mid grey
    let contrast = u.p1.w;
    if abs(contrast) > 1e-4 {
        let k = 1.0 + contrast;
        let q = clamp(v, vec3(0.0), vec3(1.0));
        let sc = q * q * (vec3(3.0) - 2.0 * q);
        if k >= 1.0 {
            v = q + (sc - q) * (k - 1.0);
        } else {
            v = vec3(0.5) + (q - vec3(0.5)) * k;
        }
    }

    // faded film: lift blacks and compress
    let faded = u.p2.x;
    if faded > 0.0 {
        v = v * (1.0 - 0.25 * faded) + vec3(0.12 * faded);
    }

    // split tone
    if creative_on {
        let st_k = u.p4.xyz;
        let ht_k = u.p5.xyz;
        // Tint Balance (p3.w) moves the luma the two tints are weighed by
        let l2 = clamp(clamp(luma709(v), 0.0, 1.0) + 0.5 * u.p3.w, 0.0, 1.0);
        v = v + st_k * (1.0 - l2) + ht_k * l2;
    }

    // saturation & vibrance
    let sat = u.p2.y;
    let vib = u.p2.z;
    let l3 = luma709(v);
    let cur_sat = max(max(v.x, v.y), v.z) - min(min(v.x, v.y), v.z);
    let sat_mult = sat * (1.0 + vib * (1.0 - clamp(cur_sat, 0.0, 1.0)));
    v = vec3(l3) + (v - vec3(l3)) * sat_mult;

    // vignette
    let va = u.p2.w;
    if vignette_on && abs(va) > 1e-4 {
        let vmid = u.p3.x;
        let vfeather = u.p3.y;
        let vround_aspect = u.p3.z;
        let w = f32(s.x);
        let h = f32(s.y);
        let nx = (f32(p.x) / w - 0.5) * 2.0 * vround_aspect;
        let ny = (f32(p.y) / h - 0.5) * 2.0;
        let d = sqrt(nx * nx + ny * ny) / 1.4142135623730951;
        let edge = clamp((d - vmid * 0.9) / (max(vfeather, 0.01) * 0.9), 0.0, 1.0);
        let e2 = edge * edge * (3.0 - 2.0 * edge);
        let k = 1.0 + va * 0.2 * e2;
        if va < 0.0 {
            v = v * max(k, 0.0);
        } else {
            v = v + (vec3(1.0) - v) * (k - 1.0);
        }
    }

    return dec(v);
}

// One output pixel of every op but the running-sum box blur.
// ---- Film Grain (`gpufx::grain_*`): lattice noise from an integer hash, so the CPU and the GPU draw the same grain.

fn lowbias32(x_in: u32) -> u32 {
    var x = x_in;
    x = x ^ (x >> 16u);
    x = x * 0x7feb352du;
    x = x ^ (x >> 15u);
    x = x * 0x846ca68bu;
    x = x ^ (x >> 16u);
    return x;
}

fn grain_value(ix: i32, iy: i32, frame: u32, seed: u32, k: u32) -> f32 {
    let a = lowbias32((bitcast<u32>(ix) * 0x9E3779B1u) ^ (seed * 0x27D4EB2Fu));
    let b = lowbias32(a ^ (bitcast<u32>(iy) * 0x85EBCA6Bu));
    let h = lowbias32(b ^ (frame * 0xC2B2AE35u) ^ (k * 0x165667B1u));
    return (f32(h & 0xFFFFu) + f32(h >> 16u)) / 65535.0 * 2.4494897 - 2.4494897;
}

fn grain_lattice(x: f32, y: f32, cell: f32, frame: u32, seed: u32, k: u32) -> f32 {
    let qx = x / cell;
    let qy = y / cell;
    let fx = floor(qx);
    let fy = floor(qy);
    let tx = qx - fx;
    let ty = qy - fy;
    let sx = tx * tx * (3.0 - 2.0 * tx);
    let sy = ty * ty * (3.0 - 2.0 * ty);
    let ix = i32(fx);
    let iy = i32(fy);
    let v00 = grain_value(ix, iy, frame, seed, k);
    let v10 = grain_value(ix + 1, iy, frame, seed, k);
    let v01 = grain_value(ix, iy + 1, frame, seed, k);
    let v11 = grain_value(ix + 1, iy + 1, frame, seed, k);
    let top = v00 + (v10 - v00) * sx;
    let bot = v01 + (v11 - v01) * sx;
    return top + (bot - top) * sy;
}

fn grain_amp(uu: f32, resp: vec3<f32>) -> f32 {
    let ws = 1.0 - smoothstep_fx(0.0, 0.5, uu);
    let wh = smoothstep_fx(0.5, 1.0, uu);
    let wm = 1.0 - ws - wh;
    return (resp.x * ws + resp.y * wm + resp.z * wh) * smoothstep_fx(0.0, 0.03, uu) * (1.0 - smoothstep_fx(0.97, 1.0, uu));
}

fn grain_field(pc: vec2<f32>, k: u32) -> f32 {
    let cell = u.p0.y;
    let cell2 = u.p0.z;
    let w1 = u.p0.w;
    let w2 = u.p1.x;
    let norm = u.p1.y;
    let frame = u.i1.x;
    let seed = u.i1.y;
    var n = w1 * grain_lattice(pc.x, pc.y, cell, frame, seed, k);
    if w2 > 0.0 {
        n += w2 * grain_lattice(pc.x, pc.y, cell2, frame, seed, 4u + k);
    }
    return n * norm;
}

// ---- Skin Smooth (`vfx::retouch::skin_smooth_apply`, pass by pass).

// The straight sRGB colour of a pixel, zeros where there is no picture.
fn skin_enc_px(o: vec4<f32>) -> vec3<f32> {
    if o.a <= 1e-6 {
        return vec3(0.0);
    }
    return enc(clamp(o.rgb / o.a, vec3(0.0), vec3(1.0)));
}

fn skin_y(e: vec3<f32>) -> f32 {
    return 0.299 * e.x + 0.587 * e.y + 0.114 * e.z;
}

fn skin_ycc(e: vec3<f32>) -> vec3<f32> {
    let y = skin_y(e);
    return vec3(y, (e.z - y) * 0.564, (e.x - y) * 0.713);
}

fn skin_from_ycc(c: vec3<f32>) -> vec3<f32> {
    let r = c.x + c.z / 0.713;
    let b = c.x + c.y / 0.564;
    let g = (c.x - 0.299 * r - 0.114 * b) / 0.587;
    return vec3(r, g, b);
}

fn pixel(op: u32, p: vec2<i32>) -> vec4<f32> {
    let s = size();
    let pc = vec2<f32>(p) + 0.5;
    if op >= OP_BOKEH_DOWN && op <= OP_BOKEH_UP {
        return bokeh(op, p);
    }
    switch op {
        case OP_INVERT_ALPHA: {
            let o = ld(p);
            let a = o.a;
            let na = 1.0 - a;
            // (the CPU's threshold; `na / a` is only used when a > 1e-6)
            var k = 0.0;
            if a > 1e-6 {
                k = na / a;
            }
            let blend = u.p0.x;
            return vec4(o.rgb * k, na * (1.0 - blend) + a * blend);
        }
        case OP_ALPHA_ADJUST: {
            let o = ld(p);
            let c = select(o.rgb / o.a, vec3(0.0), o.a <= 1e-6);
            var a = select(o.a, 1.0, u.i1.x != 0u);
            if u.i1.y != 0u {
                a = 1.0 - a;
            }
            a = clamp(a * u.p0.x, 0.0, 1.0);
            if u.i1.z != 0u {
                return vec4(vec3(srgb_to_linear1(a)), 1.0);
            }
            return vec4(c * a, a);
        }
        case OP_BOX: {
            // one box pass along x (i1.z = 0) or y (1): mean over 2r+1 pixels, clamped to the
            // edge (repeat) or skipping pixels outside, as `effects::box_rows`
            let r = i32(u.i1.x);
            let repeat = u.i1.y != 0u;
            let vertical = u.i1.z != 0u;
            let n = select(s.x, s.y, vertical);
            let x = select(p.x, p.y, vertical);
            var acc = vec4(0.0);
            for (var i = x - r; i <= x + r; i++) {
                if repeat || (i >= 0 && i < n) {
                    let j = clamp(i, 0, n - 1);
                    acc += ld(select(vec2(j, p.y), vec2(p.x, j), vertical));
                }
            }
            return acc * (1.0 / f32(2 * r + 1));
        }
        case OP_DIRECTIONAL: {
            let steps = u.i1.x;
            let dx = u.p0.x; let dy = u.p0.y;
            var acc = vec4(0.0);
            for (var i = 0u; i < steps; i++) {
                let t = f32(i) / f32(steps - 1u) - 0.5;
                acc += sample_clamped(pc.x + dx * t, pc.y + dy * t);
            }
            return acc / f32(steps);
        }
        case OP_UNSHARP: {
            // src: the blurred image, aux: the original. Each colour channel on its own, as
            // `effects::unsharp_boxes`, written as vector math: FXC (DX12 without dxcompiler.dll)
            // aborts on a write to `o[k]` inside a loop ("internal error: compilation aborted
            // unexpectedly"), which took the whole `fx` pipeline down with it.
            let o = textureLoad(aux, p, 0);
            let bq = ld(p);
            let amount = u.p0.x; let th = u.p0.y;
            let d = o.rgb - bq.rgb;
            let sharpened = max(o.rgb + d * amount, vec3(0.0));
            return vec4(select(o.rgb, sharpened, abs(d) >= vec3(th * o.a)), o.a);
        }
        case OP_CROP: {
            let x0 = u.p0.x; let x1 = u.p0.y; let y0 = u.p0.z; let y1 = u.p0.w; let fe = u.p1.x;
            let d = min(min(pc.x - x0, x1 - pc.x), min(pc.y - y0, y1 - pc.y));
            var a: f32;
            if fe > 0.0 {
                a = clamp(d / fe, 0.0, 1.0);
            } else {
                a = clamp(d + 0.5, 0.0, 1.0);
            }
            let o = ld(p);
            return select(o, o * a, a < 1.0);
        }
        case OP_RESAMPLE: {
            // inverse map p0 = (a b c d), p1 = (e f opacity valid); rect i1 = x0 x1 y0 y1
            if u.p1.w == 0.0 || u32(p.x) < u.i1.x || u32(p.x) >= u.i1.y || u32(p.y) < u.i1.z || u32(p.y) >= u.i1.w {
                return vec4(0.0);
            }
            let m0 = u.p0; let m1 = u.p1;
            let uu = m0.x * pc.x + m0.z * pc.y + m1.x;
            let vv = m0.y * pc.x + m0.w * pc.y + m1.y;
            if uu < -1.0 || vv < -1.0 || uu > f32(s.x) + 1.0 || vv > f32(s.y) + 1.0 {
                return vec4(0.0);
            }
            return sample_bilinear(uu, vv) * m1.z;
        }
        case OP_HFLIP: {
            return ld(vec2(s.x - 1 - p.x, p.y));
        }
        case OP_VFLIP: {
            return ld(vec2(p.x, s.y - 1 - p.y));
        }
        case OP_MIRROR: {
            let c = u.p0.xy; let nrm = u.p0.zw;
            let d = (pc.x - c.x) * nrm.x + (pc.y - c.y) * nrm.y;
            if d > 0.0 {
                return sample_bilinear(pc.x - 2.0 * d * nrm.x, pc.y - 2.0 * d * nrm.y);
            }
            return ld(p);
        }
        case OP_OFFSET: {
            let w = f32(s.x); let h = f32(s.y);
            // dx, dy in 0..w / 0..h, so the shifted coordinate is within (-w, w + 0.5)
            var uu = pc.x - u.p0.x;
            var vv = pc.y - u.p0.y;
            if uu < 0.0 { uu += w; }
            if uu >= w { uu -= w; }
            if vv < 0.0 { vv += h; }
            if vv >= h { vv -= h; }
            let q = sample_clamped(uu, vv);
            let o = ld(p);
            return q + (o - q) * u.p0.z;
        }
        case OP_SKIN_PREP_A: {
            let e = skin_enc_px(ld(p));
            let y = skin_y(e);
            return vec4(y, y * y, e.x, e.y);
        }
        case OP_SKIN_PREP_B: {
            let e = skin_enc_px(ld(p));
            let y = skin_y(e);
            return vec4(e.z, y * e.x, y * e.y, y * e.z);
        }
        case OP_SKIN_BOX: {
            // the mean over a window that shrinks at the edge of the frame (`retouch::box_mean`)
            let vertical = u.i1.y != 0u;
            let r = i32(u.i1.x);
            let n = select(s.x, s.y, vertical);
            let pos = select(p.x, p.y, vertical);
            let lo = max(0, pos - r);
            let hi = min(n - 1, pos + r);
            var acc = vec4(0.0);
            for (var i = lo; i <= hi; i++) {
                acc += ld(select(vec2(i, p.y), vec2(p.x, i), vertical));
            }
            return acc / f32(hi - lo + 1);
        }
        case OP_SKIN_COEF: {
            // src: the sums (I, I², R, G), aux: (B, I·R, I·G, I·B), each box-averaged
            let a4 = ld(p);
            let b4 = textureLoad(aux, p, 0);
            let mI = a4.x;
            let v = max(a4.y - mI * mI, 0.0) + u.p0.x;
            let ac = vec3((b4.y - mI * a4.z) / v, (b4.z - mI * a4.w) / v, (b4.w - mI * b4.x) / v);
            if u.i1.x == 0u {
                return vec4(ac, 0.0);
            }
            let bc = vec3(a4.z, a4.w, b4.x) - ac * mI;
            return vec4(bc, mI);
        }
        case OP_SKIN_MATTE: {
            let o = ld(p);
            if o.a <= 1e-6 {
                return vec4(0.0);
            }
            let c = skin_ycc(skin_enc_px(o));
            let gate = smoothstep_fx(0.03, 0.12, c.x) * (1.0 - smoothstep_fx(0.93, 1.0, c.x));
            let dcb = c.y - u.p0.x;
            let dcr = c.z - u.p0.y;
            let m = (1.0 - smoothstep_fx(u.p0.z, u.p0.w, sqrt(dcb * dcb + dcr * dcr))) * gate;
            return vec4(m, 0.0, 0.0, 0.0);
        }
        case OP_SKIN_COMPOSE: {
            // src: the picture, aux: the coefficients' means a, aux2: those of b (w: the luma's mean at the filter's scale)
            let o = ld(p);
            if o.a <= 1e-6 {
                return vec4(0.0);
            }
            let e = skin_enc_px(o);
            let y = skin_y(e);
            let ma = textureLoad(aux, p, 0).xyz;
            let mb = textureLoad(aux2, p, 0);
            let q = clamp(ma * y + mb.xyz, vec3(0.0), vec3(1.0));
            var acc = 0.0;
            var cnt = 0.0;
            for (var dy = -1; dy <= 1; dy++) {
                for (var dx = -1; dx <= 1; dx++) {
                    let pp = p + vec2(dx, dy);
                    if pp.x >= 0 && pp.y >= 0 && pp.x < s.x && pp.y < s.y {
                        acc += skin_y(skin_enc_px(ld(pp)));
                        cnt += 1.0;
                    }
                }
            }
            let fine = acc / cnt;
            let mixv = u.p0.x;
            let add = ((fine - mb.w) * u.p0.y * 0.9 + (y - fine) * u.p0.z) * mixv;
            return vec4(e + (q - e) * mixv + vec3(add), 0.0);
        }
        case OP_SKIN_FINAL: {
            // src: the picture, aux: the smoothed result, aux2: its box mean (Sharpen Texture), aux3: the matte
            let o = ld(p);
            let a = o.a;
            if a <= 1e-6 {
                return o;
            }
            let m = clamp(textureLoad(aux3, p, 0).x, 0.0, 1.0);
            let e = skin_enc_px(o);
            let output = u.i1.x;
            if output == 1u {
                let g = dec(vec3(m)).x * a;
                return vec4(g, g, g, a);
            }
            if output == 2u {
                let c = dec(e + (vec3(1.0, 0.25, 0.65) - e) * (0.6 * m));
                return vec4(c * a, a);
            }
            let k = clamp(m * u.p0.x, 0.0, 1.0);
            if k <= 1e-4 {
                return o;
            }
            var r = textureLoad(aux, p, 0).xyz;
            let texture = u.p0.y;
            if texture > 0.0 {
                let sm = textureLoad(aux2, p, 0).xyz;
                let add = (skin_y(r) - skin_y(sm)) * texture * 1.2;
                r = r + vec3(add);
            }
            let yp = u.p0.z;
            let unify = u.p0.w;
            if yp != 0.0 || unify > 0.0 {
                let c = skin_ycc(r);
                var d = vec2((u.p1.x - c.y) * unify * 0.85 + u.p1.z * yp * 0.05, (u.p1.y - c.z) * unify * 0.85 + u.p1.w * yp * 0.05);
                let len = sqrt(d.x * d.x + d.y * d.y);
                if u.i1.y != 0u && len > 0.04 {
                    d = d / len * 0.04;
                }
                r = skin_from_ycc(vec3(c.x, c.y + d.x, c.z + d.y));
            }
            let c = clamp(e + (clamp(r, vec3(0.0), vec3(1.0)) - e) * k, vec3(0.0), vec3(1.0));
            return vec4(dec(c) * a, a);
        }
        case OP_GRAIN: {
            let o = ld(p);
            let a = o.a;
            if a <= 1e-6 {
                return o;
            }
            let amount = u.p0.x;
            let color = u.p1.z;
            let grey_only = u.i1.z != 0u;
            let ec = enc(o.rgb / a);
            let uu = clamp(luma709(ec), 0.0, 1.0);
            var amp = u.p2.y;
            if !grey_only {
                amp = grain_amp(uu, u.p2.xyz);
            }
            let k = amount * amp;
            let nl = grain_field(pc, 0u);
            var n3 = vec3(nl);
            if color > 0.0 {
                n3 = vec3(
                    (1.0 - color) * nl + color * grain_field(pc, 1u),
                    (1.0 - color) * nl + color * grain_field(pc, 2u),
                    (1.0 - color) * nl + color * grain_field(pc, 3u),
                );
            }
            var base = ec;
            if grey_only {
                base = vec3(0.5);
            }
            let res = dec(base + n3 * k);
            return vec4(res * a, a);
        }
        case OP_VIGNETTE: {
            let o = ld(p);
            let a = o.a;
            if a <= 1e-6 {
                return o;
            }
            let amt = u.p0.x;
            if abs(amt) < 1e-5 {
                return o;
            }
            let mid = u.p0.y;
            let round = u.p0.z;
            let feather = u.p0.w;
            let tgt = u.p1.xyz;
            let w = f32(s.x);
            let h = f32(s.y);
            let aspect = w / h;
            var nx = pc.x / w * 2.0 - 1.0;
            let ny = pc.y / h * 2.0 - 1.0;
            if round > 0.0 {
                nx *= 1.0 + (aspect - 1.0) * round;
            }
            let p_exp = select(2.0, 2.0 + (-round) * 6.0, round < 0.0);
            let d = powf(powf(abs(nx), p_exp) + powf(abs(ny), p_exp), 1.0 / p_exp) / powf(2.0, 1.0 / p_exp);
            let edge = smoothstep_fx(mid - feather * 0.5, mid + feather * 0.5, d);
            let c = o.rgb / a;
            let ec = enc(c);
            let res = dec(ec + (tgt - ec) * (edge * abs(amt)));
            return vec4(res * a, a);
        }
        case OP_VIDEO_LIMITER: {
            let o = ld(p);
            let a = o.a;
            if a <= 1e-6 {
                return o;
            }
            let c = o.rgb / a;
            let v = vec3(linear_to_enc_limiter(c.x), linear_to_enc_limiter(c.y), linear_to_enc_limiter(c.z));
            let max_val = u.p0.x;
            let comp = u.p0.y;
            let axis = u.i1.x;
            let warn = u.i1.y != 0u;
            let wc = u.p0.zw;
            let wc_b = u.p1.x;
            let warning_col = vec3(wc.x, wc.y, wc_b);
            let out_enc = limit_video(v, max_val, comp, axis);
            let diff = abs(v - out_enc);
            if warn && (diff.x > 1e-4 || diff.y > 1e-4 || diff.z > 1e-4) {
                return vec4(warning_col * a, a);
            }
            let res = vec3(enc_to_linear_limiter(out_enc.x), enc_to_linear_limiter(out_enc.y), enc_to_linear_limiter(out_enc.z));
            return vec4(res * a, a);
        }
        case OP_LUMETRI: {
            let o = ld(p);
            let a = o.a;
            if a <= 1e-6 {
                return o;
            }
            let c = o.rgb / a;
            let res = lumetri_op(c, p);
            return vec4(res * a, a);
        }
        case OP_LUMETRI_ADV: {
            let o = ld(p);
            let a = o.a;
            if a <= 1e-6 {
                return o;
            }
            return vec4(adv_op(o.rgb / a) * a, a);
        }
        case OP_HSL_KEY: {
            // the key of the picture, in the red channel
            let o = ld(p);
            var m = 0.0;
            if o.a > 1e-6 {
                let uu = clamp(enc(o.rgb / o.a), vec3(0.0), vec3(1.0));
                m = hsl_key(uu, u.p0.x, u.p0.y, u.p0.z, u.p0.w, u.p1.x, u.p1.y);
            }
            return vec4(m, 0.0, 0.0, 0.0);
        }
        case OP_HSL_APPLY: {
            // src: the (refined) key; aux: the picture the key was made from
            let m = ld(p).x;
            let o = textureLoad(aux, p, 0);
            let a = o.a;
            if a <= 1e-6 {
                return o;
            }
            let uu = clamp(enc(o.rgb / a), vec3(0.0), vec3(1.0));
            var res: vec3<f32>;
            switch u.i1.x {
                case 1u: {
                    let g = rgb_to_hsl(uu).z;
                    res = vec3(g) + (uu - vec3(g)) * m;
                }
                case 2u: {
                    res = uu * m;
                }
                case 3u: {
                    res = vec3(m);
                }
                default: {
                    var hh = rgb_to_hsl(uu);
                    let t = hh.x + u.p0.x;
                    hh.x = t - floor(t);
                    hh.y = clamp(hh.y * u.p0.y, 0.0, 1.0);
                    var c2 = hsl_to_rgb(hh.x, hh.y, hh.z);
                    c2.x = c2.x * (1.0 + 0.25 * u.p0.z);
                    c2.z = c2.z * (1.0 - 0.25 * u.p0.z);
                    c2.y = c2.y * (1.0 - 0.2 * u.p0.w);
                    res = uu + (c2 - uu) * m;
                }
            }
            return vec4(dec(res) * a, a);
        }
        default: {
            let o = ld(p);
            let a = o.a;
            if a <= 1e-6 {
                return o;
            }
            return vec4(color_op(op, o.rgb / a) * a, a);
        }
    }
}

@compute @workgroup_size(16, 16)
fn fx_px(@builtin(global_invocation_id) id: vec3<u32>) {
    if id.x >= u.i0.y || id.y >= u.i0.z {
        return;
    }
    let p = vec2<i32>(id.xy);
    textureStore(dst, p, pixel(u.i0.x, p));
}

// A box pass as a running sum along one row (i1.z = 0) or column (1) per invocation: O(1) per
// pixel for any radius, the arithmetic of `effects::box_rows`.
@compute @workgroup_size(64)
fn fx_run(@builtin(global_invocation_id) id: vec3<u32>) {
    let s = size();
    let vertical = u.i1.z != 0u;
    let n = select(s.x, s.y, vertical);
    let lines = select(s.y, s.x, vertical);
    let line = i32(id.x);
    if line >= lines {
        return;
    }
    let r = i32(u.i1.x);
    let repeat = u.i1.y != 0u;
    let inv = 1.0 / f32(2 * r + 1);
    var acc = vec4(0.0);
    for (var i = -r; i <= r; i++) {
        if repeat || (i >= 0 && i < n) {
            let j = clamp(i, 0, n - 1);
            acc += ld(select(vec2(j, line), vec2(line, j), vertical));
        }
    }
    for (var x = 0; x < n; x++) {
        textureStore(dst, select(vec2(x, line), vec2(line, x), vertical), acc * inv);
        let out_i = x - r;
        let in_i = x + r + 1;
        if repeat || out_i >= 0 {
            let j = clamp(out_i, 0, n - 1);
            acc -= ld(select(vec2(j, line), vec2(line, j), vertical));
        }
        if repeat || in_i < n {
            let j = clamp(in_i, 0, n - 1);
            acc += ld(select(vec2(j, line), vec2(line, j), vertical));
        }
    }
}
