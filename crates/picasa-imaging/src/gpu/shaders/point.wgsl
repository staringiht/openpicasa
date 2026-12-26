// OpenPicasa GPU 逐像素滤镜专用 compute 管线（自写 WGSL）。
// 每个入口点只含一个算子的公式，FXC 编译期寄存器占用低；
// 宿主按算子选择入口点并懒加载缓存管线，共享同一套 5 绑定布局。

struct Params {
    f0: vec4<f32>,
    f1: vec4<f32>,
    f2: vec4<f32>,
    f3: vec4<f32>,
    u0: vec4<u32>, // [opcode, src_w, src_h, dst_w]
    u1: vec4<u32>, // [dst_h, extra0, extra1, extra2]
};

@group(0) @binding(0) var<storage, read> src: array<u32>;
@group(0) @binding(1) var<storage, read_write> dst: array<u32>;
@group(0) @binding(2) var<uniform> p: Params;
@group(0) @binding(3) var<storage, read> table: array<u32>;
@group(0) @binding(4) var<storage, read> aux: array<u32>;

fn unpack(v: u32) -> vec4<u32> {
    return vec4<u32>(v & 255u, (v >> 8u) & 255u, (v >> 16u) & 255u, (v >> 24u) & 255u);
}

fn pack(c: vec4<u32>) -> u32 {
    return (c.x & 255u) | ((c.y & 255u) << 8u) | ((c.z & 255u) << 16u) | ((c.w & 255u) << 24u);
}

fn clamp_u8(v: f32) -> u32 {
    return u32(clamp(v, 0.0, 255.0));
}

fn round_pos(v: f32) -> f32 {
    return floor(v + 0.5);
}

fn luma(r: f32, g: f32, b: f32) -> f32 {
    return 0.299 * r + 0.587 * g + 0.114 * b;
}

fn mul_hi(a: u32, b: u32) -> u32 {
    let a_lo = a & 65535u;
    let a_hi = a >> 16u;
    let b_lo = b & 65535u;
    let b_hi = b >> 16u;
    let p0 = a_lo * b_lo;
    let p1 = a_lo * b_hi;
    let p2 = a_hi * b_lo;
    let p3 = a_hi * b_hi;
    let mid = (p0 >> 16u) + (p1 & 65535u) + (p2 & 65535u);
    return p3 + (p1 >> 16u) + (p2 >> 16u) + (mid >> 16u);
}

@compute @workgroup_size(256)
fn redeye(@builtin(global_invocation_id) gid3: vec3<u32>, @builtin(num_workgroups) nwg3: vec3<u32>) {
    let dw = p.u0.w;
    let dh = p.u1.x;
    let stride = nwg3.x * 256u;
    let cx = p.f0.x;
    let cy = p.f0.y;
    let r2 = p.f0.z;
    for (var gid = gid3.x; gid < dw * dh; gid += stride) {
        let px = unpack(src[gid]);
        let x = gid % dw;
        let y = gid / dw;
        let dx = f32(x) - cx;
        let dy = f32(y) - cy;
        var r = px.x;
        if (dx * dx + dy * dy <= r2) {
            let rf = f32(px.x);
            let gf = f32(px.y);
            let bf = f32(px.z);
            if (rf > 50.0 && rf > gf * 1.6 && rf > bf * 1.6) {
                r = u32(round_pos(clamp((gf + bf) / 2.0, 0.0, 255.0)));
            }
        }
        dst[gid] = pack(vec4<u32>(r, px.y, px.z, px.w));
    }
}

@compute @workgroup_size(256)
fn fill_light(@builtin(global_invocation_id) gid3: vec3<u32>, @builtin(num_workgroups) nwg3: vec3<u32>) {
    let total = p.u0.w * p.u1.x;
    let stride = nwg3.x * 256u;
    let t = clamp(p.f0.x, 0.0, 1.0);
    for (var gid = gid3.x; gid < total; gid += stride) {
        let px = unpack(src[gid]);
        let r = f32(px.x); let g = f32(px.y); let b = f32(px.z);
        let wr = 1.0 - r / 255.0; let wg = 1.0 - g / 255.0; let wb = 1.0 - b / 255.0;
        dst[gid] = pack(vec4<u32>(
            clamp_u8(r + t * 90.0 * wr * wr),
            clamp_u8(g + t * 90.0 * wg * wg),
            clamp_u8(b + t * 90.0 * wb * wb),
            px.w));
    }
}

