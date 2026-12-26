// OpenPicasa GPU 水平三角滤波缩放到 RGBA8（与 image::imageops::Triangle 同核）。
struct Params {
    f0: vec4<f32>,
    f1: vec4<f32>,
    f2: vec4<f32>,
    f3: vec4<f32>,
    u0: vec4<u32>, // [?, src_w, src_h, dst_w]
    u1: vec4<u32>, // [dst_h, ...]
};
@group(0) @binding(0) var<storage, read> tmp: array<vec4<f32>>;
@group(0) @binding(1) var<storage, read_write> dst: array<u32>;
@group(0) @binding(2) var<uniform> p: Params;
fn pack(c: vec4<u32>) -> u32 {
    return (c.x & 255u) | ((c.y & 255u) << 8u) | ((c.z & 255u) << 16u) | ((c.w & 255u) << 24u);
}
fn kernel(x: f32) -> f32 {
    let a = abs(x);
    return select(0.0, 1.0 - a, a < 1.0);
}
fn round_pos(v: f32) -> u32 {
    return u32(floor(clamp(v, 0.0, 255.0) + 0.5));
}
@compute @workgroup_size(256)
fn main(@builtin(global_invocation_id) gid3: vec3<u32>,
        @builtin(num_workgroups) nwg3: vec3<u32>) {
    let sw = p.u0.y;
    let dw = p.u0.w;
    let dh = p.u1.x;
    let stride = nwg3.x * 256u;
    for (var gid = gid3.x; gid < dw * dh; gid += stride) {
        let outx = gid % dw;
        let y = gid / dw;
        let ratio = f32(sw) / f32(dw);
        let sratio = max(ratio, 1.0);
        let support = sratio;
        let inputx = (f32(outx) + 0.5) * ratio;
        let left = u32(max(0, min(i32(sw) - 1, i32(floor(inputx - support)))));
        let right = u32(max(i32(left) + 1, min(i32(sw), i32(ceil(inputx + support)))));
        let centre = inputx - 0.5;
        var sum = 0.0;
        for (var i = left; i < right; i += 1u) {
            sum += kernel((f32(i) - centre) / sratio);
        }
        var acc = vec4<f32>(0.0);
        for (var i = left; i < right; i += 1u) {
            let wt = kernel((f32(i) - centre) / sratio) / sum;
            acc += tmp[y * sw + i] * wt;
        }
        dst[gid] = pack(vec4<u32>(
            round_pos(acc.x), round_pos(acc.y), round_pos(acc.z),
            u32(clamp(floor(clamp(acc.w, 0.0, 255.0) + 0.5), 0.0, 255.0))));
    }
}
