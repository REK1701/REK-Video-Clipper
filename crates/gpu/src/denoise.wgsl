// Video Denoise: the 3-D non-local-means filter of `filmcraft_render::vfx::denoise`, one workgroup per 16x16 tile.
//
// Every frame (the one being filtered first, its neighbours after it) is a layer of one rgba32float texture holding
// encoded Y'CbCr on the 0..255 scale in xyz. For each candidate offset the workgroup works out the squared difference
// between the centre frame and the candidate frame over the tile plus the patch radius all round, sums it over the 7 x 7
// patch in two passes through shared memory, turns that into a weight and adds the candidate pixel to a running mean that
// lives in registers. The result is the same arithmetic as the CPU's tile loop; only the exponential is the library's.

struct Params {
    // width, height, number of neighbouring frames, first workgroup row of this dispatch
    a: vec4<u32>,
    // search radius in the frame itself, in each neighbouring frame
    b: vec4<i32>,
    // 1 / sigma^2 of Y, Cb, Cr; the mean-over-patch normaliser
    inv: vec4<f32>,
    // 1 / h^2
    c: vec4<f32>,
    // the layer of the frame texture that holds each frame of the job (eight, in two vectors)
    slots: array<vec4<u32>, 2>,
}

@group(0) @binding(0) var<uniform> p: Params;
@group(0) @binding(1) var frames: texture_2d_array<f32>;
@group(0) @binding(2) var out_tex: texture_storage_2d<rgba32float, write>;

const TILE: u32 = 16u;
const PATCH: i32 = 3;
const SUP: u32 = 22u; // TILE + 2 * PATCH

var<workgroup> cen: array<vec4<f32>, 484>;
var<workgroup> dd: array<f32, 484>;
var<workgroup> rows: array<f32, 352>;

fn at(f: i32, x: i32, y: i32) -> vec4<f32> {
    let cx = clamp(x, 0, i32(p.a.x) - 1);
    let cy = clamp(y, 0, i32(p.a.y) - 1);
    let layer = i32(p.slots[u32(f) / 4u][u32(f) % 4u]);
    return textureLoad(frames, vec2<i32>(cx, cy), layer, 0);
}

@compute @workgroup_size(16, 16, 1)
fn main(@builtin(workgroup_id) wg: vec3<u32>, @builtin(local_invocation_index) lid: u32, @builtin(local_invocation_id) li: vec3<u32>) {
    let ox = i32(wg.x * TILE);
    let oy = i32((wg.y + p.a.w) * TILE);
    let lx = li.x;
    let ly = li.y;
    let x = ox + i32(lx);
    let y = oy + i32(ly);
    let inside = x < i32(p.a.x) && y < i32(p.a.y);

    // the centre frame over the patch support, once
    for (var i = lid; i < SUP * SUP; i += 256u) {
        let sy = i32(i / SUP);
        let sx = i32(i % SUP);
        cen[i] = at(0, ox + sx - PATCH, oy + sy - PATCH);
    }
    workgroupBarrier();

    var num = vec3<f32>(0.0);
    var den = 0.0;
    var wmax = 0.0;
    let invs = p.inv.xyz;
    let norm = p.inv.w;
    let inv_h2 = p.c.x;

    let n_frames = i32(p.a.z) + 1;
    for (var f = 0; f < n_frames; f++) {
        var r = p.b.y;
        if (f == 0) {
            r = p.b.x;
        }
        for (var dy = -r; dy <= r; dy++) {
            for (var dx = -r; dx <= r; dx++) {
                if (f == 0 && dx == 0 && dy == 0) {
                    continue;
                }
                // squared normalised difference over the support
                for (var i = lid; i < SUP * SUP; i += 256u) {
                    let sy = i32(i / SUP);
                    let sx = i32(i % SUP);
                    let c = at(f, ox + sx - PATCH + dx, oy + sy - PATCH + dy).xyz - cen[i].xyz;
                    dd[i] = dot(c * c, invs);
                }
                workgroupBarrier();
                // sum along the patch width
                for (var i = lid; i < SUP * TILE; i += 256u) {
                    let rr = i / TILE;
                    let cc = i % TILE;
                    var s = 0.0;
                    for (var k = 0u; k < 7u; k++) {
                        s += dd[rr * SUP + cc + k];
                    }
                    rows[i] = s;
                }
                workgroupBarrier();
                if (inside) {
                    var col = 0.0;
                    for (var k = 0u; k < 7u; k++) {
                        col += rows[(ly + k) * TILE + lx];
                    }
                    // the mean over the patch and the three planes is 2 for pure noise
                    let wt = exp(-max(col * norm - 2.0, 0.0) * inv_h2);
                    let v = at(f, x + dx, y + dy).xyz;
                    num += wt * v;
                    den += wt;
                    wmax = max(wmax, wt);
                }
                // no barrier here: the next candidate's first barrier keeps its writes behind this one's reads
            }
        }
    }

    if (inside) {
        // the pixel counts as much as its best match
        var wself = 1.0;
        if (den > 0.0) {
            wself = max(wmax, 1e-3);
        }
        let c = cen[(ly + u32(PATCH)) * SUP + lx + u32(PATCH)].xyz;
        let o = (num + wself * c) / (den + wself);
        textureStore(out_tex, vec2<i32>(x, y), vec4<f32>(o, 1.0));
    }
}
