// GPU 常驻预览最终呈现：RGBA8 打包库存缓冲 -> egui 原生 Rgba8Unorm 纹理。
// egui-wgpu 原生纹理按 gamma 空间采样，且上传 ColorImage::from_rgba_unmultiplied
// 时做 alpha 预乘，这里保持同样的字节语义，避免显示端二次转换或半透明泛白。

struct Params {
    f: array<vec4<f32>, 4>,
    u: array<vec4<u32>, 2>,
}

@group(0) @binding(0) var<storage, read> src: array<u32>;
@group(0) @binding(1) var dst: texture_storage_2d<rgba8unorm, write>;
@group(0) @binding(2) var<uniform> p: Params;

@compute @workgroup_size(256)
fn main(
    @builtin(global_invocation_id) gid3: vec3<u32>,
    @builtin(num_workgroups) nwg3: vec3<u32>,
) {
    let w = p.u[0].w;
    let h = p.u[1].x;
    let total = w * h;
    let stride = nwg3.x * 256u;
    for (var gid = gid3.x; gid < total; gid += stride) {
        let x = gid % w;
        let y = gid / w;
        let px = src[gid];
        let r = f32(px & 0xffu);
        let g = f32((px >> 8u) & 0xffu);
        let b = f32((px >> 16u) & 0xffu);
        let a = f32((px >> 24u) & 0xffu);
        let pa = a / 255.0;
        textureStore(
            dst,
            vec2<i32>(i32(x), i32(y)),
            vec4<f32>((r * pa) / 255.0, (g * pa) / 255.0, (b * pa) / 255.0, a / 255.0),
        );
    }
}
