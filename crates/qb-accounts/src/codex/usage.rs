//! Local Codex rollout usage. token_count contains cumulative snapshots, not
//! individual bills: sum positive differences once per session, never snapshots.
//!
//! 2026-09-24 起每一段差分还记到**样本时刻的本地日**、**文件里最近一条
//! `turn_context.payload.model`** 上（cc-switch 读 Codex 用量也是这么认模型的，MIT），
//! 装成跟 Claude 一样的 [`TokenBucket`] —— 用量明细页的 GPT 一侧因此也有
//! 按天、按模型与按官方 API 价折算的美元。原来界面上写的「Codex 的会话记录里没有
//! 按模型 / 按天的分项」是错的：时刻每条样本都有，模型在 `turn_context` 里。
//!
//! 装桶时 `input_tokens` 里**含**缓存命中的那部分（`cached_input_tokens` 是它的子集），
//! 所以桶里的 `input` = 输入 − 缓存，`cache_read` = 缓存；推理 token 是输出的子集，不另算。
//!
//! 长上下文：OpenAI 对超长输入另有一档价（`pricing::LongContext`）。单次请求的输入超过
//! [`LONG_CONTEXT_FROM`] 的（`last_token_usage.input_tokens`）按天数出来，界面据此把美元写成
//! 「至少」—— 这里不替它挑档位。
use crate::accounts::tokens::TokenBucket;
use crate::error::Result;
pub use crate::scan_cache::ScanStats;
use crate::scan_cache::{
    maybe_shrink_line_buf, trim_line_end, ByteNeedle, CountingReader, FileStamp, PrefixAnchor,
    StringInterner,
};
use chrono::{DateTime, Local};
use serde::Serialize;
use serde_json::Value;
use std::{
    collections::{BTreeMap, HashMap, HashSet},
    io::{BufRead, BufReader, Seek, SeekFrom},
    path::{Path, PathBuf},
    sync::{Arc, Mutex, OnceLock},
};
use ts_rs::TS;

const SESSION_META_NEEDLE: ByteNeedle<'static> = ByteNeedle::new(b"session_meta");
const TOKEN_COUNT_NEEDLE: ByteNeedle<'static> = ByteNeedle::new(b"token_count");
const TURN_CONTEXT_NEEDLE: ByteNeedle<'static> = ByteNeedle::new(b"turn_context");

/// OpenAI 定价表里长上下文那一档从多少 token 起（表头原文「<272K context length」）。
pub const LONG_CONTEXT_FROM: u64 = 272_000;

/// 没读到 `turn_context` 时的模型名。价目里认不出，老老实实进「没有官方价」。
const UNKNOWN_MODEL: &str = "未知模型";

#[derive(Debug, Default, Clone, Serialize, TS)]
#[ts(export)]
pub struct CodexUsage {
    pub input: f64,
    pub output: f64,
    pub cached: f64,
    pub reasoning: f64,
    pub total: f64,
    pub sessions: u32,
    pub files_read: u32,
    pub files_failed: u32,
    pub duplicates: u32,
    pub incomplete: u32,
    pub checked_at: String,
    /// 按本地日 × 模型的差分（只含截止时刻之后的）。`input` 已去掉缓存那部分。
    pub buckets: Vec<TokenBucket>,
    /// 按天：单次输入超过 [`LONG_CONTEXT_FROM`] 的请求数。
    pub long_context: Vec<CodexDayCount>,
}

