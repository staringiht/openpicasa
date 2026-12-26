//! 校验和、SHA-256、zstd 探测与清单读写（从 `export.rs` 拆出）。

use super::*;

// ---------------------------------------------------------------- 校验和

/// FNV-1a 64 位，覆盖清单里除 `payload_checksum` 自身以外的全部字段。
/// 不引 sha2 依赖（离线 registry 没有），与 `movematch::head_hash` 同款自写哈希。
pub(super) fn manifest_checksum(m: &IndexManifest) -> String {
    manifest_checksum_with(m, true)
}

/// 校验和算法的**旧版**（v1 格式，`folder_tree` 尚未进清单）。
///
/// 反序列化一个 v1 包时 `folder_tree` 是 `None`，但**旧版算法根本没有把这一项
/// 拼进去**——多拼一个 `"null"|` 会让所有旧包都算不出原来的值。
/// 实测用户手里 0.4.1-Beta2 导出的 9 GiB 包正是这种，被误报「已损坏」。
pub(super) fn manifest_checksum_legacy(m: &IndexManifest) -> String {
    manifest_checksum_with(m, false)
}

/// 判定一个包的 `payload_checksum` 是否自洽。
///
/// v2 起 `folder_tree` 进校验和（篡改即被拒）；v2 之前的包按旧算法校验，
/// 否则老包全部被当成坏包——这是真实的向前兼容要求，不是防御性代码。
pub(super) fn manifest_checksum_matches(m: &IndexManifest) -> bool {
    if m.payload_checksum.is_empty() {
        return false;
    }
    if m.payload_checksum == manifest_checksum(m) {
        return true;
    }
    m.format_version < 2 && m.payload_checksum == manifest_checksum_legacy(m)
}

fn manifest_checksum_with(m: &IndexManifest, include_tree: bool) -> String {
    let mut s = String::new();
    s.push_str(&m.format_version.to_string());
    s.push('|');
    s.push_str(&m.min_reader_version);
    s.push('|');
    s.push_str(&m.app_version);
    s.push('|');
    s.push_str(&m.schema_version.to_string());
    s.push('|');
    s.push_str(&m.created_at.to_string());
    s.push('|');
    s.push_str(&serde_json::to_string(&m.content_flags).unwrap_or_default());
    s.push('|');
    s.push_str(&serde_json::to_string(&m.counts).unwrap_or_default());
    s.push('|');
    s.push_str(&serde_json::to_string(&m.source_roots).unwrap_or_default());
    s.push('|');
    // IDX-20：folder_tree 进校验和，篡改即被拒。
    // `include_tree == false` 是 v1 格式：那时这一项还不存在，拼进去会改变摘要。
    if include_tree {
        s.push_str(&serde_json::to_string(&m.folder_tree).unwrap_or_default());
        s.push('|');
    }
    s.push_str(&m.notes);
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for b in s.as_bytes() {
        h ^= *b as u64;
        h = h.wrapping_mul(0x0000_0100_0000_01b3);
    }
    format!("{h:016x}")
}

/// SHA-256（FIPS 180-4）自包含实现（IDX-04/05）。
///
/// 与 `manifest_checksum` 的 FNV-1a 用途不同：FNV 只校验清单字段有没有被篡改，
/// SHA-256 是**整个产物文件**的可复核摘要，给用户显示/事后核对。刻意不引
/// `sha2` 依赖——加入依赖会重写用户已修改的 `Cargo.lock`/`Cargo.toml`，红线不允许。
/// 已知向量单测见本文件 `#[cfg(test)] mod tests`。
///
/// 写成「可增量喂数据」的状态机而不是一次性吃整段切片，是因为真实索引包有
/// 9 GiB 量级：`std::fs::read` 整读会在 16 GiB 机器上换页、进程看起来像死了
/// （实机导入「无响应」就是这么来的）。
#[derive(Clone)]
pub(super) struct Sha256 {
    h: [u32; 8],
    /// 已经喂进去、但还没凑满 64 字节块的尾巴。
    buf: Vec<u8>,
    /// 累计字节数（用于末尾的 bit length）。
    total: u64,
}

impl Sha256 {
    pub(super) fn new() -> Self {
        Self {
            h: [
                0x6a09_e667,
                0xbb67_ae85,
                0x3c6e_f372,
                0xa54f_f53a,
                0x510e_527f,
                0x9b05_688c,
                0x1f83_d9ab,
                0x5be0_cd19,
            ],
            buf: Vec::with_capacity(64),
            total: 0,
        }
    }

