// The transitions the compositor draws besides Push: Whip, Cross Zoom, Zoom Blur, Directional Blur,
// Flash and Glitch. The CPU versions (render/src/transitions/{motion,lights,grunge}.rs) are the
// reference; render/src/transitions/gpu.rs works out the per-frame numbers they share.
//
// mode 1 whip:        a = (dir.x, dir.y, travel, eased)  b = (blur length, taps)
// mode 2 zoom:        a = (cx, cy, zoom A, zoom B)       b = (blur, taps, mix weight)
// mode 3 directional: a = (dir.x, dir.y, length, taps)   b = (shift, progress, mix weight)
// mode 4 flash:       a = (r, g, b, flash amount)        b = (cut weight)
// mode 5 glitch:      a = (amount, envelope, mix weight, progress)  b = (unit, frame)
struct Params { image: vec4<f32>, a: vec4<f32>, b: vec4<f32>, c: vec4<f32>, seed: vec4<u32> }
@group(0) @binding(0) var ta: texture_2d<f32>;
@group(0) @binding(1) var tb: texture_2d<f32>;
@group(0) @binding(2) var<uniform> params: Params;

@vertex
fn vs(@builtin(vertex_index) i: u32) -> @builtin(position) vec4<f32> {
    let p = array<vec2<f32>, 3>(vec2(-1.0,-1.0), vec2(3.0,-1.0), vec2(-1.0,3.0));
    return vec4(p[i],0.0,1.0);
}
fn pixel(side: u32, at: vec2<u32>) -> vec4<f32> {
    if side == 0u { return textureLoad(ta,vec2<i32>(at),0); }
    return textureLoad(tb,vec2<i32>(at),0);
}
// Bilinear sample with the picture's edge pixels repeated (CPU `sample_bilinear_clamped`).
fn sample_clamped(side: u32, at: vec2<f32>) -> vec4<f32> {
    let f = clamp(at-vec2(0.5), vec2(0.0), params.image.xy-vec2(1.0));
    let lo = vec2<u32>(floor(f));
    let hi = min(lo+vec2(1u), vec2<u32>(params.image.xy)-vec2(1u));
    let k = f-vec2<f32>(lo);
    let va = pixel(side,lo); let vb = pixel(side,vec2(hi.x,lo.y));
    let vc = pixel(side,vec2(lo.x,hi.y)); let vd = pixel(side,hi);
    let top = va+(vb-va)*k.x; let bot = vc+(vd-vc)*k.x;
    return top+(bot-top)*k.y;
}
fn lerp4(x: vec4<f32>, y: vec4<f32>, k: f32) -> vec4<f32> { return x+(y-x)*k; }
// Average of `n` samples of one side along the segment centred on `at` with half-extent `d`.
fn line_blur(side: u32, at: vec2<f32>, d: vec2<f32>, n: u32) -> vec4<f32> {
    if n <= 1u || abs(d.x)+abs(d.y) < 0.5 { return sample_clamped(side,at); }
    var acc = vec4(0.0);
    for (var i=0u; i<n; i++) {
        let t = f32(i)/f32(n-1u)*2.0-1.0;
        acc += sample_clamped(side, at+d*t);
    }
    return acc/f32(n);
}

// ---- whip: Push's two flat cards (see transition.wgsl), blurred along the direction of travel
fn card(side: u32, offset: vec2<f32>, xy: vec2<f32>) -> vec4<f32> {
    let eye = vec3(params.image.xy/2.0, -max(params.image.x,params.image.y)*6.0);
    let ex = vec3(1.0,0.0,0.0); let ey = vec3(0.0,1.0,0.0);
    let d = vec3(xy,0.0)-eye; let rhs = eye-vec3(offset,0.0); let nd = -d;
    let det = dot(ex,cross(ey,nd));
    let local = vec2(dot(rhs,cross(ey,nd)),dot(ex,cross(rhs,nd)))/det;
    let edge = min(min(local.x,params.image.x-local.x),min(local.y,params.image.y-local.y));
    let coverage = clamp(edge+0.5,0.0,1.0);
    if coverage <= 0.0 { return vec4(0.0); }
    return sample_clamped(side,local)*coverage;
}
fn pushed(at: vec2<f32>) -> vec4<f32> {
    let dir = params.a.xy; let travel = params.a.z; let e = params.a.w;
    let va = card(0u, dir*travel*e, at);
    let vb = card(1u, dir*travel*(e-1.0), at);
    return vb+va*(1.0-vb.a);
}
fn whip(at: vec2<f32>) -> vec4<f32> {
    let len = params.b.x; let n = u32(params.b.y);
    let d = params.a.xy*len;
    if n <= 1u || abs(d.x)+abs(d.y) < 0.5 { return pushed(at); }
    // the CPU blurs the finished picture with its edge pixels repeated: taps past the edge read the edge
    let lo = vec2(0.5); let hi = params.image.xy-vec2(0.5);
    var acc = vec4(0.0);
    for (var i=0u; i<n; i++) {
        let t = f32(i)/f32(n-1u)*2.0-1.0;
        acc += pushed(clamp(at+d*t, lo, hi));
    }
    return acc/f32(n);
}