/// 某一天的请求数。
#[derive(Debug, Default, Clone, PartialEq, Serialize, TS)]
#[ts(export)]
pub struct CodexDayCount {
    /// `YYYY-MM-DD`，本地时区。
    pub day: String,
    pub requests: u32,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
struct Counts {
    input: u64,
    output: u64,
    cached: u64,
    reasoning: u64,
    total: u64,
}
#[derive(Clone, Debug)]
struct Sample {
    at: i64,
    counts: Counts,
    /// 这条样本之前最近一条 `turn_context` 写的模型（按 `Arc<str>` 跨样本共享）。
    model: Arc<str>,
    /// 这一次请求自己的输入（`last_token_usage.input_tokens`），长上下文判定用。
    last_input: Option<u64>,
}

fn sample_arc(v: &Value, model: &Arc<str>) -> Option<Sample> {
    let p = &v["payload"];
    if v["type"] != "event_msg" || p["type"] != "token_count" {
        return None;
    }
    let info = p.get("info")?;
    let u = info.get("total_token_usage")?.as_object()?;
    let n = |k: &str| u.get(k).and_then(Value::as_u64).unwrap_or(0);
    let input = n("input_tokens");
    let output = n("output_tokens");
    Some(Sample {
        at: DateTime::parse_from_rfc3339(v["timestamp"].as_str()?)
            .ok()?
            .timestamp_millis(),
        counts: Counts {
            input,
            output,
            cached: n("cached_input_tokens").min(input),
            reasoning: n("reasoning_output_tokens").min(output),
            total: u
                .get("total_tokens")
                .and_then(Value::as_u64)
                .unwrap_or(input.saturating_add(output)),
        },
        model: Arc::clone(model),
        last_input: info
            .get("last_token_usage")
            .and_then(|l| l.get("input_tokens"))
            .and_then(Value::as_u64),
    })
}

#[cfg(test)]
fn sample(v: &Value, model: &str) -> Option<Sample> {
    sample_arc(v, &Arc::from(model))
}

fn local_day(ms: i64) -> Option<String> {
    use chrono::TimeZone;
    match Local.timestamp_millis_opt(ms) {
        chrono::LocalResult::Single(t) => Some(t.format("%Y-%m-%d").to_string()),
        _ => None,
    }
}

fn aggregate(sessions: BTreeMap<String, Vec<Sample>>, cutoff: i64, out: &mut CodexUsage) {
    let mut buckets: BTreeMap<(String, String), TokenBucket> = BTreeMap::new();
    let mut long: BTreeMap<String, u32> = BTreeMap::new();
    for (_, mut rows) in sessions {
        rows.sort_by_key(|s| s.at);
        let mut prev = Counts::default();
        let mut seen = HashSet::new();
        let mut counted = false;
        for row in rows {
            let c = row.counts;
            if !seen.insert((row.at, c.clone())) || c == prev {
                out.duplicates += 1;
                continue;
            }
            if c.total < prev.total || c.input < prev.input || c.output < prev.output {
                // A reset cannot be distinguished from replayed older context.
                // Report incomplete coverage instead of inventing another charge.
                out.incomplete += 1;
                continue;
            }
            if row.at >= cutoff {
                let d_input = c.input.saturating_sub(prev.input);
                let d_output = c.output.saturating_sub(prev.output);
                let d_cached = c.cached.saturating_sub(prev.cached).min(d_input);
                out.input += d_input as f64;
                out.output += d_output as f64;
                out.cached += c.cached.saturating_sub(prev.cached) as f64;
                out.reasoning += c.reasoning.saturating_sub(prev.reasoning) as f64;
                out.total += c.total.saturating_sub(prev.total) as f64;
                counted = true;
                if let Some(day) = local_day(row.at) {
                    let b = buckets
                        .entry((day.clone(), row.model.to_string()))
                        .or_insert_with(|| TokenBucket {
                            day: day.clone(),
                            model: row.model.to_string(),
                            input: 0,
                            output: 0,
                            cache_write: 0,
                            cache_write_1h: 0,
                            cache_read: 0,
                            messages: 0,
                        });
                    b.input += (d_input - d_cached) as i64;
                    b.cache_read += d_cached as i64;
                    b.output += d_output as i64;
                    b.messages += 1;
                    if row.last_input.is_some_and(|n| n > LONG_CONTEXT_FROM) {
                        *long.entry(day).or_default() += 1;
                    }
                }
            }
            prev = c;
        }
        if counted {
            out.sessions += 1;
        }
    }
    out.buckets = buckets.into_values().collect();
    out.long_context = long
        .into_iter()
        .map(|(day, requests)| CodexDayCount { day, requests })
        .collect();
}

#[derive(Debug, Clone)]
struct CachedCodexFile {
    stamp: FileStamp,
    committed_offset: u64,
    anchor: PrefixAnchor,
    committed_id: Option<Arc<str>>,
    committed_model: Arc<str>,
    committed_samples: Vec<Sample>,
    committed_incomplete: u32,
    tail_id: Option<Arc<str>>,
    tail_id_seen: bool,
    tail_samples: Vec<Sample>,
    tail_incomplete: u32,
}

impl CachedCodexFile {
    fn effective_id(&self) -> Option<&str> {
        if self.tail_id_seen {
            self.tail_id.as_deref()
        } else {
            self.committed_id.as_deref()
        }
    }

    fn effective_incomplete(&self) -> u32 {
        self.committed_incomplete + self.tail_incomplete
    }

    fn total_samples(&self) -> usize {
        self.committed_samples.len() + self.tail_samples.len()
    }

    fn extend_into(&self, dst: &mut Vec<Sample>) {
        dst.reserve(self.total_samples());
        dst.extend(self.committed_samples.iter().cloned());
        dst.extend(self.tail_samples.iter().cloned());
    }
}

/// Codex rollout 转写文件的进程内缓存。
///
/// 按「路径 + 长度 + 修改时间」复用已解析样本，变长且开头/尾部锚点核对通过时仅从上次
/// 已提交偏移续读（带着上次生效的 `session_meta` id 与 `turn_context` 模型继续）。
#[derive(Debug, Default)]
pub struct CodexUsageCache {
    files: HashMap<PathBuf, CachedCodexFile>,
    root_files: HashMap<PathBuf, HashSet<PathBuf>>,
    models: StringInterner,
}

fn global_codex_cache() -> &'static Mutex<CodexUsageCache> {
    static CACHE: OnceLock<Mutex<CodexUsageCache>> = OnceLock::new();
    CACHE.get_or_init(|| Mutex::new(CodexUsageCache::default()))
}

struct ParsedCodexSegment {
    committed_id: Option<Arc<str>>,
    committed_id_seen: bool,
    committed_model: Arc<str>,
    committed_samples: Vec<Sample>,
    committed_incomplete: u32,
    committed_offset: u64,
    tail_id: Option<Arc<str>>,
    tail_id_seen: bool,
    tail_samples: Vec<Sample>,
    tail_incomplete: u32,
    end_pos: u64,
    bytes_read: u64,
    io_error: bool,
}

