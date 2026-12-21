#!/usr/bin/env python3
"""从 packaging/logo.png 生成多尺寸应用图标（只用 Python 标准库，不依赖 Pillow）。

logo.png 是一张白底 1024×1024 的圆形徽标，直接当图标用有两个问题：
  1. 白底是方形的，放到深色停靠栏/面板上会变成一块白方块；
  2. 圆盘只占画布 70%，缩到 24px 时整体偏小，比同排其它图标"瘦一圈"。
所以这里不再直接用白底圆盘，而是模仿 macOS 自带 Safari 浏览器的图标：
  · 一块占画布约 80.5% 的白色圆角方形（超椭圆）底板，顶部接近纯白、
    向下渐变成浅灰，并自带一圈很淡的向下投影；
  · 从 logo.png 里只取高饱和的彩色 pinwheel（按色度 chroma 取 alpha），
    居中放到白底板上（约底板宽度的 80%），再给它叠一层柔和投影；
  · 最后按面积平均下采样到各个尺寸。

面积平均下采样在**预乘 alpha**空间里做，否则透明边缘会出现一圈发黑的脏边。

用法：
  # Linux hicolor 主题
  python3 packaging/make_icons.py --logo packaging/logo.png --hicolor /tmp/icons

  # macOS .iconset（由 make_icon.py 调用，不在这里拼 icns）
  python3 packaging/make_icons.py --logo packaging/logo.png --iconset /tmp/OpenPicasa.iconset

  # 单个文件：给二进制内嵌的窗口图标用（crates/picasa-ui/assets/logo-256.png）
  python3 packaging/make_icons.py --logo packaging/logo.png --single packaging/logo-256.png
"""

import argparse
import math
import os
import struct
import sys
import zlib

# 三通道同时 >= 该值即视为背景白（实测底噪是 253~254，纯白只有零星像素）
WHITE_CUTOFF = 250
# 圆盘外接框之外再留一点空，避免缩到小尺寸时边缘贴到画布边上
MARGIN = 0.03

# hicolor 主题要的尺寸（16/24 给面板和小列表，48 给启动器，256/512 给预览）
HICOLOR_SIZES = (16, 24, 32, 48, 64, 128, 256, 512)


# --------------------------------------------------------------------------- PNG 读写


def _paeth(a, b, c):
    p = a + b - c
    pa, pb, pc = abs(p - a), abs(p - b), abs(p - c)
    if pa <= pb and pa <= pc:
        return a
    if pb <= pc:
        return b
    return c


def read_png(path):
    """读 8bit 非隔行 PNG，返回 (w, h, RGBA bytearray)。"""
    data = open(path, "rb").read()
    if data[:8] != b"\x89PNG\r\n\x1a\n":
        raise ValueError(f"{path} 不是 PNG")

    pos = 8
    idat = bytearray()
    ihdr = None
    while pos < len(data):
        length = struct.unpack(">I", data[pos:pos + 4])[0]
        tag = data[pos + 4:pos + 8]
        body = data[pos + 8:pos + 8 + length]
        if tag == b"IHDR":
            ihdr = struct.unpack(">IIBBBBB", body)
        elif tag == b"IDAT":
            idat += body
        elif tag == b"IEND":
            break
        pos += 12 + length

    if ihdr is None:
        raise ValueError(f"{path} 缺少 IHDR")
    w, h, depth, color_type, _, _, interlace = ihdr
    if depth != 8 or interlace != 0:
        raise ValueError(f"只支持 8bit 非隔行 PNG（当前 depth={depth} interlace={interlace}）")
    if color_type == 3:
        raise ValueError("不支持调色板 PNG，请先另存为 RGB 或 RGBA")
    channels = {0: 1, 2: 3, 4: 2, 6: 4}[color_type]

    raw = zlib.decompress(bytes(idat))
    stride = w * channels
    rgba = bytearray(w * h * 4)
    prev = bytearray(stride)
    pos = 0
    for y in range(h):
        ftype = raw[pos]
        pos += 1
        line = bytearray(raw[pos:pos + stride])
        pos += stride
        if ftype == 1:
            for x in range(channels, stride):
                line[x] = (line[x] + line[x - channels]) & 0xFF
        elif ftype == 2:
            for x in range(stride):
                line[x] = (line[x] + prev[x]) & 0xFF
        elif ftype == 3:
            for x in range(stride):
                a = line[x - channels] if x >= channels else 0
                line[x] = (line[x] + ((a + prev[x]) >> 1)) & 0xFF
        elif ftype == 4:
            for x in range(stride):
                a = line[x - channels] if x >= channels else 0
                line[x] = (line[x] + _paeth(a, prev[x], prev[x - channels] if x >= channels else 0)) & 0xFF
        elif ftype != 0:
            raise ValueError(f"未知的行过滤类型 {ftype}")

        obase = y * w * 4
        if channels == 4:
            rgba[obase:obase + w * 4] = line
        elif channels == 3:
            for x in range(w):
                s = x * 3
                d = obase + x * 4
                rgba[d] = line[s]
                rgba[d + 1] = line[s + 1]
                rgba[d + 2] = line[s + 2]
                rgba[d + 3] = 255
        elif channels == 2:
            for x in range(w):
                d = obase + x * 4
                g = line[x * 2]
                rgba[d] = rgba[d + 1] = rgba[d + 2] = g
                rgba[d + 3] = line[x * 2 + 1]
        else:  # 灰度
            for x in range(w):
                d = obase + x * 4
                g = line[x]
                rgba[d] = rgba[d + 1] = rgba[d + 2] = g
                rgba[d + 3] = 255
        prev = line
    return w, h, rgba


