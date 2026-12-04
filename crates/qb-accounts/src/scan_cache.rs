//! 本机用量扫描的内存缓存基元：文件指纹、字节级子串粗筛、增量续读锚点、字符串驻留。
//!
//! 只放内存、不落盘：任何变化（修改时间或长度变化、前缀/尾部锚点对不上、读到一半出错）
//! 都直接失效并整份重读，避免「缓存算错、显示一个看起来很正常的错数字」。
//!
//! 零外部依赖、零 `crate::` 内部依赖，供 `accounts::tokens`、`codex::usage`、
//! `antigravity::usage` 共用（符合 `architecture.rs` 的无环分层约束）。

use std::collections::HashSet;
use std::fs::File;
use std::io::{self, Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::SystemTime;

/// 增量续读前核对的锚点字节数（开头一段 + 上次已提交偏移紧前面一段）。
///
/// 各取 256 字节：512 字节以内的文件逐字节全覆盖，大文件既盖住开头的 `session_meta` / 首行，
/// 也盖住 `committed_offset` 前最后一条完整记录；739 份文件合计仅占 ~370 KB 内存。
pub const ANCHOR_LEN: usize = 256;

/// 行缓冲超过这个上限后收缩回 [`LINE_BUF_SHRINK_TO`]，避免一条几十 MB 的工具输出行长期占住内存。
const LINE_BUF_MAX_RETAIN: usize = 1024 * 1024;
const LINE_BUF_SHRINK_TO: usize = 64 * 1024;

/// 一份文件的元数据指纹：长度 + 修改时间。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FileStamp {
    pub len: u64,
    pub modified: SystemTime,
}

impl FileStamp {
    pub fn from_metadata(meta: &std::fs::Metadata) -> Option<Self> {
        Some(Self {
            len: meta.len(),
            modified: meta.modified().ok()?,
        })
    }

    pub fn from_path(path: &Path) -> Option<Self> {
        let meta = std::fs::metadata(path).ok()?;
        Self::from_metadata(&meta)
    }

    /// 优先复用目录项自带的元数据（Windows 上直接来自 `FindNextFileW`，省掉一次额外的 stat）。
    /// 遇到符号链接或重解析点时退回 `fs::metadata` 读真实目标的长度与修改时间。
    pub fn from_dir_entry(entry: &std::fs::DirEntry) -> Option<Self> {
        let meta = entry.metadata().ok()?;
        if is_reparse_or_symlink(&meta) {
            return Self::from_path(&entry.path());
        }
        Self::from_metadata(&meta)
    }
}

#[cfg(windows)]
fn is_reparse_or_symlink(meta: &std::fs::Metadata) -> bool {
    use std::os::windows::fs::MetadataExt;
    const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x0000_0400;
    meta.file_type().is_symlink() || (meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0)
}

#[cfg(not(windows))]
fn is_reparse_or_symlink(meta: &std::fs::Metadata) -> bool {
    meta.file_type().is_symlink()
}

/// 一次扫描的 I/O 统计（单测与只读基准用）。
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct ScanStats {
    /// 实际从文件读取的字节数（含锚点校验）。缓存命中时为 0。
    pub bytes_read: u64,
    /// 打开并整份重读的文件数。
    pub files_full_read: u64,
    /// 打开并从上次偏移增量续读的文件数。
    pub files_tail_read: u64,
    /// 元数据未变、直接复用缓存（零磁盘读）的文件数。
    pub files_cache_hit: u64,
}

impl ScanStats {
    pub fn merge(&mut self, other: ScanStats) {
        self.bytes_read += other.bytes_read;
        self.files_full_read += other.files_full_read;
        self.files_tail_read += other.files_tail_read;
        self.files_cache_hit += other.files_cache_hit;
    }
}

/// 增量续读的字节锚点：保留文件开头与 `committed_offset` 紧前面的各至多 [`ANCHOR_LEN`] 字节。
///
/// 只在两处锚点全部逐字节匹配时才允许从 `committed_offset` 续读；任一处不匹配就退回从 0 整份重读。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PrefixAnchor {
    pub head: Vec<u8>,
    pub tail: Vec<u8>,
}