fn read_codex_segment(
    file: std::fs::File,
    start_offset: u64,
    anchor: &mut PrefixAnchor,
    start_model: Arc<str>,
    models: &mut StringInterner,
    line_buf: &mut Vec<u8>,
) -> (std::fs::File, ParsedCodexSegment) {
    let mut reader = BufReader::with_capacity(64 * 1024, CountingReader::new(file));
    let mut committed_id: Option<Arc<str>> = None;
    let mut committed_id_seen = false;
    let mut model = start_model;
    let mut committed_model = Arc::clone(&model);
    let mut committed_samples = Vec::new();
    let mut committed_incomplete = 0_u32;
    let mut committed_offset = start_offset;
    let mut tail_id: Option<Arc<str>> = None;
    let mut tail_id_seen = false;
    let mut tail_samples = Vec::new();
    let mut tail_incomplete = 0_u32;
    let mut end_pos = start_offset;
    let mut io_error = false;

    loop {
        line_buf.clear();
        let n = match reader.read_until(b'\n', line_buf) {
            Ok(0) => break,
            Ok(n) => n,
            Err(_) => {
                io_error = true;
                break;
            }
        };
        end_pos += n as u64;
        let is_complete = line_buf.last() == Some(&b'\n');
        if is_complete {
            anchor.record_committed(line_buf);
            committed_offset += n as u64;
        }

        let trimmed = trim_line_end(line_buf);
        if SESSION_META_NEEDLE.is_in(trimmed)
            || TOKEN_COUNT_NEEDLE.is_in(trimmed)
            || TURN_CONTEXT_NEEDLE.is_in(trimmed)
        {
            // 编码坏的行跳过（不废掉整个文件），其他读错误在上面已停读。
            if let Ok(line_str) = std::str::from_utf8(trimmed) {
                if let Ok(v) = serde_json::from_str::<Value>(line_str) {
                    if v["type"] == "session_meta" {
                        let parsed = v["payload"]["id"]
                            .as_str()
                            .or_else(|| v["payload"]["session_id"].as_str())
                            .map(Arc::<str>::from);
                        if is_complete {
                            committed_id = parsed;
                            committed_id_seen = true;
                        } else {
                            tail_id = parsed;
                            tail_id_seen = true;
                        }
                    } else if v["type"] == "turn_context" {
                        if let Some(m) = v["payload"]["model"].as_str().filter(|m| !m.is_empty()) {
                            model = models.intern(m);
                            if is_complete {
                                committed_model = Arc::clone(&model);
                            }
                        }
                    } else if let Some(s) = sample_arc(&v, &model) {
                        if is_complete {
                            committed_samples.push(s);
                        } else {
                            tail_samples.push(s);
                        }
                    } else if v["payload"]["type"] == "token_count"
                        && !v["payload"]["info"].is_null()
                    {
                        if is_complete {
                            committed_incomplete += 1;
                        } else {
                            tail_incomplete += 1;
                        }
                    }
                } else if is_complete {
                    committed_incomplete += 1;
                } else {
                    tail_incomplete += 1;
                }
            }
        }

        maybe_shrink_line_buf(line_buf);
    }

    let counting = reader.into_inner();
    let bytes_read = counting.bytes_read;
    let file = counting.into_inner();
    (
        file,
        ParsedCodexSegment {
            committed_id,
            committed_id_seen,
            committed_model,
            committed_samples,
            committed_incomplete,
            committed_offset,
            tail_id,
            tail_id_seen,
            tail_samples,
            tail_incomplete,
            end_pos,
            bytes_read,
            io_error,
        },
    )
}

enum CodexRefresh {
    Cached,
    Ephemeral {
        entry: CachedCodexFile,
        io_error: bool,
    },
}

impl CodexUsageCache {
    pub fn new() -> Self {
        Self::default()
    }