@compute @workgroup_size(256)
fn highlights(@builtin(global_invocation_id) gid3: vec3<u32>, @builtin(num_workgroups) nwg3: vec3<u32>) {
    let total = p.u0.w * p.u1.x;
    let stride = nwg3.x * 256u;
    let t = clamp(p.f0.x, -1.0, 1.0);
    for (var gid = gid3.x; gid < total; gid += stride) {
        let px = unpack(src[gid]);
        let r = f32(px.x); let g = f32(px.y); let b = f32(px.z);
        let wr = r / 255.0; let wg = g / 255.0; let wb = b / 255.0;
        dst[gid] = pack(vec4<u32>(
            clamp_u8(r + t * 70.0 * wr * wr),
            clamp_u8(g + t * 70.0 * wg * wg),
            clamp_u8(b + t * 70.0 * wb * wb),
            px.w));
    }
}

@compute @workgroup_size(256)
fn shadows(@builtin(global_invocation_id) gid3: vec3<u32>, @builtin(num_workgroups) nwg3: vec3<u32>) {
    let total = p.u0.w * p.u1.x;
    let stride = nwg3.x * 256u;
    let t = clamp(p.f0.x, -1.0, 1.0);
    for (var gid = gid3.x; gid < total; gid += stride) {
        let px = unpack(src[gid]);
        let r = f32(px.x); let g = f32(px.y); let b = f32(px.z);
        let wr = 1.0 - r / 255.0; let wg = 1.0 - g / 255.0; let wb = 1.0 - b / 255.0;
        dst[gid] = pack(vec4<u32>(
            clamp_u8(r + t * 70.0 * wr * wr),
            clamp_u8(g + t * 70.0 * wg * wg),
            clamp_u8(b + t * 70.0 * wb * wb),
            px.w));
    }
}

@compute @workgroup_size(256)
fn temperature(@builtin(global_invocation_id) gid3: vec3<u32>, @builtin(num_workgroups) nwg3: vec3<u32>) {
    let total = p.u0.w * p.u1.x;
    let stride = nwg3.x * 256u;
    let t = clamp(p.f0.x, -1.0, 1.0);
    let dr = t * 28.0;
    let db = -t * 28.0;
    for (var gid = gid3.x; gid < total; gid += stride) {
        let px = unpack(src[gid]);
        dst[gid] = pack(vec4<u32>(
            clamp_u8(f32(px.x) + dr), px.y,
            clamp_u8(f32(px.z) + db), px.w));
    }
}

@compute @workgroup_size(256)
fn saturation(@builtin(global_invocation_id) gid3: vec3<u32>, @builtin(num_workgroups) nwg3: vec3<u32>) {
    let total = p.u0.w * p.u1.x;
    let stride = nwg3.x * 256u;
    let k = 1.0 + clamp(p.f0.x, -1.0, 1.0);
    for (var gid = gid3.x; gid < total; gid += stride) {
        let px = unpack(src[gid]);
        let r = f32(px.x); let g = f32(px.y); let b = f32(px.z);
        let y = luma(r, g, b);
        dst[gid] = pack(vec4<u32>(
            clamp_u8(y + (r - y) * k),
            clamp_u8(y + (g - y) * k),
            clamp_u8(y + (b - y) * k),
            px.w));
    }
}

@compute @workgroup_size(256)
fn contrast(@builtin(global_invocation_id) gid3: vec3<u32>, @builtin(num_workgroups) nwg3: vec3<u32>) {
    let total = p.u0.w * p.u1.x;
    let stride = nwg3.x * 256u;
    let k = 1.0 + clamp(p.f0.x, -1.0, 1.0) * 0.9;
    for (var gid = gid3.x; gid < total; gid += stride) {
        let px = unpack(src[gid]);
        dst[gid] = pack(vec4<u32>(
            clamp_u8(128.0 + (f32(px.x) - 128.0) * k),
            clamp_u8(128.0 + (f32(px.y) - 128.0) * k),
            clamp_u8(128.0 + (f32(px.z) - 128.0) * k),
            px.w));
    }
}