impl PrefixAnchor {
    /// 把刚提交（以 `\n` 结尾）的一行原始字节纳入开头与尾部锚点。
    pub fn record_committed(&mut self, line_raw: &[u8]) {
        if self.head.len() < ANCHOR_LEN {
            let need = ANCHOR_LEN - self.head.len();
            let take = need.min(line_raw.len());
            self.head.extend_from_slice(&line_raw[..take]);
        }
        if line_raw.len() >= ANCHOR_LEN {
            self.tail.clear();
            self.tail
                .extend_from_slice(&line_raw[line_raw.len() - ANCHOR_LEN..]);
        } else {
            let combined = self.tail.len() + line_raw.len();
            if combined > ANCHOR_LEN {
                self.tail.drain(..combined - ANCHOR_LEN);
            }
            self.tail.extend_from_slice(line_raw);
        }
    }

    /// 核对文件开头与 `committed_offset` 前的锚点字节。
    ///
    /// 返回 `Ok(true)` 时，文件指针已停在 `committed_offset`，可直接接着往后读；
    /// 返回 `Ok(false)` 说明偏移之前的内容可能被改过，调用方必须回到偏移 0 整份重读。
    pub fn verify_and_seek(
        &self,
        file: &mut File,
        committed_offset: u64,
        bytes_read: &mut u64,
    ) -> io::Result<bool> {
        if committed_offset == 0 {
            return Ok(false);
        }
        let expected_len = (committed_offset as usize).min(ANCHOR_LEN);
        if self.head.len() != expected_len || self.tail.len() != expected_len {
            return Ok(false);
        }
        let mut scratch = [0u8; ANCHOR_LEN];

        file.seek(SeekFrom::Start(0))?;
        let head_buf = &mut scratch[..expected_len];
        match file.read_exact(head_buf) {
            Ok(()) => *bytes_read += expected_len as u64,
            Err(e) if e.kind() == io::ErrorKind::UnexpectedEof => return Ok(false),
            Err(e) => return Err(e),
        }
        if head_buf != self.head.as_slice() {
            return Ok(false);
        }

        if committed_offset <= ANCHOR_LEN as u64 {
            // 此时文件指针恰好已在 `committed_offset`。
            return Ok(head_buf == self.tail.as_slice());
        }

        let tail_start = committed_offset - expected_len as u64;
        file.seek(SeekFrom::Start(tail_start))?;
        let tail_buf = &mut scratch[..expected_len];
        match file.read_exact(tail_buf) {
            Ok(()) => *bytes_read += expected_len as u64,
            Err(e) if e.kind() == io::ErrorKind::UnexpectedEof => return Ok(false),
            Err(e) => return Err(e),
        }
        // 读完尾部锚点后，文件指针恰好停在 `committed_offset`。
        Ok(tail_buf == self.tail.as_slice())
    }
}

/// 编译期预计算坏字符跳转表的字节子串匹配器（Boyer-Moore-Horspool）。
///
/// 在原始字节切片里粗筛 ASCII 标记，跳过无用行时不做 UTF-8 校验、不分配 `String`、不建 JSON DOM。
pub struct ByteNeedle<'a> {
    bytes: &'a [u8],
    skip: [usize; 256],
}

impl<'a> ByteNeedle<'a> {
    pub const fn new(bytes: &'a [u8]) -> Self {
        let len = bytes.len();
        let mut skip = [len; 256];
        if len > 1 {
            let mut i = 0;
            while i < len - 1 {
                skip[bytes[i] as usize] = len - 1 - i;
                i += 1;
            }
        }
        Self { bytes, skip }
    }

    #[inline]
    pub fn is_in(&self, haystack: &[u8]) -> bool {
        let len = self.bytes.len();
        if len == 0 {
            return true;
        }
        if len > haystack.len() {
            return false;
        }
        let last = len - 1;
        let last_byte = self.bytes[last];
        let limit = haystack.len() - len;
        let mut i = 0;
        while i <= limit {
            let tail = haystack[i + last];
            if tail == last_byte && &haystack[i..i + len] == self.bytes {
                return true;
            }
            i += self.skip[tail as usize];
        }
        false
    }
}

/// 统计底层 `Read` 实际读了多少字节。
pub struct CountingReader<R> {
    inner: R,
    pub bytes_read: u64,
}

impl<R> CountingReader<R> {
    pub fn new(inner: R) -> Self {
        Self {
            inner,
            bytes_read: 0,
        }
    }

    pub fn into_inner(self) -> R {
        self.inner
    }
}

impl<R: Read> Read for CountingReader<R> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let n = self.inner.read(buf)?;
        self.bytes_read += n as u64;
        Ok(n)
    }
}

/// 剥掉行尾的 `\n` 与可选 `\r`，与 `BufRead::lines()` 保持一致。
#[inline]
pub fn trim_line_end(mut line: &[u8]) -> &[u8] {
    if line.ends_with(b"\n") {
        line = &line[..line.len() - 1];
        if line.ends_with(b"\r") {
            line = &line[..line.len() - 1];
        }
    }
    line
}

