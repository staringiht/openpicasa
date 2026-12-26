// OpenPicasa GPU 像素/几何/滤镜算子（自写 wgpu compute 管线）。
// 绑定统一：src/dst 打包 RGBA8（u32 低字节 R），table 为自动对比度 256 项 u8 表，
// aux 为箱式模糊结果（非模糊算子绑定 src 自身）。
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

fn getp(i: u32) -> vec4<u32> {
    return unpack(src[i]);
}

fn bil_ch(a: u32, b: u32, d: u32, e: u32, fx: f32, fy: f32) -> u32 {
    let af = f32(a);
    let bf = f32(b);
    let df = f32(d);
    let ef = f32(e);
    let top = af + (bf - af) * fx;
    let bot = df + (ef - df) * fx;
    return u32(round_pos(clamp(top + (bot - top) * fy, 0.0, 255.0)));
}

fn bilinear_at(sw: u32, sh: u32, sx: f32, sy: f32) -> vec3<u32> {
    let cx = clamp(sx, 0.0, f32(sw - 1u));
    let cy = clamp(sy, 0.0, f32(sh - 1u));
    let x0 = u32(floor(cx));
    let y0 = u32(floor(cy));
    let x1 = min(x0 + 1u, sw - 1u);
    let y1 = min(y0 + 1u, sh - 1u);
    let fx = cx - f32(x0);
    let fy = cy - f32(y0);
    let p00 = getp(y0 * sw + x0);
    let p10 = getp(y0 * sw + x1);
    let p01 = getp(y1 * sw + x0);
    let p11 = getp(y1 * sw + x1);
    return vec3<u32>(
        bil_ch(p00.x, p10.x, p01.x, p11.x, fx, fy),
        bil_ch(p00.y, p10.y, p01.y, p11.y, fx, fy),
        bil_ch(p00.z, p10.z, p01.z, p11.z, fx, fy));
}