def write_png(path, width, height, pixels):
    """写 RGBA PNG（filter 0）；pixels 为 row-major 的 rgba 字节。"""
    raw = bytearray()
    stride = width * 4
    for y in range(height):
        raw.append(0)
        raw += pixels[y * stride:(y + 1) * stride]

    def chunk(tag, data):
        out = struct.pack(">I", len(data)) + tag + data
        return out + struct.pack(">I", zlib.crc32(tag + data) & 0xFFFFFFFF)

    png = b"\x89PNG\r\n\x1a\n"
    png += chunk(b"IHDR", struct.pack(">IIBBBBB", width, height, 8, 6, 0, 0, 0))
    png += chunk(b"IDAT", zlib.compress(bytes(raw), 9))
    png += chunk(b"IEND", b"")
    os.makedirs(os.path.dirname(os.path.abspath(path)), exist_ok=True)
    with open(path, "wb") as f:
        f.write(png)


# --------------------------------------------------------------------------- 裁圆


def non_white_bbox(pixels, w, h):
    """返回非白像素的外接框 (x0, y0, x1, y1)，含端点。"""
    x0, y0, x1, y1 = w, h, -1, -1
    for y in range(h):
        base = y * w * 4
        row_min = w
        row_max = -1
        for x in range(w):
            o = base + x * 4
            if pixels[o] < WHITE_CUTOFF or pixels[o + 1] < WHITE_CUTOFF or pixels[o + 2] < WHITE_CUTOFF:
                if x < row_min:
                    row_min = x
                row_max = x
        if row_max >= 0:
            if row_min < x0:
                x0 = row_min
            if row_max > x1:
                x1 = row_max
            if y < y0:
                y0 = y
            y1 = y
    if x1 < 0:
        raise ValueError("图像里找不到非白内容，是不是全白？")
    return x0, y0, x1, y1


def make_badge(pixels, w, h, margin=MARGIN):
    """裁到圆盘外接正方形并挖掉圆外像素，返回 (side, side, RGBA)。"""
    x0, y0, x1, y1 = non_white_bbox(pixels, w, h)
    cx = (x0 + x1 + 1) / 2.0
    cy = (y0 + y1 + 1) / 2.0
    radius = max(x1 - x0 + 1, y1 - y0 + 1) / 2.0
    side = int(round(radius * 2 * (1 + margin)))
    left = cx - side / 2.0
    top = cy - side / 2.0

    out = bytearray(side * side * 4)
    for dy in range(side):
        sy = top + dy + 0.5
        src_y = int(sy)
        if src_y < 0 or src_y >= h:
            continue
        obase = dy * side * 4
        for dx in range(side):
            sx = left + dx + 0.5
            # 到圆心的距离决定覆盖度：内侧满覆盖，边缘 1px 渐变到 0
            ddx = sx - cx
            ddy = sy - cy
            cov = radius + 0.5 - (ddx * ddx + ddy * ddy) ** 0.5
            if cov <= 0.0:
                continue
            src_x = int(sx)
            if src_x < 0 or src_x >= w:
                continue
            s = (src_y * w + src_x) * 4
            d = obase + dx * 4
            out[d] = pixels[s]
            out[d + 1] = pixels[s + 1]
            out[d + 2] = pixels[s + 2]
            out[d + 3] = 255 if cov >= 1.0 else int(255 * cov)
    return side, side, out