@compute @workgroup_size(256)
fn auto_contrast(@builtin(global_invocation_id) gid3: vec3<u32>, @builtin(num_workgroups) nwg3: vec3<u32>) {
    let total = p.u0.w * p.u1.x;
    let stride = nwg3.x * 256u;
    for (var gid = gid3.x; gid < total; gid += stride) {
        let px = unpack(src[gid]);
        dst[gid] = pack(vec4<u32>(table[px.x], table[px.y], table[px.z], px.w));
    }
}

@compute @workgroup_size(256)
fn gains(@builtin(global_invocation_id) gid3: vec3<u32>, @builtin(num_workgroups) nwg3: vec3<u32>) {
    let total = p.u0.w * p.u1.x;
    let stride = nwg3.x * 256u;
    let g = p.f0;
    for (var gid = gid3.x; gid < total; gid += stride) {
        let px = unpack(src[gid]);
        dst[gid] = pack(vec4<u32>(
            clamp_u8(f32(px.x) * g.x),
            clamp_u8(f32(px.y) * g.y),
            clamp_u8(f32(px.z) * g.z),
            px.w));
    }
}

@compute @workgroup_size(256)
fn grain(@builtin(global_invocation_id) gid3: vec3<u32>, @builtin(num_workgroups) nwg3: vec3<u32>) {
    let total = p.u0.w * p.u1.x;
    let stride = nwg3.x * 256u;
    let amp = p.f0.x;
    for (var gid = gid3.x; gid < total; gid += stride) {
        let px = unpack(src[gid]);
        let idx: u32 = gid;
        let lcg_lo = idx * 1284865837u + 4150755663u;
        let lcg_carry = select(0u, 1u, lcg_lo < 4150755663u);
        let lcg_hi = idx * 1481765933u + mul_hi(idx, 1284865837u) + 335903614u + lcg_carry;
        let s_lo = lcg_lo ^ (lcg_hi >> 1u);
        let s_hi = lcg_hi;
        let rem = ((s_hi % 2000u) * 1296u + (s_lo % 2000u)) % 2000u;
        let n = (f32(rem) / 1000.0 - 1.0) * amp;
        dst[gid] = pack(vec4<u32>(
            clamp_u8(f32(px.x) + n),
            clamp_u8(f32(px.y) + n),
            clamp_u8(f32(px.z) + n),
            px.w));
    }
}

@compute @workgroup_size(256)
fn sepia(@builtin(global_invocation_id) gid3: vec3<u32>, @builtin(num_workgroups) nwg3: vec3<u32>) {
    let total = p.u0.w * p.u1.x;
    let stride = nwg3.x * 256u;
    let t = clamp(p.f0.x, 0.0, 1.0);
    for (var gid = gid3.x; gid < total; gid += stride) {
        let px = unpack(src[gid]);
        let r = f32(px.x); let g = f32(px.y); let b = f32(px.z);
        let sr = 0.393 * r + 0.769 * g + 0.189 * b;
        let sg = 0.349 * r + 0.686 * g + 0.168 * b;
        let sb = 0.272 * r + 0.534 * g + 0.131 * b;
        dst[gid] = pack(vec4<u32>(
            clamp_u8(r + (sr - r) * t),
            clamp_u8(g + (sg - g) * t),
            clamp_u8(b + (sb - b) * t),
            px.w));
    }
}

@compute @workgroup_size(256)
fn bw(@builtin(global_invocation_id) gid3: vec3<u32>, @builtin(num_workgroups) nwg3: vec3<u32>) {
    let total = p.u0.w * p.u1.x;
    let stride = nwg3.x * 256u;
    for (var gid = gid3.x; gid < total; gid += stride) {
        let px = unpack(src[gid]);
        let y = luma(f32(px.x), f32(px.y), f32(px.z));
        let v = clamp_u8(y);
        dst[gid] = pack(vec4<u32>(v, v, v, px.w));
    }
}