/// 单行特别大时把复用缓冲缩回合理容量，防止超大工具输出行把工作集撑死。
#[inline]
pub fn maybe_shrink_line_buf(buf: &mut Vec<u8>) {
    if buf.capacity() > LINE_BUF_MAX_RETAIN {
        buf.clear();
        buf.shrink_to(LINE_BUF_SHRINK_TO);
    }
}

/// 共享重复出现的短字符串（模型名、项目目录名、账户 UUID），控制缓存常驻内存。
#[derive(Debug, Default)]
pub struct StringInterner {
    pool: HashSet<Arc<str>>,
}

impl StringInterner {
    pub fn intern(&mut self, s: &str) -> Arc<str> {
        if let Some(existing) = self.pool.get(s) {
            return Arc::clone(existing);
        }
        let arc: Arc<str> = Arc::from(s);
        self.pool.insert(Arc::clone(&arc));
        arc
    }

    /// 仅估算池内字符串本身的字节数（文档与观测用）。
    pub fn len(&self) -> usize {
        self.pool.len()
    }
}

/// 在路径末尾追加后缀而不替换扩展名（SQLite 的 `<db>-wal` / `<db>-journal`）。
pub fn sidecar_path(path: &Path, suffix: &str) -> PathBuf {
    let mut os = path.as_os_str().to_os_string();
    os.push(suffix);
    PathBuf::from(os)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn byte_needle_matches_edges_and_skips_misses() {
        const USAGE: ByteNeedle<'static> = ByteNeedle::new(b"\"usage\"");
        assert!(USAGE.is_in(b"\"usage\""));
        assert!(USAGE.is_in(b"prefix \"usage\" suffix"));
        assert!(USAGE.is_in(b"\"abcde\"usage\""));
        assert!(USAGE.is_in(b"\xff\xfe\"usage\"\x80"));
        assert!(!USAGE.is_in(b""));
        assert!(!USAGE.is_in(b"usage"));
        assert!(!USAGE.is_in(b"\"usag"));

        const ONE: ByteNeedle<'static> = ByteNeedle::new(b"x");
        assert!(ONE.is_in(b"abcx"));
        assert!(!ONE.is_in(b"abc"));
    }

    #[test]
    fn prefix_anchor_verifies_append_and_rejects_head_or_tail_rewrites() {
        let path = std::env::temp_dir().join(format!(
            "qbgate-anchor-{}-{}.jsonl",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let line1 = format!("{}\n", "a".repeat(300));
        let line2 = format!("{}\n", "b".repeat(300));
        std::fs::write(&path, format!("{line1}{line2}")).unwrap();

        let mut anchor = PrefixAnchor::default();
        anchor.record_committed(line1.as_bytes());
        anchor.record_committed(line2.as_bytes());
        let committed = (line1.len() + line2.len()) as u64;

        // 追加新行后，锚点校验通过且指针正好停在 committed。
        let line3 = "c-appended\n";
        std::fs::write(&path, format!("{line1}{line2}{line3}")).unwrap();
        let mut f = File::open(&path).unwrap();
        let mut bytes = 0;
        assert!(anchor
            .verify_and_seek(&mut f, committed, &mut bytes)
            .unwrap());
        assert_eq!(bytes, (ANCHOR_LEN * 2) as u64);
        let mut tail = String::new();
        f.read_to_string(&mut tail).unwrap();
        assert_eq!(tail, line3);

        // 改写开头但保留尾部与更长长度：开头锚点抓住。
        let rewritten_head = format!("Z{}{line2}{line3}", "a".repeat(299));
        std::fs::write(&path, rewritten_head).unwrap();
        let mut f = File::open(&path).unwrap();
        assert!(!anchor
            .verify_and_seek(&mut f, committed, &mut bytes)
            .unwrap());

        // 保留开头但改写 committed 之前的尾部：尾部锚点抓住。
        let rewritten_tail = format!("{line1}{}Z\n{line3}", "b".repeat(299));
        std::fs::write(&path, rewritten_tail).unwrap();
        let mut f = File::open(&path).unwrap();
        assert!(!anchor
            .verify_and_seek(&mut f, committed, &mut bytes)
            .unwrap());

        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn string_interner_shares_allocations() {
        let mut interner = StringInterner::default();
        let a = interner.intern("claude-opus-5");
        let b = interner.intern("claude-opus-5");
        assert!(Arc::ptr_eq(&a, &b));
        assert_eq!(interner.len(), 1);
    }
}
