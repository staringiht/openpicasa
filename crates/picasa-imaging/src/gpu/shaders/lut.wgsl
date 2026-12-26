// OpenPicasa GPU 3D LUT 四面体插值（红变化最快的 .cube 表）。
struct Params {
    f0: vec4<f32>, // [amount, ?, ?, ?]
    f1: vec4<f32>, // [domain_min r,g,b, ?]
    f2: vec4<f32>, // [domain_max r,g,b, size]
    f3: vec4<f32>,
    u0: vec4<u32>, // [opcode, src_w, src_h, dst_w]
    u1: vec4<u32>, // [dst_h, ...]
};
@group(0) @binding(0) var<storage, read> src: array<u32>;
@group(0) @binding(1) var<storage, read_write> dst: array<u32>;
@group(0) @binding(2) var<uniform> p: Params;
@group(0) @binding(3) var<storage, read> lut: array<f32>;
fn unpack(v: u32) -> vec4<u32> {
    return vec4<u32>(v & 255u, (v >> 8u) & 255u, (v >> 16u) & 255u, (v >> 24u) & 255u);
}
fn pack(c: vec4<u32>) -> u32 {
    return (c.x & 255u) | ((c.y & 255u) << 8u) | ((c.z & 255u) << 16u) | ((c.w & 255u) << 24u);
}
fn clamp_u8(v: f32) -> u32 {
    return u32(clamp(v, 0.0, 255.0));
}
fn at(idx: vec3<u32>, c: u32, n: u32) -> f32 {
    let r = min(idx.x, n - 1u);
    let g = min(idx.y, n - 1u);
    let b = min(idx.z, n - 1u);
    return lut[((b * n + g) * n + r) * 3u + c];
}
fn inc(idx: vec3<u32>, axis: u32) -> vec3<u32> {
    var v = idx;
    if (axis == 0u) { v.x += 1u; } else if (axis == 1u) { v.y += 1u; } else { v.z += 1u; }
    return v;
}
fn norm_ch(v: f32, lo: f32, hi: f32, last: f32) -> f32 {
    let span = hi - lo;
    var t = 0.0;
    if (abs(span) >= 1.1920929e-7) {
        t = (v - lo) / span;
    }
    return min(clamp(t, 0.0, 1.0) * last, last);
}
fn sample_ch(base: vec3<u32>, a1: u32, a2: u32, c: u32, n: u32,
             amount: f32, srcf: f32, w0: f32, w1: f32, w2: f32, w3: f32) -> u32 {
    let c000 = at(base, c, n);
    let c_a2 = at(inc(base, a2), c, n);
    let c_a1a2 = at(inc(inc(base, a1), a2), c, n);
    let c111 = at(base + vec3<u32>(1u), c, n);
    let dstc = w0 * c000 + w1 * c_a2 + w2 * c_a1a2 + w3 * c111;
    let v = srcf + (clamp(dstc, 0.0, 1.0) - srcf) * amount;
    return u32(floor(clamp(v, 0.0, 1.0) * 255.0 + 0.5));
}
@compute @workgroup_size(256)
fn main(@builtin(global_invocation_id) gid3: vec3<u32>,
        @builtin(num_workgroups) nwg3: vec3<u32>) {
    let dw = p.u0.w;
    let dh = p.u1.x;
    let stride = nwg3.x * 256u;
    for (var gid = gid3.x; gid < dw * dh; gid += stride) {
    let px = unpack(src[gid]);
    let n = u32(p.f2.w);
    let last = f32(n - 1u);
    let sr = f32(px.x) / 255.0;
    let sg = f32(px.y) / 255.0;
    let sb = f32(px.z) / 255.0;
    let pr = norm_ch(sr, p.f1.x, p.f2.x, last);
    let pg = norm_ch(sg, p.f1.y, p.f2.y, last);
    let pb = norm_ch(sb, p.f1.z, p.f2.z, last);
    let base = vec3<u32>(
        min(u32(floor(pr)), n - 1u),
        min(u32(floor(pg)), n - 1u),
        min(u32(floor(pb)), n - 1u));
    var fr = pr - f32(base.x);
    var fg = pg - f32(base.y);
    var fb = pb - f32(base.z);
    var o0 = 0u;
    var o1 = 1u;
    var o2 = 2u;
    if (fg < fr) {
        let t = fr; fr = fg; fg = t;
        let ta = o0; o0 = o1; o1 = ta;
    }
    if (fb < fg) {
        let t = fg; fg = fb; fb = t;
        let ta = o1; o1 = o2; o2 = ta;
    }
    if (fg < fr) {
        let t = fr; fr = fg; fg = t;
        let ta = o0; o0 = o1; o1 = ta;
    }
    let a1 = o1;
    let a2 = o2;
    let w0 = 1.0 - fb;
    let w1 = fb - fg;
    let w2 = fg - fr;
    let w3 = fr;
    let amount = clamp(p.f0.x, 0.0, 1.0);
    let out_r = sample_ch(base, a1, a2, 0u, n, amount, sr, w0, w1, w2, w3);
    let out_g = sample_ch(base, a1, a2, 1u, n, amount, sg, w0, w1, w2, w3);
    let out_b = sample_ch(base, a1, a2, 2u, n, amount, sb, w0, w1, w2, w3);
    dst[gid] = pack(vec4<u32>(out_r, out_g, out_b, px.w));
    }
}