// 32x32 -> 64 位乘法的高 32 位（WGSL 只有 32 位整数，颗粒噪声的 LCG 需手算）。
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
fn main(@builtin(global_invocation_id) gid3: vec3<u32>,
        @builtin(num_workgroups) nwg3: vec3<u32>) {
    let dw = p.u0.w;
    let dh = p.u1.x;
    let sw = p.u0.y;
    let sh = p.u0.z;
    let op = p.u0.x;
    let stride = nwg3.x * 256u;
    for (var gid = gid3.x; gid < dw * dh; gid += stride) {
    let x = gid % dw;
    let y = gid / dw;

    switch op {
        case 0u, 53u: {
            // 0 = identity；53 = 合白底（alpha 混合后写不透明）
            let px = getp(gid);
            if (op == 0u) {
                dst[gid] = src[gid];
            } else {
                let a = px.w;
                let r = (px.x * a + 255u * (255u - a)) / 255u;
                let g = (px.y * a + 255u * (255u - a)) / 255u;
                let b = (px.z * a + 255u * (255u - a)) / 255u;
                dst[gid] = pack(vec4<u32>(r, g, b, 255u));
            }
        }
        case 1u: {
            // 顺时针 90°
            let sx = y;
            let sy = sh - 1u - x;
            dst[gid] = src[sy * sw + sx];
        }
        case 2u: {
            // 逆时针 90°
            let sx = sw - 1u - y;
            let sy = x;
            dst[gid] = src[sy * sw + sx];
        }
        case 3u: {
            let sx = sw - 1u - x;
            let sy = y;
            dst[gid] = src[sy * sw + sx];
        }
        case 4u: {
            let sx = x;
            let sy = sh - 1u - y;
            dst[gid] = src[sy * sw + sx];
        }
        case 5u: {
            let sx = sw - 1u - x;
            let sy = sh - 1u - y;
            dst[gid] = src[sy * sw + sx];
        }
        case 6u: {
            // EXIF 5：转置
            let sx = y;
            let sy = x;
            dst[gid] = src[sy * sw + sx];
        }
        case 7u: {
            // EXIF 7：副对角线镜像
            let sx = sw - 1u - y;
            let sy = sh - 1u - x;
            dst[gid] = src[sy * sw + sx];
        }
        case 20u: {
            // 剪裁（x0/y0 已由宿主按 CPU 规则算好）
            let x0 = p.u1.y;
            let y0 = p.u1.z;
            dst[gid] = src[(y0 + y) * sw + (x0 + x)];
        }
        case 21u: {
            // 拉直：双线性采样，四角铺满
            let cw = p.f0.w;
            let ch = p.f1.x;
            let dx = f32(x) + 0.5 - cw;
            let dy = f32(y) + 0.5 - ch;
            let cosv = p.f0.x;
            let sinv = p.f0.y;
            let s = p.f0.z;
            let sx = (dx * cosv + dy * sinv) / s + cw - 0.5;
            let sy = (-dx * sinv + dy * cosv) / s + ch - 0.5;
            let rgb = bilinear_at(sw, sh, sx, sy);
            dst[gid] = pack(vec4<u32>(rgb.x, rgb.y, rgb.z, 255u));
        }
        case 22u: {
            // 红眼
            let px = getp(gid);
            let dx = f32(x) - p.f0.x;
            let dy = f32(y) - p.f0.y;
            var r = px.x;
            if (dx * dx + dy * dy <= p.f0.z) {
                let rf = f32(px.x);
                let gf = f32(px.y);
                let bf = f32(px.z);
                if (rf > 50.0 && rf > gf * 1.6 && rf > bf * 1.6) {
                    r = u32(round_pos(clamp((gf + bf) / 2.0, 0.0, 255.0)));
                }
            }
            dst[gid] = pack(vec4<u32>(r, px.y, px.z, px.w));
        }
        case 30u: {
            // 补光
            let px = getp(gid);
            let t = clamp(p.f0.x, 0.0, 1.0);
            let r = f32(px.x); let g = f32(px.y); let b = f32(px.z);
            let wr = 1.0 - r / 255.0; let wg = 1.0 - g / 255.0; let wb = 1.0 - b / 255.0;
            dst[gid] = pack(vec4<u32>(
                clamp_u8(r + t * 90.0 * wr * wr),
                clamp_u8(g + t * 90.0 * wg * wg),
                clamp_u8(b + t * 90.0 * wb * wb),
                px.w));
        }
        case 31u: {
            // 高光
            let px = getp(gid);
            let t = clamp(p.f0.x, -1.0, 1.0);
            let r = f32(px.x); let g = f32(px.y); let b = f32(px.z);
            let wr = r / 255.0; let wg = g / 255.0; let wb = b / 255.0;
            dst[gid] = pack(vec4<u32>(
                clamp_u8(r + t * 70.0 * wr * wr),
                clamp_u8(g + t * 70.0 * wg * wg),
                clamp_u8(b + t * 70.0 * wb * wb),
                px.w));
        }
        case 32u: {
            // 阴影
            let px = getp(gid);
            let t = clamp(p.f0.x, -1.0, 1.0);
            let r = f32(px.x); let g = f32(px.y); let b = f32(px.z);
            let wr = 1.0 - r / 255.0; let wg = 1.0 - g / 255.0; let wb = 1.0 - b / 255.0;
            dst[gid] = pack(vec4<u32>(
                clamp_u8(r + t * 70.0 * wr * wr),
                clamp_u8(g + t * 70.0 * wg * wg),
                clamp_u8(b + t * 70.0 * wb * wb),
                px.w));
        }
        case 33u: {
            // 色温
            let px = getp(gid);
            let t = clamp(p.f0.x, -1.0, 1.0);
            let dr = t * 28.0;
            let db = -t * 28.0;
            dst[gid] = pack(vec4<u32>(
                clamp_u8(f32(px.x) + dr), px.y,
                clamp_u8(f32(px.z) + db), px.w));
        }
        case 34u: {
            // 饱和度
            let px = getp(gid);
            let k = 1.0 + clamp(p.f0.x, -1.0, 1.0);
            let r = f32(px.x); let g = f32(px.y); let b = f32(px.z);
            let y = luma(r, g, b);
            dst[gid] = pack(vec4<u32>(
                clamp_u8(y + (r - y) * k),
                clamp_u8(y + (g - y) * k),
                clamp_u8(y + (b - y) * k),
                px.w));
        }
        case 35u: {
            // 对比度
            let px = getp(gid);
            let k = 1.0 + clamp(p.f0.x, -1.0, 1.0) * 0.9;
            dst[gid] = pack(vec4<u32>(
                clamp_u8(128.0 + (f32(px.x) - 128.0) * k),
                clamp_u8(128.0 + (f32(px.y) - 128.0) * k),
                clamp_u8(128.0 + (f32(px.z) - 128.0) * k),
                px.w));
        }
        case 36u: {
            // 自动对比度：宿主已生成 256 项表
            let px = getp(gid);
            dst[gid] = pack(vec4<u32>(table[px.x], table[px.y], table[px.z], px.w));
        }
        case 37u, 38u: {
            // 自动调色 / 中性色：宿主算好增益
            let px = getp(gid);
            let gains = p.f0;
            dst[gid] = pack(vec4<u32>(
                clamp_u8(f32(px.x) * gains.x),
                clamp_u8(f32(px.y) * gains.y),
                clamp_u8(f32(px.z) * gains.z),
                px.w));
        }
        case 40u: {
            // 胶片颗粒：精确复刻 CPU 的 u64 LCG（双 32 位手算）
            let px = getp(gid);
            let idx: u32 = y * dw + x;
            let lcg_lo = idx * 1284865837u + 4150755663u;
            let lcg_carry = select(0u, 1u, lcg_lo < 4150755663u);
            let lcg_hi = idx * 1481765933u + mul_hi(idx, 1284865837u) + 335903614u + lcg_carry;
            let s_lo = lcg_lo ^ (lcg_hi >> 1u);
            let s_hi = lcg_hi;
            let rem = ((s_hi % 2000u) * 1296u + (s_lo % 2000u)) % 2000u;
            let n = (f32(rem) / 1000.0 - 1.0) * p.f0.x;
            dst[gid] = pack(vec4<u32>(
                clamp_u8(f32(px.x) + n),
                clamp_u8(f32(px.y) + n),
                clamp_u8(f32(px.z) + n),
                px.w));
        }
        case 41u: {
            // 褐色
            let px = getp(gid);
            let t = clamp(p.f0.x, 0.0, 1.0);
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
        case 42u: {
            let px = getp(gid);
            let y = luma(f32(px.x), f32(px.y), f32(px.z));
            let v = clamp_u8(y);
            dst[gid] = pack(vec4<u32>(v, v, v, px.w));
        }
        case 43u: {
            // 暖化
            let px = getp(gid);
            let t = clamp(p.f0.x, 0.0, 1.0);
            dst[gid] = pack(vec4<u32>(
                clamp_u8(f32(px.x) + 18.0 * t),
                clamp_u8(f32(px.y) + 6.0 * t),
                clamp_u8(f32(px.z) - 16.0 * t),
                px.w));
        }
        case 44u: {
            // 着色
            let px = getp(gid);
            let r = f32(px.x); let g = f32(px.y); let b = f32(px.z);
            let y = luma(r, g, b) / 255.0;
            let k = p.f0.x * 0.55;
            let tc = p.f1;
            dst[gid] = pack(vec4<u32>(
                clamp_u8(r * (1.0 - k) + tc.x * y * k * 1.4),
                clamp_u8(g * (1.0 - k) + tc.y * y * k * 1.4),
                clamp_u8(b * (1.0 - k) + tc.z * y * k * 1.4),
                px.w));
        }
        case 45u: {
            // 滤镜黑白
            let px = getp(gid);
            let t = clamp(p.f0.x, 0.0, 1.0);
            let y0 = luma(f32(px.x), f32(px.y), f32(px.z));
            let y = 128.0 + (y0 - 128.0) * (1.0 + 0.55 * t);
            dst[gid] = pack(vec4<u32>(
                clamp_u8(y * (1.0 - t) + (y - 6.0) * t + 6.0 - 6.0 * t),
                clamp_u8(y),
                clamp_u8(y + 8.0 * t),
                px.w));
        }
        case 46u: {
            // 局部黑白
            let px = getp(gid);
            let cx = p.f0.x; let cy = p.f0.y;
            let rr = max(p.f0.z, 0.01);
            let feather = p.f0.w;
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
        case 47u: {
            // 渐变着色
            let px = getp(gid);
            let r = f32(px.x); let g = f32(px.y); let b = f32(px.z);
            let fy = f32(y) / f32(dh);
            let k = p.f0.x * fy * 0.7;
            let y_l = luma(r, g, b) / 255.0;
            let tc = p.f1;
            dst[gid] = pack(vec4<u32>(
                clamp_u8(r * (1.0 - k) + tc.x * y_l * k),
                clamp_u8(g * (1.0 - k) + tc.y * y_l * k),
                clamp_u8(b * (1.0 - k) + tc.z * y_l * k),
                px.w));
        }
        case 50u: {
            // 锐化：原图 + (原图 - 模糊) * 1.5t
            let px = getp(gid);
            let bl = unpack(aux[gid]);
            let t = clamp(p.f0.x, 0.0, 1.0);
            dst[gid] = pack(vec4<u32>(
                clamp_u8(f32(px.x) + (f32(px.x) - f32(bl.x)) * (1.5 * t)),
                clamp_u8(f32(px.y) + (f32(px.y) - f32(bl.y)) * (1.5 * t)),
                clamp_u8(f32(px.z) + (f32(px.z) - f32(bl.z)) * (1.5 * t)),
                px.w));
        }
        case 51u: {
            // 柔焦
            let px = getp(gid);
            let bl = unpack(aux[gid]);
            let t = clamp(p.f0.x, 0.0, 1.0);
            let k = t * 0.7;
            dst[gid] = pack(vec4<u32>(
                clamp_u8(f32(px.x) * (1.0 - k) + f32(bl.x) * k),
                clamp_u8(f32(px.y) * (1.0 - k) + f32(bl.y) * k),
                clamp_u8(f32(px.z) * (1.0 - k) + f32(bl.z) * k),
                px.w));
        }
        case 52u: {
            // 辉光（滤色叠加）
            let px = getp(gid);
            let bl = unpack(aux[gid]);
            let t = clamp(p.f0.x, 0.0, 1.0);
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
        default: {
            dst[gid] = src[gid];
        }
    }
    }
}