    fn refresh_file(
        &mut self,
        path: &Path,
        stamp: Option<FileStamp>,
        stats: &mut ScanStats,
        line_buf: &mut Vec<u8>,
        on_disk_open: Option<&dyn Fn(&Path)>,
    ) -> std::io::Result<CodexRefresh> {
        if let Some(stamp) = stamp {
            if let Some(existing) = self.files.get(path) {
                if existing.stamp == stamp {
                    stats.files_cache_hit += 1;
                    return Ok(CodexRefresh::Cached);
                }
            }

            let can_try_tail = self.files.get(path).is_some_and(|existing| {
                stamp.len > existing.stamp.len && existing.committed_offset > 0
            });

            if can_try_tail {
                let mut existing = self.files.remove(path).expect("checked above");
                if let Some(hook) = on_disk_open {
                    hook(path);
                }
                let mut file = std::fs::File::open(path)?;
                let mut anchor_bytes = 0_u64;
                let anchor_ok = existing.anchor.verify_and_seek(
                    &mut file,
                    existing.committed_offset,
                    &mut anchor_bytes,
                )?;
                stats.bytes_read += anchor_bytes;

                if anchor_ok {
                    let start_offset = existing.committed_offset;
                    let start_model = Arc::clone(&existing.committed_model);
                    let (file, seg) = read_codex_segment(
                        file,
                        start_offset,
                        &mut existing.anchor,
                        start_model,
                        &mut self.models,
                        line_buf,
                    );
                    stats.bytes_read += seg.bytes_read;
                    stats.files_tail_read += 1;

                    if seg.committed_id_seen {
                        existing.committed_id = seg.committed_id;
                    }
                    existing.committed_model = seg.committed_model;
                    existing.committed_samples.extend(seg.committed_samples);
                    existing.committed_incomplete += seg.committed_incomplete;
                    existing.committed_offset = seg.committed_offset;
                    existing.tail_id = seg.tail_id;
                    existing.tail_id_seen = seg.tail_id_seen;
                    existing.tail_samples = seg.tail_samples;
                    existing.tail_incomplete = seg.tail_incomplete;

                    if seg.io_error {
                        return Ok(CodexRefresh::Ephemeral {
                            entry: existing,
                            io_error: true,
                        });
                    }

                    let meta_after = file
                        .metadata()
                        .ok()
                        .and_then(|m| FileStamp::from_metadata(&m));
                    match meta_after {
                        Some(after) if after.len == seg.end_pos => {
                            existing.stamp = after;
                            self.files.insert(path.to_path_buf(), existing);
                            return Ok(CodexRefresh::Cached);
                        }
                        Some(after) if after.len > seg.end_pos => {
                            existing.stamp = FileStamp {
                                len: seg.end_pos,
                                modified: stamp.modified,
                            };
                            self.files.insert(path.to_path_buf(), existing);
                            return Ok(CodexRefresh::Cached);
                        }
                        _ => {
                            return Ok(CodexRefresh::Ephemeral {
                                entry: existing,
                                io_error: false,
                            });
                        }
                    }
                } else {
                    file.seek(SeekFrom::Start(0))?;
                    return self.full_read_open_file(file, path, Some(stamp), stats, line_buf);
                }
            }
        } else {
            self.files.remove(path);
        }

        self.files.remove(path);
        if let Some(hook) = on_disk_open {
            hook(path);
        }
        let file = std::fs::File::open(path)?;
        self.full_read_open_file(file, path, stamp, stats, line_buf)
    }

    fn full_read_open_file(
        &mut self,
        file: std::fs::File,
        path: &Path,
        stamp_before: Option<FileStamp>,
        stats: &mut ScanStats,
        line_buf: &mut Vec<u8>,
    ) -> std::io::Result<CodexRefresh> {
        let mut anchor = PrefixAnchor::default();
        let unknown = self.models.intern(UNKNOWN_MODEL);
        let (file, seg) =
            read_codex_segment(file, 0, &mut anchor, unknown, &mut self.models, line_buf);
        stats.bytes_read += seg.bytes_read;
        stats.files_full_read += 1;

        let fallback_stamp = stamp_before.unwrap_or(FileStamp {
            len: seg.end_pos,
            modified: std::time::UNIX_EPOCH,
        });
        let mut entry = CachedCodexFile {
            stamp: fallback_stamp,
            committed_offset: seg.committed_offset,
            anchor,
            committed_id: seg.committed_id,
            committed_model: seg.committed_model,
            committed_samples: seg.committed_samples,
            committed_incomplete: seg.committed_incomplete,
            tail_id: seg.tail_id,
            tail_id_seen: seg.tail_id_seen,
            tail_samples: seg.tail_samples,
            tail_incomplete: seg.tail_incomplete,
        };

        if seg.io_error {
            return Ok(CodexRefresh::Ephemeral {
                entry,
                io_error: true,
            });
        }
        let Some(before) = stamp_before else {
            return Ok(CodexRefresh::Ephemeral {
                entry,
                io_error: false,
            });
        };
        let meta_after = file
            .metadata()
            .ok()
            .and_then(|m| FileStamp::from_metadata(&m));
        match meta_after {
            Some(after) if after.len == seg.end_pos => {
                entry.stamp = after;
                self.files.insert(path.to_path_buf(), entry);
                Ok(CodexRefresh::Cached)
            }
            Some(after) if after.len > seg.end_pos => {
                entry.stamp = FileStamp {
                    len: seg.end_pos,
                    modified: before.modified,
                };
                self.files.insert(path.to_path_buf(), entry);
                Ok(CodexRefresh::Cached)
            }
            _ => Ok(CodexRefresh::Ephemeral {
                entry,
                io_error: false,
            }),
        }
    }

    fn collect_dir(
        dir: &Path,
        out_files: &mut Vec<(PathBuf, Option<FileStamp>)>,
        out: &mut CodexUsage,
    ) {
        let rd = match std::fs::read_dir(dir) {
            Ok(rd) => rd,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return,
            Err(_) => {
                out.files_failed += 1;
                return;
            }
        };
        for entry in rd {
            let Ok(entry) = entry else {
                out.files_failed += 1;
                continue;
            };
            let path = entry.path();
            if crate::config_io::ensure_plain_path(&path).is_err() {
                out.files_failed += 1;
                continue;
            }
            if path.is_dir() {
                Self::collect_dir(&path, out_files, out);
                continue;
            }
            if path.extension().and_then(|s| s.to_str()) != Some("jsonl") {
                continue;
            }
            let stamp = FileStamp::from_dir_entry(&entry);
            out_files.push((path, stamp));
        }
    }