@compute @workgroup_size(256)
fn warmth(@builtin(global_invocation_id) gid3: vec3<u32>, @builtin(num_workgroups) nwg3: vec3<u32>) {
    let total = p.u0.w * p.u1.x;
    let stride = nwg3.x * 256u;
    let t = clamp(p.f0.x, 0.0, 1.0);
    for (var gid = gid3.x; gid < total; gid += stride) {
        let px = unpack(src[gid]);
        dst[gid] = pack(vec4<u32>(
            clamp_u8(f32(px.x) + 18.0 * t),
            clamp_u8(f32(px.y) + 6.0 * t),
            clamp_u8(f32(px.z) - 16.0 * t),
            px.w));
    }
}

@compute @workgroup_size(256)
fn tint(@builtin(global_invocation_id) gid3: vec3<u32>, @builtin(num_workgroups) nwg3: vec3<u32>) {
    let total = p.u0.w * p.u1.x;
    let stride = nwg3.x * 256u;
    let k = p.f0.x * 0.55;
    let tc = p.f1;
    for (var gid = gid3.x; gid < total; gid += stride) {
        let px = unpack(src[gid]);
        let r = f32(px.x); let g = f32(px.y); let b = f32(px.z);
        let y = luma(r, g, b) / 255.0;
        dst[gid] = pack(vec4<u32>(
            clamp_u8(r * (1.0 - k) + tc.x * y * k * 1.4),
            clamp_u8(g * (1.0 - k) + tc.y * y * k * 1.4),
            clamp_u8(b * (1.0 - k) + tc.z * y * k * 1.4),
            px.w));
    }
}

@compute @workgroup_size(256)
fn filter_bw(@builtin(global_invocation_id) gid3: vec3<u32>, @builtin(num_workgroups) nwg3: vec3<u32>) {
    let total = p.u0.w * p.u1.x;
    let stride = nwg3.x * 256u;
    let t = clamp(p.f0.x, 0.0, 1.0);
    for (var gid = gid3.x; gid < total; gid += stride) {
        let px = unpack(src[gid]);
        let y0 = luma(f32(px.x), f32(px.y), f32(px.z));
        let y = 128.0 + (y0 - 128.0) * (1.0 + 0.55 * t);
        dst[gid] = pack(vec4<u32>(
            clamp_u8(y * (1.0 - t) + (y - 6.0) * t + 6.0 - 6.0 * t),
            clamp_u8(y),
            clamp_u8(y + 8.0 * t),
            px.w));
    }
}

@compute @workgroup_size(256)
fn partial_bw(@builtin(global_invocation_id) gid3: vec3<u32>, @builtin(num_workgroups) nwg3: vec3<u32>) {
    let dw = p.u0.w;
    let dh = p.u1.x;
    let stride = nwg3.x * 256u;
    let cx = p.f0.x; let cy = p.f0.y;
    let rr = max(p.f0.z, 0.01);
    let feather = p.f0.w;
    for (var gid = gid3.x; gid < dw * dh; gid += stride) {
        let px = unpack(src[gid]);
        let x = gid % dw;
        let y = gid / dw;
        let nx = (f32(x) / f32(dw) - cx) / rr;
        let ny = (f32(y) / f32(dh) - cy) / rr;
        let d = sqrt(nx * nx + ny * ny);
        var keep = 1.0;
        if (d >= 1.0 + feather) {
            keep = 0.0;
        } else if (d > 1.0) {
            keep = 1.0 - (d - 1.0) / feather;
        }
        let r = f32(px.x); let g = f32(px.y); let b = f32(px.z);
        let y_l = luma(r, g, b);
        dst[gid] = pack(vec4<u32>(
            clamp_u8(r * keep + y_l * (1.0 - keep)),
            clamp_u8(g * keep + y_l * (1.0 - keep)),
            clamp_u8(b * keep + y_l * (1.0 - keep)),
            px.w));
    }
}