# --------------------------------------------------------------------------- Safari 风格底板

# 以下比例都是从 macOS 自带的 Safari 图标（256px 导出）上量出来的：
#   · 白色底板是占画布 80.5% 的圆角方形（超椭圆 |x|^n + |y|^n = 1，n≈4.75）
#   · 底板自身上白下灰：顶 255 → 底 234 的竖向线性渐变
#   · 底板外一圈很淡的黑色投影：向下偏移约 0.6% 画布、σ≈1.6% 画布、最深 25%
#   · 中央徽标约占底板宽度的 80%，徽标自己再向下投一层柔和阴影
PLATE_RATIO = 0.805
PLATE_EXPONENT = 4.75
PLATE_BOTTOM_GRAY = 234.0
PLATE_SHADOW_OFFSET = 0.006
PLATE_SHADOW_SIGMA = 0.016
PLATE_SHADOW_OPACITY = 0.25
EMBLEM_RATIO = 0.80
EMBLEM_SHADOW_OFFSET = 0.004
EMBLEM_SHADOW_SIGMA = 0.008
EMBLEM_SHADOW_OPACITY = 0.14


def _gaussian_mask_blur(mask, w, h, sigma, passes=3):
    """用 passes 次盒式模糊逼近高斯模糊（纯 Python 标准库）。"""
    r = max(1, int(round((math.sqrt(12.0 * sigma * sigma / passes + 1.0) - 1.0) / 2.0)))
    inv = 1.0 / (2 * r + 1)
    src = list(mask)
    for _ in range(passes):
        tmp = [0.0] * (w * h)
        for y in range(h):
            row = y * w
            acc = src[row] * (r + 1) + sum(src[row + 1:row + r + 1])
            for x in range(w):
                tmp[row + x] = acc * inv
                if x + 1 < w:
                    acc += src[row + min(w - 1, x + 1 + r)] - src[row + max(0, x - r)]
        out = [0.0] * (w * h)
        for x in range(w):
            acc = tmp[x] * (r + 1) + sum(tmp[k * w + x] for k in range(1, r + 1))
            for y in range(h):
                out[y * w + x] = acc * inv
                if y + 1 < h:
                    acc += tmp[min(h - 1, y + 1 + r) * w + x] - tmp[max(0, y - r) * w + x]
        src = out
    return src