    /// 喂一段数据；内部按 64 字节块压缩，未满一块的尾巴留到下次。
    #[allow(
        clippy::needless_range_loop,
        clippy::many_single_char_names,
        clippy::chunks_exact_to_as_chunks
    )]
    pub(super) fn update(&mut self, mut data: &[u8]) {
        const K: [u32; 64] = [
            0x428a_2f98,
            0x7137_4491,
            0xb5c0_fbcf,
            0xe9b5_dba5,
            0x3956_c25b,
            0x59f1_11f1,
            0x923f_82a4,
            0xab1c_5ed5,
            0xd807_aa98,
            0x1283_5b01,
            0x2431_85be,
            0x550c_7dc3,
            0x72be_5d74,
            0x80de_b1fe,
            0x9bdc_06a7,
            0xc19b_f174,
            0xe49b_69c1,
            0xefbe_4786,
            0x0fc1_9dc6,
            0x240c_a1cc,
            0x2de9_2c6f,
            0x4a74_84aa,
            0x5cb0_a9dc,
            0x76f9_88da,
            0x983e_5152,
            0xa831_c66d,
            0xb003_27c8,
            0xbf59_7fc7,
            0xc6e0_0bf3,
            0xd5a7_9147,
            0x06ca_6351,
            0x1429_2967,
            0x27b7_0a85,
            0x2e1b_2138,
            0x4d2c_6dfc,
            0x5338_0d13,
            0x650a_7354,
            0x766a_0abb,
            0x81c2_c92e,
            0x9272_2c85,
            0xa2bf_e8a1,
            0xa81a_664b,
            0xc24b_8b70,
            0xc76c_51a3,
            0xd192_e819,
            0xd699_0624,
            0xf40e_3585,
            0x106a_a070,
            0x19a4_c116,
            0x1e37_6c08,
            0x2748_774c,
            0x34b0_bcb5,
            0x391c_0cb3,
            0x4ed8_aa4a,
            0x5b9c_ca4f,
            0x682e_6ff3,
            0x748f_82ee,
            0x78a5_636f,
            0x84c8_7814,
            0x8cc7_0208,
            0x90be_fffa,
            0xa450_6ceb,
            0xbef9_a3f7,
            0xc671_78f2,
        ];
        self.total += data.len() as u64;
        // 先把上次剩下的尾巴补齐。
        if !self.buf.is_empty() {
            let need = 64 - self.buf.len();
            let take = need.min(data.len());
            self.buf.extend_from_slice(&data[..take]);
            data = &data[take..];
            if self.buf.len() < 64 {
                return;
            }
            let block = std::mem::take(&mut self.buf);
            self.compress(&block, &K);
        }
        let mut chunks = data.chunks_exact(64);
        for chunk in &mut chunks {
            self.compress(chunk, &K);
        }
        let rest = chunks.remainder();
        if !rest.is_empty() {
            self.buf.extend_from_slice(rest);
        }
    }

    #[allow(
        clippy::needless_range_loop,
        clippy::many_single_char_names,
        clippy::chunks_exact_to_as_chunks
    )]
    fn compress(&mut self, block: &[u8], k: &[u32; 64]) {
        let mut w = [0u32; 64];
        for i in 0..16 {
            w[i] = u32::from_be_bytes([
                block[i * 4],
                block[i * 4 + 1],
                block[i * 4 + 2],
                block[i * 4 + 3],
            ]);
        }
        for i in 16..64 {
            let s0 = w[i - 15].rotate_right(7) ^ w[i - 15].rotate_right(18) ^ (w[i - 15] >> 3);
            let s1 = w[i - 2].rotate_right(17) ^ w[i - 2].rotate_right(19) ^ (w[i - 2] >> 10);
            w[i] = w[i - 16]
                .wrapping_add(s0)
                .wrapping_add(w[i - 7])
                .wrapping_add(s1);
        }
        let h = &mut self.h;
        let (mut a, mut b, mut c, mut d, mut e, mut f, mut g, mut hh) =
            (h[0], h[1], h[2], h[3], h[4], h[5], h[6], h[7]);
        for i in 0..64 {
            let s1 = e.rotate_right(6) ^ e.rotate_right(11) ^ e.rotate_right(25);
            let ch = (e & f) ^ ((!e) & g);
            let t1 = hh
                .wrapping_add(s1)
                .wrapping_add(ch)
                .wrapping_add(k[i])
                .wrapping_add(w[i]);
            let s0 = a.rotate_right(2) ^ a.rotate_right(13) ^ a.rotate_right(22);
            let maj = (a & b) ^ (a & c) ^ (b & c);
            let t2 = s0.wrapping_add(maj);
            hh = g;
            g = f;
            f = e;
            e = d.wrapping_add(t1);
            d = c;
            c = b;
            b = a;
            a = t1.wrapping_add(t2);
        }
        for (hv, v) in h.iter_mut().zip([a, b, c, d, e, f, g, hh]) {
            *hv = hv.wrapping_add(v);
        }
    }

    /// 收尾：补 0x80 + 零填充到 56 mod 64，再附 64 位大端 bit length。
    #[allow(clippy::needless_range_loop, clippy::chunks_exact_to_as_chunks)]
    pub(super) fn finish(mut self) -> String {
        let bit_len = self.total.wrapping_mul(8);
        let mut tail = std::mem::take(&mut self.buf);
        tail.push(0x80);
        while tail.len() % 64 != 56 {
            tail.push(0);
        }
        tail.extend_from_slice(&bit_len.to_be_bytes());
        // finish 阶段的块不需要增量状态，但复用 compress 必须给 K。
        const K: [u32; 64] = [
            0x428a_2f98,
            0x7137_4491,
            0xb5c0_fbcf,
            0xe9b5_dba5,
            0x3956_c25b,
            0x59f1_11f1,
            0x923f_82a4,
            0xab1c_5ed5,
            0xd807_aa98,
            0x1283_5b01,
            0x2431_85be,
            0x550c_7dc3,
            0x72be_5d74,
            0x80de_b1fe,
            0x9bdc_06a7,
            0xc19b_f174,
            0xe49b_69c1,
            0xefbe_4786,
            0x0fc1_9dc6,
            0x240c_a1cc,
            0x2de9_2c6f,
            0x4a74_84aa,
            0x5cb0_a9dc,
            0x76f9_88da,
            0x983e_5152,
            0xa831_c66d,
            0xb003_27c8,
            0xbf59_7fc7,
            0xc6e0_0bf3,
            0xd5a7_9147,
            0x06ca_6351,
            0x1429_2967,
            0x27b7_0a85,
            0x2e1b_2138,
            0x4d2c_6dfc,
            0x5338_0d13,
            0x650a_7354,
            0x766a_0abb,
            0x81c2_c92e,
            0x9272_2c85,
            0xa2bf_e8a1,
            0xa81a_664b,
            0xc24b_8b70,
            0xc76c_51a3,
            0xd192_e819,
            0xd699_0624,
            0xf40e_3585,
            0x106a_a070,
            0x19a4_c116,
            0x1e37_6c08,
            0x2748_774c,
            0x34b0_bcb5,
            0x391c_0cb3,
            0x4ed8_aa4a,
            0x5b9c_ca4f,
            0x682e_6ff3,
            0x748f_82ee,
            0x78a5_636f,
            0x84c8_7814,
            0x8cc7_0208,
            0x90be_fffa,
            0xa450_6ceb,
            0xbef9_a3f7,
            0xc671_78f2,
        ];
        let tail_len = tail.len();
        for chunk in tail.chunks_exact(64) {
            self.compress(chunk, &K);
        }
        debug_assert_eq!(tail_len % 64, 0);
        self.h.iter().map(|x| format!("{x:08x}")).collect()
    }
}

