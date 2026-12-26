// OpenPicasa GPU 3x3 箱式模糊（整数均值，可重复 radius 次逼近高斯）。
struct Params {
    f0: vec4<f32>,
    f1: vec4<f32>,
    f2: vec4<f32>,
    f3: vec4<f32>,
    u0: vec4<u32>,
    u1: vec4<u32>,
};
@group(0) @binding(0) var<storage, read> src: array<u32>;
@group(0) @binding(1) var<storage, read_write> dst: array<u32>;
@group(0) @binding(2) var<uniform> p: Params;

fn unpack(v: u32) -> vec4<u32> {
    return vec4<u32>(v & 255u, (v >> 8u) & 255u, (v >> 16u) & 255u, (v >> 24u) & 255u);
}
fn pack(c: vec4<u32>) -> u32 {
    return (c.x & 255u) | ((c.y & 255u) << 8u) | ((c.z & 255u) << 16u) | ((c.w & 255u) << 24u);
}
@compute @workgroup_size(256)
fn main(@builtin(global_invocation_id) gid3: vec3<u32>,
        @builtin(num_workgroups) nwg3: vec3<u32>) {
    let w = p.u0.y;
    let h = p.u0.z;
    let stride = nwg3.x * 256u;
    for (var gid = gid3.x; gid < w * h; gid += stride) {
        let x = i32(gid % w);
        let y = i32(gid / w);
        var acc = vec3<u32>(0u);
        for (var dy = -1; dy <= 1; dy += 1) {
            for (var dx = -1; dx <= 1; dx += 1) {
                let sx = u32(max(0, min(i32(w) - 1, x + dx)));
                let sy = u32(max(0, min(i32(h) - 1, y + dy)));
                let c = unpack(src[sy * w + sx]);
                acc += vec3<u32>(c.x, c.y, c.z);
            }
        }
        dst[gid] = pack(vec4<u32>(acc.x / 9u, acc.y / 9u, acc.z / 9u, 255u));
    }
}