def make_safari_plate_icon(pixels, w, h):
    """把 logo.png 里的彩色 pinwheel 重新放到 Safari 风格的白色圆角方底上。

    原图自带的白色圆盘与灰色晕影全部不要：只按色度（max-min）提取彩色徽标，
    另画一块超椭圆白底板（竖向渐变 + 外阴影），并给徽标叠一层柔和投影。
    返回 (w, h, RGBA bytearray)，主图尺寸与原图一致（1024）。
    """
    if w != h:
        raise ValueError("logo.png 必须是正方形")
    N = w
    total = N * N
    cx = cy = N / 2.0
    a = N * PLATE_RATIO / 2.0
    exp_n = PLATE_EXPONENT

    # ---- 1) 底板覆盖率：超椭圆 |dx/a|^n + |dy/a|^n = 1，边缘按距离解析抗锯齿
    xf = [abs(x + 0.5 - cx) / a for x in range(N)]
    xpn = [v ** exp_n for v in xf]
    xpm = [v ** (exp_n - 1.0) for v in xf]
    yf = [abs(y + 0.5 - cy) / a for y in range(N)]
    ypn = [v ** exp_n for v in yf]
    ypm = [v ** (exp_n - 1.0) for v in yf]

    cov = [0.0] * total
    for y in range(N):
        if yf[y] > 1.0:
            continue
        ayn = ypn[y]
        aym = ypm[y]
        row = y * N
        for x in range(N):
            if xf[x] > 1.0:
                continue
            f = xpn[x] + ayn
            if f == 0.0:
                cov[row + x] = 1.0
                continue
            s = f ** (1.0 / exp_n)
            if s <= 0.985:
                c = 1.0
            elif s >= 1.015:
                c = 0.0
            else:
                grad = f ** (1.0 / exp_n - 1.0) * math.hypot(xpm[x], aym) / a
                c = min(1.0, max(0.0, 0.5 - (s - 1.0) / grad)) if grad > 0 else 0.0
            cov[row + x] = c

    plate_blur = _gaussian_mask_blur(cov, N, N, PLATE_SHADOW_SIGMA * N)
    off_p = int(round(PLATE_SHADOW_OFFSET * N))

    # ---- 2) 只取彩色 pinwheel：chroma<=3 视为白底/灰影，chroma>=13 为实色
    ea = bytearray(total)
    x0, y0, x1, y1 = w, h, -1, -1
    for y in range(h):
        row = y * w
        for x in range(w):
            o = (row + x) * 4
            r, g, b = pixels[o], pixels[o + 1], pixels[o + 2]
            ch = max(r, g, b) - min(r, g, b)
            if ch <= 3:
                continue
            av = (ch - 3) / 10.0
            if av > 1.0:
                av = 1.0
            ea[row + x] = int(round(av * 255))
            if av >= 0.5:
                if x < x0:
                    x0 = x
                if x > x1:
                    x1 = x
                if y < y0:
                    y0 = y
                if y > y1:
                    y1 = y
    if x1 < 0:
        raise ValueError("logo.png 里找不到彩色徽标")

    bw, bh = x1 - x0 + 1, y1 - y0 + 1
    ecx, ecy = (x0 + x1 + 1) / 2.0, (y0 + y1 + 1) / 2.0
    scale = EMBLEM_RATIO * 2.0 * a / max(bw, bh)

    xs0, xs1, xw = [0] * N, [0] * N, [0.0] * N
    ys0, ys1, yw = [0] * N, [0] * N, [0.0] * N
    for x in range(N):
        sx = ecx + (x + 0.5 - cx) / scale - 0.5
        i = int(math.floor(sx))
        xs0[x], xs1[x], xw[x] = min(max(i, 0), w - 1), min(max(i + 1, 0), w - 1), sx - i
    for y in range(N):
        sy = ecy + (y + 0.5 - cy) / scale - 0.5
        i = int(math.floor(sy))
        ys0[y], ys1[y], yw[y] = min(max(i, 0), h - 1), min(max(i + 1, 0), h - 1), sy - i

    # 双线性采样（预乘 alpha 空间）：pa 是覆盖率，pr/pg/pb 是预乘后的颜色
    pa = [0.0] * total
    pr = [0.0] * total
    pg = [0.0] * total
    pb = [0.0] * total
    for y in range(N):
        r0, r1, wy = ys0[y] * w, ys1[y] * w, yw[y]
        out_row = y * N
        for x in range(N):
            c0, c1, wx = xs0[x], xs1[x], xw[x]
            w00, w01 = (1.0 - wy) * (1.0 - wx), (1.0 - wy) * wx
            w10, w11 = wy * (1.0 - wx), wy * wx
            i00, i01, i10, i11 = r0 + c0, r0 + c1, r1 + c0, r1 + c1
            a00, a01 = ea[i00] / 255.0, ea[i01] / 255.0
            a10, a11 = ea[i10] / 255.0, ea[i11] / 255.0
            av = w00 * a00 + w01 * a01 + w10 * a10 + w11 * a11
            if av <= 0.0:
                continue
            idx = out_row + x
            pa[idx] = av
            o00, o01, o10, o11 = i00 * 4, i01 * 4, i10 * 4, i11 * 4
            k00, k01, k10, k11 = w00 * a00, w01 * a01, w10 * a10, w11 * a11
            pr[idx] = k00 * pixels[o00] + k01 * pixels[o01] + k10 * pixels[o10] + k11 * pixels[o11]
            pg[idx] = k00 * pixels[o00 + 1] + k01 * pixels[o01 + 1] + k10 * pixels[o10 + 1] + k11 * pixels[o11 + 1]
            pb[idx] = k00 * pixels[o00 + 2] + k01 * pixels[o01 + 2] + k10 * pixels[o10 + 2] + k11 * pixels[o11 + 2]

    emblem_blur = _gaussian_mask_blur(pa, N, N, EMBLEM_SHADOW_SIGMA * N)
    off_e = int(round(EMBLEM_SHADOW_OFFSET * N))

    # ---- 3) 合成：外阴影 → 白底板 → 徽标阴影 → 徽标（全程预乘 alpha）
    out = bytearray(total * 4)
    for y in range(N):
        t = (y + 0.5 - (cy - a)) / (2.0 * a)
        t = min(1.0, max(0.0, t))
        gray = 255.0 - (255.0 - PLATE_BOTTOM_GRAY) * t
        row = y * N
        prow_p = (y - off_p) * N if y >= off_p else -1
        prow_e = (y - off_e) * N if y >= off_e else -1
        for x in range(N):
            idx = row + x
            p = cov[idx]
            alpha = PLATE_SHADOW_OPACITY * plate_blur[prow_p + x] if prow_p >= 0 else 0.0
            cr = cg = cb = 0.0
            if p > 0.0:
                cr = cg = cb = gray * p
                alpha = p + alpha * (1.0 - p)
            if prow_e >= 0:
                pes = EMBLEM_SHADOW_OPACITY * emblem_blur[prow_e + x]
                if pes > 0.0:
                    k = 1.0 - pes
                    cr *= k
                    cg *= k
                    cb *= k
                    alpha = pes + alpha * k
            pav = pa[idx]
            if pav > 0.0:
                k = 1.0 - pav
                cr = pr[idx] + cr * k
                cg = pg[idx] + cg * k
                cb = pb[idx] + cb * k
                alpha = pav + alpha * k
            ai = int(round(alpha * 255.0))
            if ai <= 0:
                continue
            o = idx * 4
            inv = 1.0 / alpha
            out[o] = min(255, max(0, int(round(cr * inv))))
            out[o + 1] = min(255, max(0, int(round(cg * inv))))
            out[o + 2] = min(255, max(0, int(round(cb * inv))))
            out[o + 3] = min(255, max(0, ai))
    return N, N, out