/// 一次性算一段内存的 SHA-256（小数据 / 单测用）。
#[cfg(test)]
pub(super) fn sha256_hex(data: &[u8]) -> String {
    let mut s = Sha256::new();
    s.update(data);
    s.finish()
}

/// 流式计算文件的 SHA-256（`M4.3 IDX-18 / M42-PERF-01`）。
///
/// **不许用 `std::fs::read` 再喂给 `sha256_hex`**：用户真实索引包有 9.1 GB，
/// 整文件读进内存会在 16 GB 机器上直接换页、同时让进程看起来彻底没响应
/// （实测实机导入卡死就是这么来的）。这里固定 1 MiB 缓冲逐块喂，内存占用与
/// 文件大小无关。
///
/// 缓冲区**直接喂**、只留不足 64 字节的残块过界，不做「先拼到尾巴再 drain」
/// 那种每块一次 memmove 的写法——9 GiB 下那是白白多搬两遍数据。
///
/// `cancel` 每读一块检查一次：大包在校验阶段就能被「取消」打断，不必等它读完。
pub(super) fn sha256_file_hex_cancellable(
    path: &Path,
    cancel: Option<&std::sync::atomic::AtomicBool>,
) -> Result<String> {
    use std::io::Read;
    use std::sync::atomic::Ordering;

    /// 1 MiB：够大以摊薄 read 系统调用，够小以让取消的响应不迟于毫秒级。
    const BUF: usize = 1 << 20;
    let mut f = std::fs::File::open(path)?;
    let mut buf = vec![0u8; BUF];
    // 用 `Sha256` 自己累计字节数，这里**不能再单独记 total**（会让 bit length 翻倍）。
    let mut hasher = Sha256::new();
    // 只保留「不足一个块」的残块，长度 < 64。
    let mut rem: Vec<u8> = Vec::with_capacity(64);
    loop {
        if let Some(c) = cancel
            && c.load(Ordering::Relaxed)
        {
            return Err(reject("已取消"));
        }
        let n = f.read(&mut buf)?;
        if n == 0 {
            break;
        }
        let mut data = &buf[..n];
        // 上次留下的残块先补满一块。
        if !rem.is_empty() {
            let need = 64 - rem.len();
            let take = need.min(data.len());
            rem.extend_from_slice(&data[..take]);
            data = &data[take..];
            if rem.len() < 64 {
                continue;
            }
            let block = std::mem::take(&mut rem);
            hasher.update(&block);
        }
        // 整块部分可以直接喂；`update` 内部自己按 64 切。
        let whole = data.len() / 64 * 64;
        if whole > 0 {
            hasher.update(&data[..whole]);
        }
        let rest = &data[whole..];
        if !rest.is_empty() {
            rem.extend_from_slice(rest);
        }
    }
    hasher.update(&rem);
    Ok(hasher.finish())
}