    fn scan_root(
        &mut self,
        root: &Path,
        sessions: &mut BTreeMap<String, Vec<Sample>>,
        out: &mut CodexUsage,
        stats: &mut ScanStats,
        line_buf: &mut Vec<u8>,
        on_disk_open: Option<&dyn Fn(&Path)>,
    ) {
        let mut discovered = Vec::new();
        Self::collect_dir(root, &mut discovered, out);
        let mut seen = HashSet::with_capacity(discovered.len());
        let mut ephemeral: Vec<CachedCodexFile> = Vec::new();
        let mut cached_paths: Vec<PathBuf> = Vec::new();

        for (path, stamp) in discovered {
            seen.insert(path.clone());
            match self.refresh_file(&path, stamp, stats, line_buf, on_disk_open) {
                Ok(CodexRefresh::Cached) => {
                    out.files_read += 1;
                    cached_paths.push(path);
                }
                Ok(CodexRefresh::Ephemeral { entry, io_error }) => {
                    if io_error {
                        out.files_failed += 1;
                    }
                    out.files_read += 1;
                    ephemeral.push(entry);
                }
                Err(_) => {
                    out.files_failed += 1;
                }
            }
        }

        for path in &cached_paths {
            if let Some(c) = self.files.get(path) {
                out.incomplete += c.effective_incomplete();
                if let Some(id) = c.effective_id() {
                    c.extend_into(sessions.entry(id.to_string()).or_default());
                } else if c.total_samples() > 0 {
                    out.incomplete += c.total_samples() as u32;
                }
            }
        }
        for c in ephemeral {
            out.incomplete += c.effective_incomplete();
            if let Some(id) = c.effective_id() {
                c.extend_into(sessions.entry(id.to_string()).or_default());
            } else if c.total_samples() > 0 {
                out.incomplete += c.total_samples() as u32;
            }
        }

        let root_buf = root.to_path_buf();
        if let Some(old) = self.root_files.insert(root_buf.clone(), seen) {
            let current = &self.root_files[&root_buf];
            for removed in old.difference(current) {
                self.files.remove(removed);
            }
        }
    }

    pub fn read(&mut self, home: &Path, days: u32) -> Result<(CodexUsage, ScanStats)> {
        self.read_hooked(home, days, None)
    }

    fn read_hooked(
        &mut self,
        home: &Path,
        days: u32,
        on_disk_open: Option<&dyn Fn(&Path)>,
    ) -> Result<(CodexUsage, ScanStats)> {
        crate::config_io::ensure_plain_path(home)?;
        let cutoff = if days == 0 {
            i64::MIN
        } else {
            let date = Local::now().date_naive() - chrono::Duration::days(i64::from(days - 1));
            date.and_hms_opt(0, 0, 0)
                .and_then(|t| t.and_local_timezone(Local).earliest())
                .map(|d| d.timestamp_millis())
                .unwrap_or(i64::MIN)
        };
        let mut out = CodexUsage {
            checked_at: Local::now().format("%Y-%m-%d %H:%M").to_string(),
            ..Default::default()
        };
        let mut sessions = BTreeMap::new();
        let mut stats = ScanStats::default();
        let mut line_buf = Vec::with_capacity(64 * 1024);

        let r_sessions = home.join("sessions");
        let r_archived = home.join("archived_sessions");
        self.scan_root(
            &r_sessions,
            &mut sessions,
            &mut out,
            &mut stats,
            &mut line_buf,
            on_disk_open,
        );
        self.scan_root(
            &r_archived,
            &mut sessions,
            &mut out,
            &mut stats,
            &mut line_buf,
            on_disk_open,
        );

        let scanned = HashSet::from([r_sessions, r_archived]);
        let stale: Vec<PathBuf> = self
            .root_files
            .keys()
            .filter(|r| !scanned.contains(*r) && !r.is_dir())
            .cloned()
            .collect();
        for root in stale {
            if let Some(old) = self.root_files.remove(&root) {
                for p in old {
                    self.files.remove(&p);
                }
            }
        }

        aggregate(sessions, cutoff, &mut out);
        Ok((out, stats))
    }

    pub fn cached_file_count(&self) -> usize {
        self.files.len()
    }
}

pub fn read(home: &Path, days: u32) -> Result<CodexUsage> {
    let mut cache = global_codex_cache()
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    cache.read(home, days).map(|(u, _)| u)
}

/// 无缓存直读，供单测核对「有缓存与无缓存结果一致」。
pub fn read_uncached(home: &Path, days: u32) -> Result<CodexUsage> {
    let mut cache = CodexUsageCache::new();
    cache.read(home, days).map(|(u, _)| u)
}