@compute @workgroup_size(256)
fn gradient_tint(@builtin(global_invocation_id) gid3: vec3<u32>, @builtin(num_workgroups) nwg3: vec3<u32>) {
    let dw = p.u0.w;
    let dh = p.u1.x;
    let stride = nwg3.x * 256u;
    let amount = p.f0.x;
    let tc = p.f1;
    for (var gid = gid3.x; gid < dw * dh; gid += stride) {
        let px = unpack(src[gid]);
        let r = f32(px.x); let g = f32(px.y); let b = f32(px.z);
        let y = gid / dw;
        let fy = f32(y) / f32(dh);
        let k = amount * fy * 0.7;
        let y_l = luma(r, g, b) / 255.0;
        dst[gid] = pack(vec4<u32>(
            clamp_u8(r * (1.0 - k) + tc.x * y_l * k),
            clamp_u8(g * (1.0 - k) + tc.y * y_l * k),
            clamp_u8(b * (1.0 - k) + tc.z * y_l * k),
            px.w));
    }
}

@compute @workgroup_size(256)
fn sharpen(@builtin(global_invocation_id) gid3: vec3<u32>, @builtin(num_workgroups) nwg3: vec3<u32>) {
    let total = p.u0.w * p.u1.x;
    let stride = nwg3.x * 256u;
    let t = clamp(p.f0.x, 0.0, 1.0);
    let k = 1.5 * t;
    for (var gid = gid3.x; gid < total; gid += stride) {
        let px = unpack(src[gid]);
        let bl = unpack(aux[gid]);
        dst[gid] = pack(vec4<u32>(
            clamp_u8(f32(px.x) + (f32(px.x) - f32(bl.x)) * k),
            clamp_u8(f32(px.y) + (f32(px.y) - f32(bl.y)) * k),
            clamp_u8(f32(px.z) + (f32(px.z) - f32(bl.z)) * k),
            px.w));
    }
}

@compute @workgroup_size(256)
fn soft_focus(@builtin(global_invocation_id) gid3: vec3<u32>, @builtin(num_workgroups) nwg3: vec3<u32>) {
    let total = p.u0.w * p.u1.x;
    let stride = nwg3.x * 256u;
    let t = clamp(p.f0.x, 0.0, 1.0);
    let k = t * 0.7;
    let om = 1.0 - k;
    for (var gid = gid3.x; gid < total; gid += stride) {
        let px = unpack(src[gid]);
        let bl = unpack(aux[gid]);
        dst[gid] = pack(vec4<u32>(
            clamp_u8(f32(px.x) * om + f32(bl.x) * k),
            clamp_u8(f32(px.y) * om + f32(bl.y) * k),
            clamp_u8(f32(px.z) * om + f32(bl.z) * k),
            px.w));
    }
}

@compute @workgroup_size(256)
fn glow(@builtin(global_invocation_id) gid3: vec3<u32>, @builtin(num_workgroups) nwg3: vec3<u32>) {
    let total = p.u0.w * p.u1.x;
    let stride = nwg3.x * 256u;
    let t = clamp(p.f0.x, 0.0, 1.0);
    for (var gid = gid3.x; gid < total; gid += stride) {
        let px = unpack(src[gid]);
        let bl = unpack(aux[gid]);
        let br = f32(px.x) / 255.0; let ar = f32(bl.x) / 255.0;
        let bg = f32(px.y) / 255.0; let ag = f32(bl.y) / 255.0;
        let bb = f32(px.z) / 255.0; let ab = f32(bl.z) / 255.0;
        let sr = 1.0 - (1.0 - br) * (1.0 - ar);
        let sg = 1.0 - (1.0 - bg) * (1.0 - ag);
        let sb = 1.0 - (1.0 - bb) * (1.0 - ab);
        dst[gid] = pack(vec4<u32>(
            clamp_u8((br + (sr - br) * t) * 255.0),
            clamp_u8((bg + (sg - bg) * t) * 255.0),
            clamp_u8((bb + (sb - bb) * t) * 255.0),
            px.w));
    }
}