/// 产物/备份文件的 SHA-256（不可取消版；导出产物是本进程刚写出的文件，
/// 只需同步短摘要。大文件路径请用 `sha256_file_hex_cancellable`）。
pub(super) fn sha256_file_hex(path: &Path) -> Result<String> {
    sha256_file_hex_cancellable(path, None)
}

/// 一次读盘同时完成「复制到 work_dir」与「算来源摘要」（`M4.3 PERF`）。
///
/// 原来这里是 `sha256_file_hex(src)` + `fs::copy(src, staging)` + 收尾再
/// `sha256_file_hex(src)` 复核 = **读三遍源文件**。9 GiB 上仅这一项就是两分钟
/// （实测摘要吞吐 ~193 MiB/s）。现在只读一遍：边读边写副本、边喂哈希。
///
/// 「来源在校验期间被修改」的检测改为**比对元信息**（长度 + 修改时间）：
/// 复制过程中真被改写时，这两个里至少有一个会变。为了不把 9 GiB 再读一遍，
/// 这里放弃「逐字节复核」而接受「元信息复核」——对这种「用户自己选文件、
/// 选完到校验完只隔几十秒」的场景，元信息已经足够，而且代价是零。
pub(super) fn copy_and_hash_cancellable(
    src: &Path,
    dst: &Path,
    cancel: Option<&std::sync::atomic::AtomicBool>,
) -> Result<String> {
    use std::io::{Read, Write};
    use std::sync::atomic::Ordering;

    const BUF: usize = 1 << 20;
    let before = std::fs::metadata(src)?;
    let mut input = std::fs::File::open(src)?;
    let mut out = std::fs::File::create(dst)?;
    let mut buf = vec![0u8; BUF];
    let mut hasher = Sha256::new();
    let mut rem: Vec<u8> = Vec::with_capacity(64);
    loop {
        if let Some(c) = cancel
            && c.load(Ordering::Relaxed)
        {
            drop(out);
            let _ = std::fs::remove_file(dst);
            return Err(reject("已取消"));
        }
        let n = input.read(&mut buf)?;
        if n == 0 {
            break;
        }
        let chunk = &buf[..n];
        out.write_all(chunk)?;
        // 与 `sha256_file_hex_cancellable` 完全一致的喂法，保证同一份数据
        // 无论走哪条路都得到同一个摘要。
        let mut data = chunk;
        if !rem.is_empty() {
            let need = 64 - rem.len();
            let take = need.min(data.len());
            rem.extend_from_slice(&data[..take]);
            data = &data[take..];
            if rem.len() < 64 {
                continue;
            }
            let block = std::mem::take(&mut rem);
            hasher.update(&block);
        }
        let whole = data.len() / 64 * 64;
        if whole > 0 {
            hasher.update(&data[..whole]);
        }
        let rest = &data[whole..];
        if !rest.is_empty() {
            rem.extend_from_slice(rest);
        }
    }
    hasher.update(&rem);
    out.flush()?;
    // 副本必须完整：写入量与原文件长度一致（防止半截文件被当成合法包）。
    if out.metadata()?.len() != before.len() {
        let _ = std::fs::remove_file(dst);
        return Err(reject("复制索引文件时长度不一致，已中止导入"));
    }
    drop(out);
    let after = std::fs::metadata(src)?;
    if after.len() != before.len() || after.modified().ok() != before.modified().ok() {
        let _ = std::fs::remove_file(dst);
        return Err(reject("来源索引文件在校验期间被修改，已中止导入"));
    }
    Ok(hasher.finish())
}