#[cfg(test)]
mod tests {
    use super::*;
    fn at(at: i64, input: u64, output: u64) -> Sample {
        Sample {
            at,
            counts: Counts {
                input,
                output,
                total: input + output,
                ..Default::default()
            },
            model: "gpt-5.6-sol".into(),
            last_input: None,
        }
    }
    fn run(rows: Vec<Sample>, cutoff: i64) -> CodexUsage {
        let mut out = CodexUsage::default();
        aggregate(BTreeMap::from([("session".into(), rows)]), cutoff, &mut out);
        out
    }
    #[test]
    fn cumulative_snapshots_and_archive_copies_are_not_added_twice() {
        let rows = vec![
            at(1, 100, 10),
            at(2, 200, 20),
            at(1, 100, 10),
            at(2, 200, 20),
            at(3, 200, 20),
        ];
        let r = run(rows, i64::MIN);
        assert_eq!(r.total, 220.0);
        assert_eq!(r.duplicates, 3);
    }
    #[test]
    fn todays_usage_subtracts_yesterdays_cumulative_count() {
        let r = run(vec![at(1, 100, 10), at(2, 150, 15)], 2);
        assert_eq!(r.total, 55.0);
    }
    #[test]
    fn unknown_counter_reset_is_reported_instead_of_double_charged() {
        let r = run(vec![at(1, 100, 10), at(2, 10, 1)], 0);
        assert_eq!(r.total, 110.0);
        assert_eq!(r.incomplete, 1);
    }
    #[test]
    fn cached_and_reasoning_are_subsets_not_extra_tokens() {
        let v = serde_json::json!({"type":"event_msg","timestamp":"2026-09-16T10:00:00Z","payload":{"type":"token_count","info":{"total_token_usage":{"input_tokens":100,"cached_input_tokens":80,"output_tokens":20,"reasoning_output_tokens":10,"total_tokens":120}}}});
        let s = sample(&v, "gpt-5.6-sol").unwrap();
        let r = run(vec![s], 0);
        assert_eq!(r.total, 120.0);
        assert_eq!(r.cached, 80.0);
        assert_eq!(r.reasoning, 10.0);
        // 桶里的输入去掉了缓存那部分：20 新输入 + 80 缓存读，不是 100 + 80。
        assert_eq!(r.buckets.len(), 1);
        assert_eq!((r.buckets[0].input, r.buckets[0].cache_read), (20, 80));
        assert_eq!(r.buckets[0].output, 20);
    }

    /// 每一段差分记到**它自己那条样本**的模型上：中途换了模型，前后两段分开。
    #[test]
    fn deltas_follow_the_model_in_effect_and_the_local_day() {
        let t0 = chrono::DateTime::parse_from_rfc3339("2026-09-20T12:00:00Z")
            .unwrap()
            .timestamp_millis();
        let mut a = at(t0, 100, 10);
        a.model = "gpt-5.6-sol".into();
        let mut b = at(t0 + 60_000, 250, 30);
        b.model = "gpt-6-luna".into();
        b.last_input = Some(LONG_CONTEXT_FROM + 1);
        let r = run(vec![a, b], i64::MIN);
        let sol = r.buckets.iter().find(|x| x.model == "gpt-5.6-sol").unwrap();
        let luna = r.buckets.iter().find(|x| x.model == "gpt-6-luna").unwrap();
        assert_eq!((sol.input, sol.output, sol.messages), (100, 10, 1));
        assert_eq!((luna.input, luna.output, luna.messages), (150, 20, 1));
        assert_eq!(r.long_context.iter().map(|d| d.requests).sum::<u32>(), 1);
    }

    /// 整条读文件的路径：`turn_context` 在前、`token_count` 在后，模型认得出来。
    #[test]
    fn a_rollout_file_is_read_with_its_models() {
        let d = std::env::temp_dir().join(format!(
            "qbgate-codex-usage-{}-{}",
            std::process::id(),
            Local::now().format("%H%M%S%f")
        ));
        let home = d.join("home");
        let day = home.join("sessions/2026/09/20");
        std::fs::create_dir_all(&day).unwrap();
        let lines = [
            r#"{"type":"session_meta","timestamp":"2026-09-20T12:00:00Z","payload":{"id":"s1"}}"#,
            r#"{"type":"turn_context","timestamp":"2026-09-20T12:00:01Z","payload":{"model":"gpt-5.6-sol"}}"#,
            r#"{"type":"event_msg","timestamp":"2026-09-20T12:00:05Z","payload":{"type":"token_count","info":{"total_token_usage":{"input_tokens":1000,"cached_input_tokens":400,"output_tokens":50,"total_tokens":1050},"last_token_usage":{"input_tokens":1000}}}}"#,
        ];
        std::fs::write(day.join("rollout-1.jsonl"), lines.join("\n")).unwrap();
        let got = read(&home, 0).unwrap();
        assert_eq!(got.files_read, 1);
        assert_eq!(got.buckets.len(), 1);
        assert_eq!(got.buckets[0].model, "gpt-5.6-sol");
        assert_eq!(got.buckets[0].input, 600);
        assert_eq!(got.buckets[0].cache_read, 400);
        let _ = std::fs::remove_dir_all(&d);
    }

