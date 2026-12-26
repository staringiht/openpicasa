// OpenPicasa GPU 垂直三角滤波缩放（输出 f32 RGBA 中间缓冲）。
struct Params {
    f0: vec4<f32>,
    f1: vec4<f32>,
    f2: vec4<f32>,
    f3: vec4<f32>,
    u0: vec4<u32>, // [?, src_w, src_h, dst_w]
    u1: vec4<u32>, // [dst_h, ...]
};
@group(0) @binding(0) var<storage, read> src: array<u32>;
@group(0) @binding(1) var<storage, read_write> tmp: array<vec4<f32>>;
@group(0) @binding(2) var<uniform> p: Params;
fn unpack(v: u32) -> vec4<u32> {
    return vec4<u32>(v & 255u, (v >> 8u) & 255u, (v >> 16u) & 255u, (v >> 24u) & 255u);
}
fn kernel(x: f32) -> f32 {
    let a = abs(x);
    return select(0.0, 1.0 - a, a < 1.0);
}
@compute @workgroup_size(256)
fn main(@builtin(global_invocation_id) gid3: vec3<u32>,
        @builtin(num_workgroups) nwg3: vec3<u32>) {
    let sw = p.u0.y;
    let sh = p.u0.z;
    let dh = p.u1.x;
    let stride = nwg3.x * 256u;
    for (var gid = gid3.x; gid < sw * dh; gid += stride) {
        let x = gid % sw;
        let outy = gid / sw;
        let ratio = f32(sh) / f32(dh);
        let sratio = max(ratio, 1.0);
        let support = sratio;
        let inputy = (f32(outy) + 0.5) * ratio;
        let left = u32(max(0, min(i32(sh) - 1, i32(floor(inputy - support)))));
        let right = u32(max(i32(left) + 1, min(i32(sh), i32(ceil(inputy + support)))));
        let centre = inputy - 0.5;
        var sum = 0.0;
        for (var i = left; i < right; i += 1u) {
            sum += kernel((f32(i) - centre) / sratio);
        }
        var acc = vec4<f32>(0.0);
        for (var i = left; i < right; i += 1u) {
            let wt = kernel((f32(i) - centre) / sratio) / sum;
            let c = unpack(src[i * sw + x]);
            acc += vec4<f32>(f32(c.x), f32(c.y), f32(c.z), f32(c.w)) * wt;
        }
        tmp[outy * sw + x] = acc;
    }
}