/// 只看文件头 4 字节判断是否为 zstd 帧（0.7.5 压缩索引包）。
///
/// 不按扩展名判断：旧版 `.opicasaidx.zip` 实际是裸 SQLite、改过名的压缩包也要能读。
/// 但若文件名明确以 `.zst` 结尾却不是 zstd，直接给人话错误，免得落到 SQLite 的
/// 「file is not a database」。
pub(super) fn is_zstd_stream(path: &Path) -> Result<bool> {
    use std::io::Read;
    let mut f = std::fs::File::open(path)?;
    let mut magic = [0u8; 4];
    let n = f.read(&mut magic)?;
    let is_zstd = n == 4 && magic == ZSTD_MAGIC;
    let looks_zst = path
        .file_name()
        .map(|n| n.to_string_lossy().to_ascii_lowercase().ends_with(".zst"))
        .unwrap_or(false);
    if looks_zst && !is_zstd {
        return Err(reject(
            "压缩索引文件不完整或已损坏（不是 zstd 格式），请重新导出",
        ));
    }
    Ok(is_zstd)
}

/// 把 0.7.5 zstd 压缩索引包流式解到 staging 副本（不整读进内存、可取消）。
///
/// 失败/取消必删 dst；成功时复核来源 长度+修改时间 未变，防校验期间被改写。
pub(super) fn decompress_zstd_cancellable(
    src: &Path,
    dst: &Path,
    cancel: Option<&std::sync::atomic::AtomicBool>,
) -> Result<()> {
    use std::io::{BufWriter, Read, Write};
    use std::sync::atomic::Ordering;

    const BUF: usize = 1 << 20;
    let before = std::fs::metadata(src)?;
    let result = (|| -> Result<()> {
        let input = std::fs::File::open(src)?;
        let mut dec = zstd::stream::read::Decoder::new(std::io::BufReader::with_capacity(
            1 << 20, input,
        ))
        .map_err(|e| reject(format!("压缩索引文件无法解压（文件可能损坏）：{e}")))?;
        let mut out = BufWriter::with_capacity(1 << 20, std::fs::File::create(dst)?);
        let mut buf = vec![0u8; BUF];
        loop {
            if let Some(c) = cancel
                && c.load(Ordering::Relaxed)
            {
                return Err(reject("已取消"));
            }
            let n = dec
                .read(&mut buf)
                .map_err(|e| reject(format!("压缩索引文件损坏或不完整，解压失败：{e}")))?;
            if n == 0 {
                break;
            }
            out.write_all(&buf[..n])?;
        }
        out.flush()?;
        // 必须显式 drop 文件再读 metadata，确保缓冲都落到文件。
        drop(out);
        if std::fs::metadata(dst)?.len() == 0 {
            return Err(reject("压缩索引文件解压后为空，文件可能已损坏"));
        }
        Ok(())
    })();
    if let Err(e) = result {
        let _ = std::fs::remove_file(dst);
        return Err(e);
    }
    let after = std::fs::metadata(src)?;
    if after.len() != before.len() || after.modified().ok() != before.modified().ok() {
        let _ = std::fs::remove_file(dst);
        return Err(reject("来源索引文件在校验期间被修改，已中止导入"));
    }
    Ok(())
}