// ---- cross zoom / zoom blur
fn zoom_side(side: u32, at: vec2<f32>, z: f32) -> vec4<f32> {
    let c = params.a.xy; let blur = params.b.x; let n = u32(params.b.y);
    let q = (at-c)/z+c;
    let d = (q-c)*blur*0.5;
    return line_blur(side, q-d, d, n);
}
fn zoom(at: vec2<f32>) -> vec4<f32> {
    let k = params.b.z;
    var va = vec4(0.0); var vb = vec4(0.0);
    if k < 1.0 { va = zoom_side(0u, at, params.a.z); }
    if k > 0.0 { vb = zoom_side(1u, at, params.a.w); }
    return lerp4(va, vb, k);
}

// ---- directional blur
fn directional(at: vec2<f32>) -> vec4<f32> {
    let dir = params.a.xy; let len = params.a.z; let n = u32(params.a.w);
    let shift = params.b.x; let p = params.b.y; let k = params.b.z;
    var va = vec4(0.0); var vb = vec4(0.0);
    if k < 1.0 { va = line_blur(0u, at-dir*shift*p, dir*len, n); }
    if k > 0.0 { vb = line_blur(1u, at+dir*shift*(1.0-p), dir*len, n); }
    return lerp4(va, vb, k);
}

// ---- flash
fn flash(at: vec2<f32>) -> vec4<f32> {
    let col = vec4(params.a.xyz, 1.0); let f = params.a.w; let cut = params.b.x;
    let px = vec2<u32>(at);
    return lerp4(lerp4(pixel(0u,px), pixel(1u,px), cut), col, f);
}

// ---- glitch
fn hash3(x: i32, y: i32, s: u32) -> f32 {
    var h = (bitcast<u32>(x)*0x8DA6B343u) ^ (bitcast<u32>(y)*0xD8163841u) ^ (s*0xCB1AB31Fu) ^ 0x9E3779B9u;
    h = h ^ (h>>15u);
    h = h*0x2C1B3C6Du;
    h = h ^ (h>>12u);
    h = h*0x297A2D39u;
    h = h ^ (h>>15u);
    return f32(h>>8u)/16777216.0;
}
fn ab(at: vec2<f32>, k: f32) -> vec4<f32> {
    if k <= 0.0 { return sample_clamped(0u,at); }
    if k >= 1.0 { return sample_clamped(1u,at); }
    return lerp4(sample_clamped(0u,at), sample_clamped(1u,at), k);
}
fn split(at: vec2<f32>, d: f32, k: f32) -> vec4<f32> {
    let c = ab(at,k);
    if abs(d) < 0.25 { return c; }
    let r = ab(at+vec2(d,0.0),k);
    let b = ab(at-vec2(d,0.0),k);
    return vec4(r.x, c.y, b.z, max(max(c.w,r.w),b.w));
}
fn glitch(at: vec2<f32>) -> vec4<f32> {
    let amt = params.a.x; let env = params.a.y; let k = params.a.z; let p = params.a.w;
    let unit = params.b.x; let frame = i32(params.b.y); let s = params.seed.x;
    let w = params.image.x; let h = params.image.y;
    let band_h = h/(6.0+18.0*hash3(frame,0,s));
    let band = i32(floor(at.y/max(band_h,1.0)));
    let r = hash3(band,frame,s);
    var ox = 0.0;
    if r > 0.6 { ox = (hash3(band,frame,s+1u)-0.5)*amt*env*w*0.25; }
    let tau = 0.4+0.2*hash3(band,9,s);
    var kk = 0.0;
    if p > tau { kk = 1.0; }
    kk = kk*env+k*(1.0-env);
    let c = split(vec2(at.x-ox,at.y), amt*env*18.0*unit*max(r-0.3,0.0)*2.0, kk);
    let bx = i32(floor(at.x/(24.0*max(unit,0.2))));
    let by = i32(floor(at.y/(12.0*max(unit,0.2))));
    if hash3(bx,by,s+u32(frame)*3u) > 1.0-0.04*amt*env {
        let v = hash3(bx,by,s+77u);
        return lerp4(c, vec4(v,1.0-v,v*0.5,1.0), 0.8);
    }
    return c;
}

@fragment
fn fs(@builtin(position) at: vec4<f32>) -> @location(0) vec4<f32> {
    let p = params.image.z;
    if p <= 0.0 { return pixel(0u,vec2<u32>(at.xy)); }
    if p >= 1.0 { return pixel(1u,vec2<u32>(at.xy)); }
    switch u32(params.image.w) {
        case 1u: { return whip(at.xy); }
        case 2u: { return zoom(at.xy); }
        case 3u: { return directional(at.xy); }
        case 4u: { return flash(at.xy); }
        case 5u: { return glitch(at.xy); }
        default: { return lerp4(pixel(0u,vec2<u32>(at.xy)), pixel(1u,vec2<u32>(at.xy)), p); }
    }
}