# --------------------------------------------------------------------------- 缩放


def _axis_weights(src, dst):
    """面积平均的重采样权重：返回 [(dst_index, [(src_index, weight), ...]), ...]。"""
    scale = src / dst
    table = []
    for d in range(dst):
        start = d * scale
        end = start + scale
        acc = []
        s = int(start)
        while s < end and s < src:
            overlap = min(end, s + 1) - max(start, s)
            if overlap > 1e-9:
                acc.append((s, overlap / scale))
            s += 1
        table.append(acc)
    return table


def resize(pixels, w, h, size):
    """面积平均下采样到 size×size（预乘 alpha，避免透明边缘发黑）。"""
    if w == size and h == size:
        return bytearray(pixels)

    xw = _axis_weights(w, size)
    # 水平 pass：h × size
    tmp = [None] * h
    for y in range(h):
        base = y * w * 4
        line = [0.0] * (size * 4)
        for dx in range(size):
            acc_r = acc_g = acc_b = acc_a = 0.0
            for sx, wt in xw[dx]:
                o = base + sx * 4
                a = pixels[o + 3] / 255.0
                if a > 0.0:
                    acc_r += pixels[o] * a * wt
                    acc_g += pixels[o + 1] * a * wt
                    acc_b += pixels[o + 2] * a * wt
                    acc_a += a * wt
            d = dx * 4
            line[d] = acc_r
            line[d + 1] = acc_g
            line[d + 2] = acc_b
            line[d + 3] = acc_a
        tmp[y] = line

    yw = _axis_weights(h, size)
    out = bytearray(size * size * 4)
    for dy in range(size):
        rows = yw[dy]
        for dx in range(size):
            d = dx * 4
            acc_r = acc_g = acc_b = acc_a = 0.0
            for sy, wt in rows:
                line = tmp[sy]
                acc_r += line[d] * wt
                acc_g += line[d + 1] * wt
                acc_b += line[d + 2] * wt
                acc_a += line[d + 3] * wt
            o = dy * size * 4 + d
            a = acc_a
            if a <= 1e-6:
                out[o:o + 4] = b"\x00\x00\x00\x00"
            else:
                out[o] = min(255, int(round(acc_r / a)))
                out[o + 1] = min(255, int(round(acc_g / a)))
                out[o + 2] = min(255, int(round(acc_b / a)))
                out[o + 3] = min(255, int(round(a * 255)))
    return out