/// 生成环境的时区标签（IDX-04：清单记录时区，帮助解读 UTC 秒时间戳）。
///
/// 刻意不引 chrono / tz 依赖（会重写用户已改的 Cargo.lock）：优先 `TZ` 环境变量，
/// 其次读 macOS/Linux 的 `/etc/localtime` 符号链接取 zoneinfo 名字（如
/// `Asia/Shanghai`），都拿不到时如实退回 `"UTC"`。
pub(super) fn timezone_label() -> String {
    if let Ok(tz) = std::env::var("TZ")
        && !tz.is_empty()
    {
        return tz;
    }
    if let Ok(p) = std::fs::read_link("/etc/localtime") {
        let s = p.to_string_lossy();
        if let Some(pos) = s.rfind("zoneinfo/") {
            let tail = s[pos + "zoneinfo/".len()..].to_string();
            if !tail.is_empty() {
                return tail;
            }
        }
    }
    "UTC".to_string()
}

/// 两条路径是否指向同一个文件（canonicalize 优先，失败回退词法相等）。
/// 用于「来源不能覆盖当前库 / 目标不能覆盖当前库」(IDX-05)。
pub(super) fn same_path(a: &Path, b: &Path) -> bool {
    match (a.canonicalize(), b.canonicalize()) {
        (Ok(x), Ok(y)) => x == y,
        _ => a == b,
    }
}

/// `PRAGMA foreign_key_check` 是否零行（IDX-05 完整性门槛）。
/// 用 `query_row(...).optional()` 判断有没有第一行，比数 COUNT(*) 更省。
pub(super) fn foreign_key_ok(conn: &Connection) -> Result<bool> {
    let mut st = conn.prepare("PRAGMA foreign_key_check")?;
    let mut rows = st.query([])?;
    Ok(rows.next()?.is_none())
}

/// 索引包的必需表集合（IDX-02/05：结构完整性，不能只看 photos 一张表）。
pub(super) const REQUIRED_TABLES: &[&str] = &[
    "photos",
    "folders",
    "roots",
    "exclusions",
    "thumbs",
    "captions",
    "tags",
    "albums",
    "album_photos",
    "index_tasks",
    "index_task_failures",
    "schema_migrations",
    "index_manifest",
    "settings",
    "recent_searches",
];

/// 测试专用：就地改写一个已导出索引包的清单并重算校验和。
///
/// 集成测试里要模拟「v1 老包缺失 `folder_tree`」「清单里树被篡改」这类场景，
/// 手搓 `manifest_checksum` 等于把生产逻辑抄一遍、抄错就测试假绿。这里直接复用
/// 生产的 `read_manifest` / `manifest_checksum` / `write_manifest`。
///
/// 不参与生产路径（`#[doc(hidden)]` + 只在 `cfg(test)` 之外的测试 crate 里调用）。
#[doc(hidden)]
pub fn rewrite_manifest_for_test(
    package: &Path,
    mutate: impl FnOnce(&mut IndexManifest),
) -> Result<()> {
    with_editable_package(package, |conn| {
        let mut m = read_manifest(conn)?;
        mutate(&mut m);
        m.payload_checksum = manifest_checksum(&m);
        write_manifest(conn, &m)?;
        Ok(())
    })
}

/// 测试专用：对已导出索引包（裸 SQLite 或 0.7.5 zstd 包）执行就地编辑后原样封装。
/// 编辑后**不会**自动重算清单校验和（测篡改样本需要保持失配）。
#[doc(hidden)]
pub fn edit_package_for_test(
    package: &Path,
    edit: impl FnOnce(&Connection) -> Result<()>,
) -> Result<()> {
    with_editable_package(package, edit)
}

/// 打开导出包（透明处理 zstd）做就地编辑，完成后若原包是压缩的则重新压缩覆盖。
///
/// 仅供测试构造「篡改/老版本/损坏」样本；生产导入路径严格只读源文件。
fn with_editable_package<T>(
    package: &Path,
    edit: impl FnOnce(&Connection) -> Result<T>,
) -> Result<T> {
    if !is_zstd_stream(package)? {
        let conn = Connection::open(package)?;
        return edit(&conn);
    }
    let pid = std::process::id();
    let raw = package.with_extension(format!("edit-src.{pid}.sql.tmp"));
    let zst = package.with_extension(format!("edit-zst.{pid}.zst.tmp"));
    let _ = std::fs::remove_file(&raw);
    let _ = std::fs::remove_file(&zst);
    decompress_zstd_cancellable(package, &raw, None)?;
    let res = (|| -> Result<T> {
        let conn = Connection::open(&raw)?;
        let out = edit(&conn)?;
        drop(conn);
        compress_zstd_file(&raw, &zst)?;
        let _ = std::fs::remove_file(&raw);
        std::fs::rename(&zst, package)?;
        Ok(out)
    })();
    if res.is_err() {
        let _ = std::fs::remove_file(&raw);
        let _ = std::fs::remove_file(&zst);
    }
    res
}

