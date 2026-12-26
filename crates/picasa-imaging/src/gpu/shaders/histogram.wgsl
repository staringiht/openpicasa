// OpenPicasa GPU 直方图 / 自动对比度 / 自动调色统计。
// mode 0: 采样 RGB（查看器）；mode 1: 全图 luma 256 桶；mode 2: 全图 RGB 768 桶。
struct Params {
    f0: vec4<f32>,
    f1: vec4<f32>,
    f2: vec4<f32>,
    f3: vec4<f32>,
    u0: vec4<u32>, // [mode, w, h, step]
    u1: vec4<u32>,
};
@group(0) @binding(0) var<storage, read> src: array<u32>;
@group(0) @binding(1) var<storage, read_write> counters: array<atomic<u32>>;
@group(0) @binding(2) var<uniform> p: Params;
var<workgroup> local: array<atomic<u32>, 768>;
fn unpack(v: u32) -> vec4<u32> {
    return vec4<u32>(v & 255u, (v >> 8u) & 255u, (v >> 16u) & 255u, (v >> 24u) & 255u);
}
@compute @workgroup_size(256)
fn main(@builtin(global_invocation_id) gid3: vec3<u32>,
        @builtin(local_invocation_id) lid3: vec3<u32>,
        @builtin(num_workgroups) nwg3: vec3<u32>) {
    let tid = lid3.x;
    for (var i = tid; i < 768u; i += 256u) {
        atomicStore(&local[i], 0u);
    }
    workgroupBarrier();
    let mode = p.u0.x;
    let w = p.u0.y;
    let h = p.u0.z;
    let step = p.u0.w;
    let total_threads = nwg3.x * 256u;
    var nx = 0u;
    var ny = 0u;
    var total = w * h;
    if (mode == 0u) {
        nx = (w + step - 1u) / step;
        ny = (h + step - 1u) / step;
        total = nx * ny;
    }
    for (var k = gid3.x; k < total; k += total_threads) {
        var x = k % w;
        var y = k / w;
        if (mode == 0u) {
            x = (k % nx) * step;
            y = (k / nx) * step;
        }
        let c = unpack(src[y * w + x]);
        if (mode == 1u) {
            let yl = 0.299 * f32(c.x) + 0.587 * f32(c.y) + 0.114 * f32(c.z);
            let bin = u32(floor(clamp(yl, 0.0, 255.0) + 0.5));
            atomicAdd(&local[bin], 1u);
        } else {
            atomicAdd(&local[c.x], 1u);
            atomicAdd(&local[256u + c.y], 1u);
            atomicAdd(&local[512u + c.z], 1u);
        }
    }
    workgroupBarrier();
    for (var i = tid; i < 768u; i += 256u) {
        let c = atomicLoad(&local[i]);
        if (c > 0u) {
            atomicAdd(&counters[i], c);
        }
    }
}