class Logo:
    """读一次 logo.png，按需产出任意尺寸（中间结果复用，越大越先算）。"""

    def __init__(self, path):
        w, h, pixels = read_png(path)
        self.side, self.height, self.badge = make_safari_plate_icon(pixels, w, h)
        self._cache = {self.side: self.badge}

    def at(self, size):
        if size in self._cache:
            return self._cache[size]
        # 从"不比目标小太多"的已有尺寸缩，既省时又比一步缩到 16px 干净
        bigger = [s for s in self._cache if s > size]
        src = min(bigger) if bigger else self.side
        out = resize(self._cache[src], src, src, size)
        self._cache[size] = out
        return out


# --------------------------------------------------------------------------- 输出


def write_hicolor(logo, root, sizes=HICOLOR_SIZES, name="openpicasa"):
    for size in sorted(sizes, reverse=True):
        d = os.path.join(root, f"{size}x{size}", "apps")
        os.makedirs(d, exist_ok=True)
        path = os.path.join(d, f"{name}.png")
        write_png(path, size, size, logo.at(size))
        print(f"  {size}×{size} → {path}")


def write_iconset(logo, out_dir):
    """macOS .iconset 命名（icns 由 iconutil 在外层拼）。"""
    os.makedirs(out_dir, exist_ok=True)
    specs = [
        (16, "icon_16x16.png"),
        (32, "icon_16x16@2x.png"),
        (32, "icon_32x32.png"),
        (64, "icon_32x32@2x.png"),
        (128, "icon_128x128.png"),
        (256, "icon_128x128@2x.png"),
        (256, "icon_256x256.png"),
        (512, "icon_256x256@2x.png"),
        (512, "icon_512x512.png"),
        (1024, "icon_512x512@2x.png"),
    ]
    for size, name in specs:
        path = os.path.join(out_dir, name)
        write_png(path, size, size, logo.at(size))
        print(f"  {size}×{size} → {name}")


def main(argv=None):
    ap = argparse.ArgumentParser(description="从 logo.png 生成多尺寸应用图标")
    ap.add_argument("--logo", required=True, help="源图（建议 1024×1024 白底 PNG）")
    ap.add_argument("--hicolor", help="输出到 hicolor 主题根目录（会建 <size>x<size>/apps/）")
    ap.add_argument("--iconset", help="输出 macOS .iconset 目录")
    ap.add_argument("--single", help="输出单个 PNG（给二进制内嵌用），路径")
    ap.add_argument("--single-size", type=int, default=256, help="--single 的边长，默认 256（须为 4 的倍数）")
    ap.add_argument("--sizes", default=",".join(str(s) for s in HICOLOR_SIZES))
    ap.add_argument("--name", default="openpicasa", help="hicolor 里的文件名（不含 .png）")
    args = ap.parse_args(argv)

    if not (args.hicolor or args.iconset or args.single):
        ap.error("至少要给 --hicolor / --iconset / --single 之一")

    logo = Logo(args.logo)
    print(f"图标画布 {logo.side}×{logo.side}（Safari 风格白色圆角底板 + 投影）")

    if args.hicolor:
        sizes = [int(s) for s in args.sizes.split(",") if s.strip()]
        write_hicolor(logo, args.hicolor, sizes, args.name)
    if args.iconset:
        write_iconset(logo, args.iconset)
    if args.single:
        size = args.single_size
        if size % 4:
            ap.error("--single-size 必须是 4 的倍数（egui::IconData 的要求）")
        write_png(args.single, size, size, logo.at(size))
        print(f"  {size}×{size} → {args.single}")
    return 0


if __name__ == "__main__":
    try:
        sys.exit(main())
    except (ValueError, OSError) as e:
        print(f"错误：{e}", file=sys.stderr)
        sys.exit(1)