/// 逐表检查存在性，返回第一个缺的表名（全部齐备返回 None）。
pub(super) fn missing_required_table(conn: &Connection, tables: &[&str]) -> Result<Option<String>> {
    for t in tables {
        let exists: bool = conn
            .query_row(
                "SELECT 1 FROM sqlite_master WHERE type='table' AND name=?1",
                params![t],
                |_| Ok(true),
            )
            .optional()?
            .unwrap_or(false);
        if !exists {
            return Ok(Some((*t).to_string()));
        }
    }
    Ok(None)
}

pub(super) fn read_manifest(conn: &Connection) -> Result<IndexManifest> {
    let get = |key: &str| -> Result<Option<String>> {
        conn.query_row(
            "SELECT value FROM index_manifest WHERE key = ?1",
            params![key],
            |r| r.get(0),
        )
        .optional()
        .map_err(Into::into)
    };
    let m = IndexManifest {
        format_version: get("format_version")?
            .and_then(|v| v.parse().ok())
            .unwrap_or(0),
        min_reader_version: get("min_reader_version")?.unwrap_or_default(),
        app_version: get("app_version")?.unwrap_or_default(),
        schema_version: get("schema_version")?
            .and_then(|v| v.parse().ok())
            .unwrap_or(0),
        created_at: get("created_at")?.and_then(|v| v.parse().ok()).unwrap_or(0),
        content_flags: get("content_flags")?
            .and_then(|v| serde_json::from_str::<ContentFlags>(&v).ok())
            .unwrap_or_default(),
        counts: get("counts")?
            .and_then(|v| serde_json::from_str::<ManifestCounts>(&v).ok())
            .unwrap_or_default(),
        source_roots: get("source_roots")?
            .and_then(|v| serde_json::from_str::<Vec<ManifestRoot>>(&v).ok())
            .unwrap_or_default(),
        // IDX-20：v1 包没有这一段 → None，导入端按 folders/photos 重建。
        folder_tree: get("folder_tree")?.and_then(|v| serde_json::from_str::<FolderTree>(&v).ok()),
        payload_checksum: get("payload_checksum")?.unwrap_or_default(),
        notes: get("notes")?.unwrap_or_default(),
    };
    Ok(m)
}

pub(super) fn write_manifest(conn: &Connection, m: &IndexManifest) -> Result<()> {
    let pairs: Vec<(&str, String)> = vec![
        ("format_version", m.format_version.to_string()),
        ("min_reader_version", m.min_reader_version.clone()),
        ("app_version", m.app_version.clone()),
        ("schema_version", m.schema_version.to_string()),
        ("created_at", m.created_at.to_string()),
        (
            "content_flags",
            serde_json::to_string(&m.content_flags).unwrap_or_default(),
        ),
        (
            "counts",
            serde_json::to_string(&m.counts).unwrap_or_default(),
        ),
        (
            "source_roots",
            serde_json::to_string(&m.source_roots).unwrap_or_default(),
        ),
        // IDX-20（format v2）：显式文件夹树。v1 读者不认识这个 key，直接忽略，
        // 所以 `min_reader_version` 不用动（P-M43-08①）。
        (
            "folder_tree",
            serde_json::to_string(&m.folder_tree).unwrap_or_default(),
        ),
        ("payload_checksum", m.payload_checksum.clone()),
        ("notes", m.notes.clone()),
        // IDX-04：清单额外记录生成环境的时区标签，帮助解读 created_at（UTC 秒）。
        // 作为未知 K/V key 写入，v1 读者忽略它，不改 IndexManifest 结构。
        ("timezone", timezone_label()),
    ];
    let tx = conn.unchecked_transaction()?;
    for (k, v) in pairs {
        tx.execute(
            "INSERT INTO index_manifest(key, value) VALUES (?1, ?2)
             ON CONFLICT(key) DO UPDATE SET value = excluded.value",
            params![k, v],
        )?;
    }
    tx.commit()?;
    Ok(())
}