    fn assert_codex_eq(a: &CodexUsage, b: &CodexUsage) {
        assert_eq!(a.input, b.input);
        assert_eq!(a.output, b.output);
        assert_eq!(a.cached, b.cached);
        assert_eq!(a.reasoning, b.reasoning);
        assert_eq!(a.total, b.total);
        assert_eq!(a.sessions, b.sessions);
        assert_eq!(a.files_read, b.files_read);
        assert_eq!(a.files_failed, b.files_failed);
        assert_eq!(a.duplicates, b.duplicates);
        assert_eq!(a.incomplete, b.incomplete);
        assert_eq!(a.buckets, b.buckets);
        assert_eq!(a.long_context, b.long_context);
    }

    fn bump_mtime(path: &Path, secs: u64) {
        let f = std::fs::OpenOptions::new().write(true).open(path).unwrap();
        let cur = f.metadata().unwrap().modified().unwrap();
        f.set_modified(cur + std::time::Duration::from_secs(secs))
            .unwrap();
    }

    #[test]
    fn cached_codex_scan_matches_uncached_across_append_rewrite_half_line_add_delete() {
        let d = std::env::temp_dir().join(format!(
            "qbgate-codex-cache-{}-{}",
            std::process::id(),
            Local::now().format("%H%M%S%f")
        ));
        let home = d.join("home");
        let day = home.join("sessions/2026/09/20");
        std::fs::create_dir_all(&day).unwrap();
        let file = day.join("rollout-1.jsonl");
        let base = concat!(
            r#"{"type":"session_meta","timestamp":"2026-09-20T12:00:00Z","payload":{"id":"s1"}}"#,
            "\n",
            r#"{"type":"turn_context","timestamp":"2026-09-20T12:00:01Z","payload":{"model":"gpt-5.6-sol"}}"#,
            "\n",
            r#"{"type":"event_msg","timestamp":"2026-09-20T12:00:05Z","payload":{"type":"token_count","info":{"total_token_usage":{"input_tokens":1000,"cached_input_tokens":400,"output_tokens":50,"total_tokens":1050},"last_token_usage":{"input_tokens":1000}}}}"#,
            "\n",
        );
        std::fs::write(&file, base).unwrap();

        let mut cache = CodexUsageCache::new();

        // 1. 冷启动
        let (cold, s1) = cache.read(&home, 0).unwrap();
        assert_codex_eq(&cold, &read_uncached(&home, 0).unwrap());
        assert_eq!(s1.files_full_read, 1);

        // 2. 无变化：零读取
        let (warm, s2) = cache.read(&home, 0).unwrap();
        assert_codex_eq(&warm, &cold);
        assert_eq!(s2.bytes_read, 0);
        assert_eq!(s2.files_cache_hit, 1);

        // 3. 追加新 token_count（不重复写 turn_context，验证增量续读沿用先前模型）
        let extra = concat!(
            r#"{"type":"event_msg","timestamp":"2026-09-20T12:01:05Z","payload":{"type":"token_count","info":{"total_token_usage":{"input_tokens":1500,"cached_input_tokens":600,"output_tokens":90,"total_tokens":1590},"last_token_usage":{"input_tokens":500}}}}"#,
            "\n",
        );
        {
            use std::io::Write;
            let mut f = std::fs::OpenOptions::new()
                .append(true)
                .open(&file)
                .unwrap();
            f.write_all(extra.as_bytes()).unwrap();
        }
        let (after_append, s3) = cache.read(&home, 0).unwrap();
        assert_codex_eq(&after_append, &read_uncached(&home, 0).unwrap());
        assert_eq!(s3.files_tail_read, 1);
        assert_eq!(s3.files_full_read, 0);
        assert_eq!(after_append.buckets[0].model, "gpt-5.6-sol");
        assert_eq!(after_append.total, 1590.0);

        // 4. 半行未写完 -> 补齐
        let line3 = concat!(
            r#"{"type":"event_msg","timestamp":"2026-09-20T12:02:05Z","payload":{"type":"token_count","info":{"total_token_usage":{"input_tokens":1700,"cached_input_tokens":600,"output_tokens":110,"total_tokens":1810},"last_token_usage":{"input_tokens":200}}}}"#,
            "\n",
        );
        let split = line3.len() / 2;
        {
            use std::io::Write;
            let mut f = std::fs::OpenOptions::new()
                .append(true)
                .open(&file)
                .unwrap();
            f.write_all(&line3.as_bytes()[..split]).unwrap();
        }
        let (after_half, _) = cache.read(&home, 0).unwrap();
        assert_codex_eq(&after_half, &read_uncached(&home, 0).unwrap());

        {
            use std::io::Write;
            let mut f = std::fs::OpenOptions::new()
                .append(true)
                .open(&file)
                .unwrap();
            f.write_all(&line3.as_bytes()[split..]).unwrap();
        }
        let (after_done, s4) = cache.read(&home, 0).unwrap();
        assert_codex_eq(&after_done, &read_uncached(&home, 0).unwrap());
        assert_eq!(s4.files_tail_read, 1);
        assert_eq!(after_done.total, 1810.0);

        // 5. 变短改写
        std::fs::write(&file, base).unwrap();
        let (after_shrink, s5) = cache.read(&home, 0).unwrap();
        assert_codex_eq(&after_shrink, &read_uncached(&home, 0).unwrap());
        assert_eq!(s5.files_full_read, 1);

        // 6. 同长度改写（output 50 → 80, total 1050 → 1080）+ 推进 mtime
        let same_len = base
            .replace("\"output_tokens\":50", "\"output_tokens\":80")
            .replace("\"total_tokens\":1050", "\"total_tokens\":1080");
        assert_eq!(same_len.len(), base.len());
        std::fs::write(&file, &same_len).unwrap();
        bump_mtime(&file, 2);
        let (after_same, s6) = cache.read(&home, 0).unwrap();
        assert_codex_eq(&after_same, &read_uncached(&home, 0).unwrap());
        assert_eq!(s6.files_full_read, 1);
        assert_eq!(after_same.output, 80.0);

        // 7. 改写前段同时变长 -> 锚点失效回退整份重读
        let longer_rewritten = format!(
            "{}{}",
            same_len.replace("gpt-5.6-sol", "gpt-6.0-new"),
            extra,
        );
        std::fs::write(&file, &longer_rewritten).unwrap();
        bump_mtime(&file, 4);
        let (after_rewrite, s7) = cache.read(&home, 0).unwrap();
        assert_codex_eq(&after_rewrite, &read_uncached(&home, 0).unwrap());
        assert_eq!(s7.files_full_read, 1);
        assert_eq!(after_rewrite.buckets[0].model, "gpt-6.0-new");

        // 8. 新增文件与删除文件
        let file2 = day.join("rollout-2.jsonl");
        std::fs::write(&file2, base.replace("\"id\":\"s1\"", "\"id\":\"s2\"")).unwrap();
        let (after_add, s8) = cache.read(&home, 0).unwrap();
        assert_codex_eq(&after_add, &read_uncached(&home, 0).unwrap());
        assert_eq!(s8.files_full_read, 1);
        assert_eq!(s8.files_cache_hit, 1);
        assert_eq!(cache.cached_file_count(), 2);

        std::fs::remove_file(&file).unwrap();
        let (after_del, s9) = cache.read(&home, 0).unwrap();
        assert_codex_eq(&after_del, &read_uncached(&home, 0).unwrap());
        assert_eq!(s9.bytes_read, 0);
        assert_eq!(cache.cached_file_count(), 1);

        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn concurrent_codex_scans_read_files_only_once() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        use std::sync::{Condvar, Mutex};

        let d = std::env::temp_dir().join(format!(
            "qbgate-codex-conc-{}-{}",
            std::process::id(),
            Local::now().format("%H%M%S%f")
        ));
        let home = d.join("home");
        let day = home.join("sessions/2026/09/20");
        std::fs::create_dir_all(&day).unwrap();
        let content = concat!(
            r#"{"type":"session_meta","timestamp":"2026-09-20T12:00:00Z","payload":{"id":"s1"}}"#,
            "\n",
            r#"{"type":"event_msg","timestamp":"2026-09-20T12:00:05Z","payload":{"type":"token_count","info":{"total_token_usage":{"input_tokens":100,"output_tokens":10,"total_tokens":110}}}}"#,
            "\n",
        );
        std::fs::write(day.join("r1.jsonl"), content).unwrap();

        let cache = Arc::new(Mutex::new(CodexUsageCache::new()));
        let opens = Arc::new(AtomicUsize::new(0));
        let gate = Arc::new((Mutex::new(0_u8), Condvar::new()));

        let (c1, h1, o1, g1) = (
            Arc::clone(&cache),
            home.clone(),
            Arc::clone(&opens),
            Arc::clone(&gate),
        );
        let t1 = std::thread::spawn(move || {
            let mut guard = c1.lock().unwrap();
            let hook = move |_: &Path| {
                o1.fetch_add(1, Ordering::SeqCst);
                let (lock, cv) = &*g1;
                let mut stage = lock.lock().unwrap();
                *stage = 1;
                cv.notify_all();
                let _ = cv.wait_timeout_while(stage, std::time::Duration::from_secs(2), |s| *s < 2);
            };
            guard.read_hooked(&h1, 0, Some(&hook)).unwrap()
        });

        let (c2, h2, o2, g2) = (
            Arc::clone(&cache),
            home.clone(),
            Arc::clone(&opens),
            Arc::clone(&gate),
        );
        let t2 = std::thread::spawn(move || {
            {
                let (lock, cv) = &*g2;
                let mut stage = lock.lock().unwrap();
                while *stage < 1 {
                    stage = cv.wait(stage).unwrap();
                }
                *stage = 2;
                cv.notify_all();
            }
            let mut guard = c2.lock().unwrap();
            let hook = move |_: &Path| {
                o2.fetch_add(1, Ordering::SeqCst);
            };
            guard.read_hooked(&h2, 0, Some(&hook)).unwrap()
        });

        let (u1, s1) = t1.join().unwrap();
        let (u2, s2) = t2.join().unwrap();
        assert_codex_eq(&u1, &u2);
        assert_eq!(opens.load(Ordering::SeqCst), 1);
        assert_eq!(s1.files_full_read, 1);
        assert_eq!(s2.files_full_read, 0);
        assert_eq!(s2.files_cache_hit, 1);
        assert_eq!(s2.bytes_read, 0);

        let _ = std::fs::remove_dir_all(&d);
    }
}
