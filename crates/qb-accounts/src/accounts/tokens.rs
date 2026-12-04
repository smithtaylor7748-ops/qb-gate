//! 槽位用掉的 token：从官方客户端自己写在本机的会话转写里数出来。
//!
//! # 数据从哪来
//!
//! `<槽位目录>\projects\<项目>\<会话>.jsonl`。每一行是一条 JSON 记录，
//! `type` 为 `assistant` 的那些带着 `message.model` 与 `message.usage`：
//!
//! ```text
//! input_tokens · output_tokens · cache_creation_input_tokens · cache_read_input_tokens
//! cache_creation: { ephemeral_5m_input_tokens, ephemeral_1h_input_tokens }
//! ```
//!
//! 零网络请求。跟 [`super::usage`] 同一条口径 —— 面板只是把官方客户端
//! 已经落盘的东西读出来显示，不调任何接口（CLAUDE.md「不许加的功能」第 4 行）。
//!
//! # ⛔ 不去重的话，数出来的是真实用量的两倍
//!
//! 续接会话、自动压缩、`--continue`，都会新开一个转写文件并把之前的消息
//! 原样重放进去，包括 assistant 那几条和它们的 `usage`。
//! 实机 2026-09-16 在 `main` 槽位上数过：
//!
//! | | 条数 | 输出 token |
//! |---|--:|--:|
//! | 不去重 | 6,049 | 6,377,231 |
//! | 去重后 | 3,189 | 2,960,298 |
//!
//! **2.15 倍。** 而且多出来的那一倍长得完全像真数据 —— 没有任何地方会报错，
//! 界面上只会显示一个偏大的数字。去重键是 `message.id` + `requestId`：
//! 带上 `requestId` 是为了万一上游哪天真的为同一条消息发两次请求 ——
//! 那是两次真实开销，不该被合成一条。
//!
//! 同一个键出现多次时**留最完整的那一份**（0.25.1 之后，参照 cc-switch，MIT）：
//! 有用量的胜过四类全 0 的 → 带 `stop_reason` 的胜过没带的 → 输出大的胜过小的 →
//! 都一样时留时刻早的（原件，不是重放）。实机 2026-09-24 数过：一个会话里
//! 490 个键有多行，行与行的用量一个都没差 —— 所以对今天的数据这条是无损的；
//! 它防的是 cc-switch 实测过的另一种形状：子代理的短请求只写了 `message_start`
//! 那一刻的快照（输出 1、没有 `stop_reason`），后面那行才是完整的。
//! 按「先见到的」留，留下的恰好是那份快照。
//!
//! # ⛔ 缓存写分两档，单价差一截
//!
//! `cache_creation_input_tokens` 是合计；`cache_creation` 里分成 5 分钟档与
//! 1 小时档。官方价：5 分钟档写 = 输入 ×1.25，**1 小时档写 = 输入 ×2**。
//! 实机 2026-09-24：一个会话 633 条回复、320 万缓存写 token **全是 1 小时档**，
//! 5 分钟档是 0。拿 5 分钟档的价去乘，这一块会少算 37.5%，而界面上看起来
//! 跟真的一样。所以这里把 1 小时档单独记成 `cache_write_1h`，算钱的那一层
//! （`qb-app::usecase::token_summary`）分两档乘。没有 `cache_creation` 对象的
//! 旧记录全按 5 分钟档 —— 那是 API 的默认 TTL。
//!
//! # ⛔ 四类全 0 的不入账
//!
//! `<synthetic>` 那几条（`isApiErrorMessage: true` 的报错、被打断的请求）
//! 也带 `usage`，只是四类全是 0。0.25.1 之前它们照样算「1 条回复」——
//! 使用者看到的是「今天 1 条回复，输入 0、输出 0」，而那一条其实是一句
//! 「请重新登录」。实机 7 天 26,581 条里有 63 条 `<synthetic>`、65 条全 0。
//!
//! 现在它们不进桶、不算回复，单独数在 [`TokenUsage::empty_replies`] 里，
//! 界面照实说「另有 N 条报错没计入」—— 不瞒，也不冒充用量。
//! （cc-switch 的「任一计费维度 > 0 才导入」是同一条口径。）
//!
//! # 范围：槽位目录 + 默认目录里**认得出归属**的那部分
//!
//! 0.20.0 第一版只数槽位目录。实测那是错的：这台机器上两个槽位的
//! `projects\` **两周没人写过**（最后一条 9-02 / 9-04），而同一天
//! `~\.claude\projects` 里有 780 条回复、2.9 亿 token。原因是
//! 桌面端 Code 页里跑的会话不吃 `CLAUDE_CONFIG_DIR`（档案 §7.26），
//! 转写全落在默认目录。只数槽位目录的结果是：**界面上永远是零**。
//!
//! 所以两处都数。默认目录那部分要判归属，**三级判定，按代价从低到高**：
//!
//! | 级 | 依据 | 来源 |
//! |---|---|---|
//! | ① | [`OwnerIndex`]：桌面端资料目录里 `claude-code-sessions\<accountUuid>\<orgUuid>\local_*.json` 的 `cliSessionId` 对上转写的会话 id | 桌面端每开一个 Code 页会话就写一条，账户 uuid 是它自己写在路径里的 |
//! | ② | 项目目录名里嵌着 `scratch-workspaces-<accountUuid>-<orgUuid>-…` | 桌面端「无文件夹」会话的 cwd 就长这样，转写按 cwd 编码成目录名 |
//! | ③ | 文件里 `bridge-session` 行上的 `ownerAccountUuid` | 旧格式：Claude Code ≤ 2.1.270 写的 |
//!
//! ⛔ **第 ③ 级已经死了一半。** 0.21.0 时它是唯一依据；实测 2026-09-20
//! 这台机器上 Claude Code **2.1.271 起（09-15 之后）的转写一份都不带**
//! `bridge-session` 行 —— 31 份新转写零命中，当天 822 条回复 / 3.3 亿 token
//! 全落进「未归属」，界面上是一个斩钉截铁的 0。留着它是为了旧转写，
//! 别再把它当唯一依据；也别去 assistant 行上找 `ownerAccountUuid`，那里从来没有。
//!
//! 第 ① 级才是现在的主力：同一天 107 份转写里 66 份带旧标记、23 份只能靠它、
//! 7 份只能靠第 ② 级；还剩 11 份（多是终端里直接起的旧会话）三级都归不出。
//!
//! ⛔ **归不出来的那部分不许摊给任何账户。** 它们单独报在 `unattributed` 里，
//! 界面照实说「归不到槽位」。按「默认目录当前登录的是谁」去摊派是很诱人的，
//! 但那是拿一个此刻的快照去认领几个月的历史，换账户过一次就全错了。
//!
//! [`scan_all_slots`] 一次把默认目录分给**所有**槽位（用量明细页的「按账户」表）：
//! 默认目录只扫一遍，归到面板里没有的账户的单独一堆，不并进任何一行。
//!
//! # 子代理转写也要数
//!
//! `projects\<项目>\<会话>\subagents\agent-*.jsonl` 是子代理的转写，形状一样、
//! 用量一样真实（实测一天 27 份）。它归**父会话**（目录名就是父会话 id），
//! 归属判定跟着父会话走。0.25.0 之前 `transcripts()` 只下一层，这些全漏了。
//!
//! Claude Code 的 Workflow 再多套一层：`subagents\workflows\wf_<ID>\*.jsonl`
//! （cc-switch 的文件扫描里写着，漏了它 Workflow 的用量整个不计）。这台机器上
//! 还没有，别人的机器上有 —— 一样归父会话。
//!
//! # 内存增量缓存（2026-12-04）
//!
//! 早期实测两个槽位合计只有 90 MB，全量扫一遍 0.46 秒，因此当时没做缓存。
//! 实际长期使用后，单机 `~\.claude\projects` 可长到数 GB（数百份转写、单份近 200 MB），
//! 加上桌面端数百份 `local_*.json`，概览页每分钟轮询全量重读会把 CPU 与系统缓存读 IO 拖满。
//!
//! 现在全部解析结果都按「路径 + 长度 + 修改时间」缓存在进程内存中（不落盘）：
//!
//! - 文件元数据未变：直接复用缓存条目，零磁盘读；
//! - 转写文件变长：核对文件开头与上次已提交（`\n` 结尾）偏移紧前面各 256 字节锚点，
//!   全对上才从上次偏移增量续读，核对不上或文件变短/同长改写则整份重读；
//! - 尾部还没写完换行符的残行单独记在 `tail`，下次变长时从上一个已提交偏移重读；
//! - 已删除的文件和目录随扫描及时移出缓存；
//! - 读行改为复用 `Vec<u8>` 字节缓冲 + 字节级标记粗筛（先找 `"usage"` / `ownerAccountUuid`，
//!   命中才校验 UTF-8 并用零 DOM 反序列化解析），第 ③ 级旧标记与用量在同一次扫描里一起取完；
//! - 同一类扫描通过进程内互斥锁串行化（**绝不拿 `operations::exclusive()`**，不挡看门狗），
//!   并发进来的第二个请求等第一个扫完直接命中缓存；
//! - **常驻内存估算**：重复的模型名、项目名、账户 uuid 通过 `Arc<str>` 共享，项目名与会话 id
//!   按文件级存放、不复制到每条记录；每条唯一回复约 190 字节（结构体 + 去重键堆内存），
//!   实测 739 份转写（约 5.9 GB、9.1 万条唯一回复）`TranscriptCache` 约 **16.5 MB**，
//!   `OwnerIndexCache`（400+ 份 `local_*.json`）约 **0.12 MB**；热扫读取 0 字节、耗时约 35 ms。
//!
//! 内存估算：每条缓存记录约 88 字节结构体 + ~55 字节去重键堆分配（模型名、项目目录名、
//! 会话 id 均按 `Arc<str>` 跨条目/跨文件共享），且文件内预先按去重键合并。
//! 数 GB 转写（十万级唯一回复）常驻缓存通常在十到几十 MB 量级。

pub use crate::scan_cache::ScanStats;
use crate::scan_cache::{
    maybe_shrink_line_buf, trim_line_end, ByteNeedle, CountingReader, FileStamp, PrefixAnchor,
    StringInterner,
};
use serde::Serialize;
use std::borrow::Cow;
use std::collections::{HashMap, HashSet};
use std::io::{BufRead, BufReader, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};
use ts_rs::TS;

const USAGE_NEEDLE: ByteNeedle<'static> = ByteNeedle::new(b"\"usage\"");
const ASSISTANT_NEEDLE: ByteNeedle<'static> = ByteNeedle::new(b"\"assistant\"");
const OWNER_NEEDLE: ByteNeedle<'static> = ByteNeedle::new(b"ownerAccountUuid");

/// 「最近请求」最多带几条。用量明细页按区间再筛、再截到 200。
pub const RECENT_CAP: usize = 500;

/// 按小时的桶只留最近这么久 —— 只给「今天」那一档画按小时的柱子用。
/// 取 48 小时而不是「今天」：「今天」是调用方按本地日期定的，这里多留一天，
/// 不管哪边先跨过零点都够用。
const HOURLY_WINDOW_MS: i64 = 48 * 60 * 60 * 1000;

// ------------------------------------------------------------------ 归属索引

/// 桌面端 Code 页留下的「会话 → 账户」索引（文件头第 ① 级）。
///
/// 桌面端每开一个 Code 会话，就在**它自己的资料目录**里写一条记录：
/// `<资料目录>\claude-code-sessions\<accountUuid>\<orgUuid>\local_<id>.json`，
/// 里面 `cliSessionId` 就是转写的会话 id（`projects\<项目>\<会话>.jsonl` 的文件名）。
/// 账户 uuid 直接取路径里那一段 —— 桌面端自己写的，不是猜的。
///
/// 纯函数吃目录列表：哪些目录算桌面端资料目录由 `AccountRoots::desktop_profile_dirs`
/// 决定（「Claude 的目录名怎么拼」全项目只在那一处），单测自己搭临时目录。
#[derive(Debug, Default, Clone)]
pub struct OwnerIndex {
    /// 会话 id（小写）→ 账户 uuid（原样）。
    owners: HashMap<String, String>,
}

#[derive(Debug, Clone)]
struct CachedOwnerFile {
    stamp: FileStamp,
    cli_session_id: Option<Arc<str>>,
}

/// `local_*.json` 的进程内缓存：键是路径 + 长度 + 修改时间，没变的文件不再打开。
#[derive(Debug, Default)]
pub struct OwnerIndexCache {
    files: HashMap<PathBuf, CachedOwnerFile>,
    root_files: HashMap<PathBuf, HashSet<PathBuf>>,
    uuids: StringInterner,
}

fn global_owner_index_cache() -> &'static Mutex<OwnerIndexCache> {
    static CACHE: OnceLock<Mutex<OwnerIndexCache>> = OnceLock::new();
    CACHE.get_or_init(|| Mutex::new(OwnerIndexCache::default()))
}

impl OwnerIndexCache {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn scan(&mut self, profile_dirs: &[PathBuf]) -> (OwnerIndex, ScanStats) {
        let mut owners = HashMap::new();
        let mut stats = ScanStats::default();
        let mut scanned_roots: HashSet<PathBuf> = HashSet::new();

        for dir in profile_dirs {
            let root = dir.join("claude-code-sessions");
            scanned_roots.insert(root.clone());
            let mut seen = HashSet::new();

            if let Ok(accounts) = std::fs::read_dir(&root) {
                for account in accounts.flatten() {
                    let uuid = account.file_name().to_string_lossy().to_string();
                    // 目录名不像 uuid 的一律跳过：那不是桌面端写的账户目录。
                    if !looks_like_uuid(&uuid) {
                        continue;
                    }
                    let uuid_arc = self.uuids.intern(&uuid);
                    let Ok(orgs) = std::fs::read_dir(account.path()) else {
                        continue;
                    };
                    for org in orgs.flatten() {
                        let Ok(files) = std::fs::read_dir(org.path()) else {
                            continue;
                        };
                        for f in files.flatten() {
                            let name = f.file_name().to_string_lossy().to_string();
                            if !(name.starts_with("local_") && name.ends_with(".json")) {
                                continue;
                            }
                            let path = f.path();
                            let stamp = FileStamp::from_dir_entry(&f);
                            seen.insert(path.clone());

                            let cli = if let Some(stamp) = stamp {
                                if let Some(cached) =
                                    self.files.get(&path).filter(|c| c.stamp == stamp)
                                {
                                    stats.files_cache_hit += 1;
                                    cached.cli_session_id.clone()
                                } else {
                                    match std::fs::read(&path) {
                                        Ok(bytes) => {
                                            stats.files_full_read += 1;
                                            stats.bytes_read += bytes.len() as u64;
                                            let parsed = parse_local_session_id(&bytes)
                                                .map(Arc::<str>::from);
                                            self.files.insert(
                                                path,
                                                CachedOwnerFile {
                                                    stamp,
                                                    cli_session_id: parsed.clone(),
                                                },
                                            );
                                            parsed
                                        }
                                        Err(_) => {
                                            self.files.remove(&path);
                                            None
                                        }
                                    }
                                }
                            } else {
                                self.files.remove(&path);
                                match std::fs::read(&path) {
                                    Ok(bytes) => {
                                        stats.files_full_read += 1;
                                        stats.bytes_read += bytes.len() as u64;
                                        parse_local_session_id(&bytes).map(Arc::<str>::from)
                                    }
                                    Err(_) => None,
                                }
                            };

                            if let Some(cli) = cli {
                                owners.insert(cli.to_string(), uuid_arc.to_string());
                            }
                        }
                    }
                }
            }

            if let Some(old) = self.root_files.insert(root.clone(), seen) {
                let current = &self.root_files[&root];
                for removed in old.difference(current) {
                    self.files.remove(removed);
                }
            }
        }

        // 清掉磁盘上已经不存在的旧资料目录条目。
        let stale_roots: Vec<PathBuf> = self
            .root_files
            .keys()
            .filter(|r| !scanned_roots.contains(*r) && !r.is_dir())
            .cloned()
            .collect();
        for root in stale_roots {
            if let Some(old) = self.root_files.remove(&root) {
                for p in old {
                    self.files.remove(&p);
                }
            }
        }

        (OwnerIndex { owners }, stats)
    }

    /// 估算缓存本身占用的内存字节数（含路径、会话 id 与驻留 UUID）。
    pub fn approximate_memory_bytes(&self) -> usize {
        let mut bytes = std::mem::size_of::<Self>();
        bytes += self.files.capacity()
            * (std::mem::size_of::<PathBuf>() + std::mem::size_of::<CachedOwnerFile>());
        for (p, c) in &self.files {
            bytes += p.as_os_str().len();
            if let Some(id) = &c.cli_session_id {
                bytes += id.len() + 16;
            }
        }
        bytes
    }
}

impl OwnerIndex {
    /// 一条记录都没有。`for_slot` 用它 —— 只数槽位目录时归属根本不成立。
    pub fn empty() -> Self {
        Self::default()
    }

    pub fn scan(profile_dirs: &[PathBuf]) -> Self {
        if profile_dirs.is_empty() {
            return Self::empty();
        }
        let mut cache = global_owner_index_cache()
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        cache.scan(profile_dirs).0
    }

    /// 无缓存直读，供单测核对「有缓存与无缓存结果一致」。
    pub fn scan_uncached(profile_dirs: &[PathBuf]) -> Self {
        let mut cache = OwnerIndexCache::new();
        cache.scan(profile_dirs).0
    }

    pub fn owner_of_session(&self, session_id: &str) -> Option<&str> {
        self.owners
            .get(&session_id.to_ascii_lowercase())
            .map(String::as_str)
    }

    pub fn len(&self) -> usize {
        self.owners.len()
    }

    pub fn is_empty(&self) -> bool {
        self.owners.is_empty()
    }
}

/// `8-4-4-4-12` 的十六进制串。只认形状，不认版本位。
fn looks_like_uuid(s: &str) -> bool {
    s.len() == 36
        && s.char_indices().all(|(i, c)| match i {
            8 | 13 | 18 | 23 => c == '-',
            _ => c.is_ascii_hexdigit(),
        })
}

/// 从转写的项目目录名里认出账户 uuid（文件头第 ② 级）。
///
/// 桌面端「无文件夹」会话的 cwd 是
/// `%APPDATA%\Claude-<标签>\scratch-workspaces\<accountUuid>\<orgUuid>\scratch-…`，
/// 官方把 cwd 里的分隔符换成 `-` 当项目目录名，uuid 只含十六进制和连字符，
/// 原样活了下来 —— 所以不用打开文件就能认。
pub fn owner_from_project_name(project: &str) -> Option<String> {
    const MARK: &str = "scratch-workspaces-";
    let start = project.find(MARK)? + MARK.len();
    let candidate = project.get(start..start + 36)?;
    looks_like_uuid(candidate).then(|| candidate.to_string())
}

/// 一份转写文件：路径、它属于哪个会话、在哪个项目目录下。
#[derive(Debug, Clone, PartialEq)]
pub struct Transcript {
    pub path: PathBuf,
    /// 会话 id。主转写 = 文件名；子代理转写 = 父会话目录名。
    pub session_id: String,
    /// 项目目录名（官方按 cwd 编码出来的那一段）。
    pub project: String,
}

/// 一条 assistant 回复的用量。
#[derive(Debug, Clone, PartialEq)]
pub struct Entry {
    /// 去重键：`message.id` + `requestId`。见文件头。
    pub key: String,
    /// 这条回复的时刻，毫秒。`i64::MIN` = 这条记录没带时刻。
    pub at: i64,
    pub model: String,
    pub input: i64,
    pub output: i64,
    /// 缓存写合计（5 分钟档 + 1 小时档）。
    pub cache_write: i64,
    /// 其中 1 小时档。两档单价不同，见文件头。
    pub cache_write_1h: i64,
    pub cache_read: i64,
    /// 这一行带没带 `stop_reason`。去重时用来挑最完整的那一份。
    pub stop: bool,
    /// 项目目录名。解析单行时为空，读文件时由调用方填。
    pub project: String,
    /// 会话 id。同上。
    pub session: String,
}

impl Entry {
    /// 四类全 0：报错、被打断、`<synthetic>` —— 不是一次计费。见文件头。
    pub fn is_empty(&self) -> bool {
        self.input == 0 && self.output == 0 && self.cache_write == 0 && self.cache_read == 0
    }
}

/// 一个「日 × 模型」桶。按本机本地时区切天 —— 使用者看的是自己的日历。
#[derive(Debug, Clone, Serialize, PartialEq, TS)]
#[ts(export)]
pub struct TokenBucket {
    /// `YYYY-MM-DD`，本地时区。
    pub day: String,
    /// 官方写下的模型名，原样给出，不做任何美化或归并。
    /// `usage.speed` 不是 `standard` 的回复在后面带 ` (<speed>)` —— 那一档另有价。
    pub model: String,
    #[ts(type = "number")]
    pub input: i64,
    #[ts(type = "number")]
    pub output: i64,
    /// 缓存写合计（5 分钟档 + 1 小时档）。
    #[ts(type = "number")]
    pub cache_write: i64,
    /// 其中 1 小时档。单价是 5 分钟档的 1.6 倍（输入 ×2 对 ×1.25），见文件头。
    #[ts(type = "number")]
    pub cache_write_1h: i64,
    #[ts(type = "number")]
    pub cache_read: i64,
    /// 这个桶里有几条回复。
    #[ts(type = "number")]
    pub messages: i64,
}

/// 最近 48 小时的「日 × 小时 × 模型」桶。用量明细页「今天」那一档按小时画。
#[derive(Debug, Clone, Serialize, PartialEq, TS)]
#[ts(export)]
pub struct TokenHourBucket {
    /// `YYYY-MM-DD`，本地时区。
    pub day: String,
    /// 本地小时，0–23。
    pub hour: u8,
    pub model: String,
    #[ts(type = "number")]
    pub input: i64,
    #[ts(type = "number")]
    pub output: i64,
    #[ts(type = "number")]
    pub cache_write: i64,
    #[ts(type = "number")]
    pub cache_write_1h: i64,
    #[ts(type = "number")]
    pub cache_read: i64,
    #[ts(type = "number")]
    pub messages: i64,
}

/// 一条回复。用量明细页「最近请求」那张表（cc-switch 的请求日志）。
#[derive(Debug, Clone, Serialize, PartialEq, TS)]
#[ts(export)]
pub struct TokenRequest {
    /// `YYYY-MM-DD`，本地时区。
    pub day: String,
    /// `HH:MM:SS`，本地时区。
    pub time: String,
    pub model: String,
    #[ts(type = "number")]
    pub input: i64,
    #[ts(type = "number")]
    pub output: i64,
    #[ts(type = "number")]
    pub cache_write: i64,
    #[ts(type = "number")]
    pub cache_write_1h: i64,
    #[ts(type = "number")]
    pub cache_read: i64,
    /// 项目目录名（官方按 cwd 编码出来的那一段）。
    pub project: String,
    /// 会话 id 的前 8 位 —— 认得出是哪一段对话就够了。
    pub session: String,
}

/// 某一天有几条四类全 0、没入账的回复。按天记是为了能跟着时间档一起筛 ——
/// 「今天另有 1 条报错」不能是三个月的累计。
#[derive(Debug, Clone, Serialize, PartialEq, TS)]
#[ts(export)]
pub struct TokenEmptyDay {
    /// `YYYY-MM-DD`，本地时区。
    pub day: String,
    #[ts(type = "number")]
    pub replies: i64,
}

/// 一个槽位的 token 统计。
///
/// 后面那几个计数不是装饰，它们是「这份统计覆盖了多少」的证据。
/// 只给总数的话，「读了 41 个文件」和「读了 3 个、38 个打不开」
/// 在界面上长得一模一样。
#[derive(Debug, Clone, Default, Serialize, PartialEq, TS)]
#[ts(export)]
pub struct TokenUsage {
    /// 日 × 模型，按 `day` 再按 `model` 升序。
    pub buckets: Vec<TokenBucket>,
    /// 有用量记录的会话数（子代理并进父会话）。
    #[ts(type = "number")]
    pub sessions: i64,
    /// 读成功的转写文件数。
    #[ts(type = "number")]
    pub files_read: i64,
    /// 打不开或读坏了的转写文件数。不为零就要在界面上说。
    #[ts(type = "number")]
    pub files_failed: i64,
    /// 被去重丢掉的条数。见文件头 —— 这个数通常和留下的一样大。
    #[ts(type = "number")]
    pub duplicates: i64,
    /// 没有可用时刻、落不进任何一天的条数。
    #[ts(type = "number")]
    pub undated: i64,
    /// 默认目录里**归不到任何槽位**的用量，同样按日 × 模型分桶。
    ///
    /// 单独一列而不是并进 `buckets`：它不属于这个账户，也不属于别的账户 ——
    /// 摊给谁都是编。界面把它当成一行旁注显示。
    pub unattributed: Vec<TokenBucket>,
    /// 四类全 0、没有入账的回复数（报错、被打断）。见文件头。
    #[ts(type = "number")]
    pub empty_replies: i64,
    /// 同上，按天。没有时刻的不在这里（落不进任何一天）。
    pub empty_days: Vec<TokenEmptyDay>,
    /// 最近 48 小时，日 × 小时 × 模型。
    pub hourly: Vec<TokenHourBucket>,
    /// 最近的回复，新的在前，最多 [`RECENT_CAP`] 条。
    pub recent: Vec<TokenRequest>,
}

// ------------------------------------------------------------------ 零 DOM JSON 解析

/// 借用 JSON 键名（无转义时零分配）。
struct BorrowedKey<'de>(Cow<'de, str>);

impl<'de> serde::Deserialize<'de> for BorrowedKey<'de> {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        struct V;
        impl<'de> serde::de::Visitor<'de> for V {
            type Value = Cow<'de, str>;
            fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                f.write_str("a JSON object key")
            }
            fn visit_borrowed_str<E: serde::de::Error>(
                self,
                v: &'de str,
            ) -> Result<Self::Value, E> {
                Ok(Cow::Borrowed(v))
            }
            fn visit_str<E: serde::de::Error>(self, v: &str) -> Result<Self::Value, E> {
                Ok(Cow::Owned(v.to_string()))
            }
            fn visit_string<E: serde::de::Error>(self, v: String) -> Result<Self::Value, E> {
                Ok(Cow::Owned(v))
            }
        }
        d.deserialize_str(V).map(BorrowedKey)
    }
}

/// 宽松读取 JSON 字符串字段：是字符串就返回 `Some`，其他类型（null / 数字 / 对象等）忽略返回 `None`。
struct OptString(Option<String>);

impl<'de> serde::Deserialize<'de> for OptString {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        struct V;
        impl<'de> serde::de::Visitor<'de> for V {
            type Value = Option<String>;
            fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                f.write_str("any JSON value")
            }
            fn visit_str<E: serde::de::Error>(self, v: &str) -> Result<Self::Value, E> {
                Ok(Some(v.to_string()))
            }
            fn visit_string<E: serde::de::Error>(self, v: String) -> Result<Self::Value, E> {
                Ok(Some(v))
            }
            fn visit_bool<E: serde::de::Error>(self, _: bool) -> Result<Self::Value, E> {
                Ok(None)
            }
            fn visit_i64<E: serde::de::Error>(self, _: i64) -> Result<Self::Value, E> {
                Ok(None)
            }
            fn visit_u64<E: serde::de::Error>(self, _: u64) -> Result<Self::Value, E> {
                Ok(None)
            }
            fn visit_f64<E: serde::de::Error>(self, _: f64) -> Result<Self::Value, E> {
                Ok(None)
            }
            fn visit_none<E: serde::de::Error>(self) -> Result<Self::Value, E> {
                Ok(None)
            }
            fn visit_unit<E: serde::de::Error>(self) -> Result<Self::Value, E> {
                Ok(None)
            }
            fn visit_seq<A: serde::de::SeqAccess<'de>>(
                self,
                mut seq: A,
            ) -> Result<Self::Value, A::Error> {
                while seq.next_element::<serde::de::IgnoredAny>()?.is_some() {}
                Ok(None)
            }
            fn visit_map<A: serde::de::MapAccess<'de>>(
                self,
                mut map: A,
            ) -> Result<Self::Value, A::Error> {
                while map
                    .next_entry::<serde::de::IgnoredAny, serde::de::IgnoredAny>()?
                    .is_some()
                {}
                Ok(None)
            }
        }
        d.deserialize_any(V).map(OptString)
    }
}

/// 宽松读取整数（对齐 `serde_json::Value::as_i64`：浮点数 / 字符串 / null 均回 `None`）。
struct OptI64(Option<i64>);

impl<'de> serde::Deserialize<'de> for OptI64 {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        struct V;
        impl<'de> serde::de::Visitor<'de> for V {
            type Value = Option<i64>;
            fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                f.write_str("any JSON value")
            }
            fn visit_i64<E: serde::de::Error>(self, v: i64) -> Result<Self::Value, E> {
                Ok(Some(v))
            }
            fn visit_u64<E: serde::de::Error>(self, v: u64) -> Result<Self::Value, E> {
                Ok(i64::try_from(v).ok())
            }
            fn visit_bool<E: serde::de::Error>(self, _: bool) -> Result<Self::Value, E> {
                Ok(None)
            }
            fn visit_f64<E: serde::de::Error>(self, _: f64) -> Result<Self::Value, E> {
                Ok(None)
            }
            fn visit_str<E: serde::de::Error>(self, _: &str) -> Result<Self::Value, E> {
                Ok(None)
            }
            fn visit_none<E: serde::de::Error>(self) -> Result<Self::Value, E> {
                Ok(None)
            }
            fn visit_unit<E: serde::de::Error>(self) -> Result<Self::Value, E> {
                Ok(None)
            }
            fn visit_seq<A: serde::de::SeqAccess<'de>>(
                self,
                mut seq: A,
            ) -> Result<Self::Value, A::Error> {
                while seq.next_element::<serde::de::IgnoredAny>()?.is_some() {}
                Ok(None)
            }
            fn visit_map<A: serde::de::MapAccess<'de>>(
                self,
                mut map: A,
            ) -> Result<Self::Value, A::Error> {
                while map
                    .next_entry::<serde::de::IgnoredAny, serde::de::IgnoredAny>()?
                    .is_some()
                {}
                Ok(None)
            }
        }
        d.deserialize_any(V).map(OptI64)
    }
}

/// 从 `local_*.json` 字节里流式读出顶层 `cliSessionId`（小写），跳过其余字段不建 DOM。
fn parse_local_session_id(bytes: &[u8]) -> Option<String> {
    struct Root(Option<String>);
    impl<'de> serde::Deserialize<'de> for Root {
        fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
            struct V;
            impl<'de> serde::de::Visitor<'de> for V {
                type Value = Option<String>;
                fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                    f.write_str("a JSON object")
                }
                fn visit_map<A: serde::de::MapAccess<'de>>(
                    self,
                    mut map: A,
                ) -> Result<Self::Value, A::Error> {
                    let mut out = None;
                    while let Some(key) = map.next_key::<BorrowedKey<'de>>()? {
                        if key.0 == "cliSessionId" {
                            out = map
                                .next_value::<OptString>()?
                                .0
                                .map(|s| s.to_ascii_lowercase());
                        } else {
                            let _ = map.next_value::<serde::de::IgnoredAny>()?;
                        }
                    }
                    Ok(out)
                }
            }
            d.deserialize_map(V).map(Root)
        }
    }
    serde_json::from_slice::<Root>(bytes).ok()?.0
}

/// 从一行 JSON 里流式读出顶层 `ownerAccountUuid`，跳过其余字段不建 DOM。
fn parse_owner_marker(line: &str) -> Option<String> {
    struct Root(Option<String>);
    impl<'de> serde::Deserialize<'de> for Root {
        fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
            struct V;
            impl<'de> serde::de::Visitor<'de> for V {
                type Value = Option<String>;
                fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                    f.write_str("a JSON object")
                }
                fn visit_map<A: serde::de::MapAccess<'de>>(
                    self,
                    mut map: A,
                ) -> Result<Self::Value, A::Error> {
                    let mut out = None;
                    while let Some(key) = map.next_key::<BorrowedKey<'de>>()? {
                        if key.0 == "ownerAccountUuid" {
                            out = map.next_value::<OptString>()?.0;
                        } else {
                            let _ = map.next_value::<serde::de::IgnoredAny>()?;
                        }
                    }
                    Ok(out)
                }
            }
            d.deserialize_map(V).map(Root)
        }
    }
    serde_json::from_str::<Root>(line).ok()?.0
}

#[derive(Default)]
struct RawCacheCreation {
    ephemeral_1h: i64,
}

struct OptCacheCreation(Option<RawCacheCreation>);

impl<'de> serde::Deserialize<'de> for OptCacheCreation {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        struct V;
        impl<'de> serde::de::Visitor<'de> for V {
            type Value = Option<RawCacheCreation>;
            fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                f.write_str("any JSON value")
            }
            fn visit_map<A: serde::de::MapAccess<'de>>(
                self,
                mut map: A,
            ) -> Result<Self::Value, A::Error> {
                let mut out = RawCacheCreation::default();
                while let Some(key) = map.next_key::<BorrowedKey<'de>>()? {
                    if key.0 == "ephemeral_1h_input_tokens" {
                        out.ephemeral_1h = map.next_value::<OptI64>()?.0.unwrap_or(0);
                    } else {
                        let _ = map.next_value::<serde::de::IgnoredAny>()?;
                    }
                }
                Ok(Some(out))
            }
            fn visit_bool<E: serde::de::Error>(self, _: bool) -> Result<Self::Value, E> {
                Ok(None)
            }
            fn visit_i64<E: serde::de::Error>(self, _: i64) -> Result<Self::Value, E> {
                Ok(None)
            }
            fn visit_u64<E: serde::de::Error>(self, _: u64) -> Result<Self::Value, E> {
                Ok(None)
            }
            fn visit_f64<E: serde::de::Error>(self, _: f64) -> Result<Self::Value, E> {
                Ok(None)
            }
            fn visit_str<E: serde::de::Error>(self, _: &str) -> Result<Self::Value, E> {
                Ok(None)
            }
            fn visit_none<E: serde::de::Error>(self) -> Result<Self::Value, E> {
                Ok(None)
            }
            fn visit_unit<E: serde::de::Error>(self) -> Result<Self::Value, E> {
                Ok(None)
            }
            fn visit_seq<A: serde::de::SeqAccess<'de>>(
                self,
                mut seq: A,
            ) -> Result<Self::Value, A::Error> {
                while seq.next_element::<serde::de::IgnoredAny>()?.is_some() {}
                Ok(None)
            }
        }
        d.deserialize_any(V).map(OptCacheCreation)
    }
}

#[derive(Default)]
struct RawUsage {
    input_tokens: i64,
    output_tokens: i64,
    cache_creation_input_tokens: i64,
    cache_read_input_tokens: i64,
    ephemeral_1h: i64,
    speed: Option<String>,
}

struct OptUsage(Option<RawUsage>);

impl<'de> serde::Deserialize<'de> for OptUsage {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        struct V;
        impl<'de> serde::de::Visitor<'de> for V {
            type Value = Option<RawUsage>;
            fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                f.write_str("any JSON value")
            }
            fn visit_map<A: serde::de::MapAccess<'de>>(
                self,
                mut map: A,
            ) -> Result<Self::Value, A::Error> {
                let mut out = RawUsage::default();
                while let Some(key) = map.next_key::<BorrowedKey<'de>>()? {
                    match key.0.as_ref() {
                        "input_tokens" => {
                            out.input_tokens = map.next_value::<OptI64>()?.0.unwrap_or(0).max(0);
                        }
                        "output_tokens" => {
                            out.output_tokens = map.next_value::<OptI64>()?.0.unwrap_or(0).max(0);
                        }
                        "cache_creation_input_tokens" => {
                            out.cache_creation_input_tokens =
                                map.next_value::<OptI64>()?.0.unwrap_or(0).max(0);
                        }
                        "cache_read_input_tokens" => {
                            out.cache_read_input_tokens =
                                map.next_value::<OptI64>()?.0.unwrap_or(0).max(0);
                        }
                        "cache_creation" => {
                            out.ephemeral_1h = map
                                .next_value::<OptCacheCreation>()?
                                .0
                                .map_or(0, |c| c.ephemeral_1h);
                        }
                        "speed" => {
                            out.speed = map.next_value::<OptString>()?.0;
                        }
                        _ => {
                            let _ = map.next_value::<serde::de::IgnoredAny>()?;
                        }
                    }
                }
                Ok(Some(out))
            }
            fn visit_bool<E: serde::de::Error>(self, _: bool) -> Result<Self::Value, E> {
                Ok(None)
            }
            fn visit_i64<E: serde::de::Error>(self, _: i64) -> Result<Self::Value, E> {
                Ok(None)
            }
            fn visit_u64<E: serde::de::Error>(self, _: u64) -> Result<Self::Value, E> {
                Ok(None)
            }
            fn visit_f64<E: serde::de::Error>(self, _: f64) -> Result<Self::Value, E> {
                Ok(None)
            }
            fn visit_str<E: serde::de::Error>(self, _: &str) -> Result<Self::Value, E> {
                Ok(None)
            }
            fn visit_none<E: serde::de::Error>(self) -> Result<Self::Value, E> {
                Ok(None)
            }
            fn visit_unit<E: serde::de::Error>(self) -> Result<Self::Value, E> {
                Ok(None)
            }
            fn visit_seq<A: serde::de::SeqAccess<'de>>(
                self,
                mut seq: A,
            ) -> Result<Self::Value, A::Error> {
                while seq.next_element::<serde::de::IgnoredAny>()?.is_some() {}
                Ok(None)
            }
        }
        d.deserialize_any(V).map(OptUsage)
    }
}

#[derive(Default)]
struct RawMessage {
    id: Option<String>,
    model: Option<String>,
    stop_reason: Option<String>,
    usage: Option<RawUsage>,
}

struct OptMessage(Option<RawMessage>);

impl<'de> serde::Deserialize<'de> for OptMessage {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        struct V;
        impl<'de> serde::de::Visitor<'de> for V {
            type Value = Option<RawMessage>;
            fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                f.write_str("any JSON value")
            }
            fn visit_map<A: serde::de::MapAccess<'de>>(
                self,
                mut map: A,
            ) -> Result<Self::Value, A::Error> {
                let mut out = RawMessage::default();
                while let Some(key) = map.next_key::<BorrowedKey<'de>>()? {
                    match key.0.as_ref() {
                        "id" => out.id = map.next_value::<OptString>()?.0,
                        "model" => out.model = map.next_value::<OptString>()?.0,
                        "stop_reason" => out.stop_reason = map.next_value::<OptString>()?.0,
                        "usage" => out.usage = map.next_value::<OptUsage>()?.0,
                        _ => {
                            let _ = map.next_value::<serde::de::IgnoredAny>()?;
                        }
                    }
                }
                Ok(Some(out))
            }
            fn visit_bool<E: serde::de::Error>(self, _: bool) -> Result<Self::Value, E> {
                Ok(None)
            }
            fn visit_i64<E: serde::de::Error>(self, _: i64) -> Result<Self::Value, E> {
                Ok(None)
            }
            fn visit_u64<E: serde::de::Error>(self, _: u64) -> Result<Self::Value, E> {
                Ok(None)
            }
            fn visit_f64<E: serde::de::Error>(self, _: f64) -> Result<Self::Value, E> {
                Ok(None)
            }
            fn visit_str<E: serde::de::Error>(self, _: &str) -> Result<Self::Value, E> {
                Ok(None)
            }
            fn visit_none<E: serde::de::Error>(self) -> Result<Self::Value, E> {
                Ok(None)
            }
            fn visit_unit<E: serde::de::Error>(self) -> Result<Self::Value, E> {
                Ok(None)
            }
            fn visit_seq<A: serde::de::SeqAccess<'de>>(
                self,
                mut seq: A,
            ) -> Result<Self::Value, A::Error> {
                while seq.next_element::<serde::de::IgnoredAny>()?.is_some() {}
                Ok(None)
            }
        }
        d.deserialize_any(V).map(OptMessage)
    }
}

#[derive(Default)]
struct RawAssistantLine {
    kind: Option<String>,
    uuid: Option<String>,
    request_id: Option<String>,
    timestamp: Option<String>,
    message: Option<RawMessage>,
}

impl<'de> serde::Deserialize<'de> for RawAssistantLine {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        struct V;
        impl<'de> serde::de::Visitor<'de> for V {
            type Value = RawAssistantLine;
            fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                f.write_str("a JSON object")
            }
            fn visit_map<A: serde::de::MapAccess<'de>>(
                self,
                mut map: A,
            ) -> Result<Self::Value, A::Error> {
                let mut out = RawAssistantLine::default();
                while let Some(key) = map.next_key::<BorrowedKey<'de>>()? {
                    match key.0.as_ref() {
                        "type" => out.kind = map.next_value::<OptString>()?.0,
                        "uuid" => out.uuid = map.next_value::<OptString>()?.0,
                        "requestId" => out.request_id = map.next_value::<OptString>()?.0,
                        "timestamp" => out.timestamp = map.next_value::<OptString>()?.0,
                        "message" => out.message = map.next_value::<OptMessage>()?.0,
                        _ => {
                            let _ = map.next_value::<serde::de::IgnoredAny>()?;
                        }
                    }
                }
                Ok(out)
            }
        }
        d.deserialize_map(V)
    }
}

// ------------------------------------------------------------------ 解析

/// 解析一行转写。不是带用量的 assistant 记录就回 `None`。
///
/// 调用方应当先粗筛掉不含 `usage` 的行；本函数采用零 DOM 反序列化，
/// `message.content` 等大块正文与工具输出字段直接跳过，不分配 `serde_json::Value`。
pub fn parse_line(line: &str) -> Option<Entry> {
    let raw: RawAssistantLine = serde_json::from_str(line).ok()?;
    if raw.kind.as_deref()? != "assistant" {
        return None;
    }
    let m = raw.message?;
    let u = m.usage?;
    // `message.id` 没有时退回这一行自己的 `uuid`：那是每行唯一的，
    // 退回它等于「这一条不参与去重」，而不是把它悄悄丢掉。
    let id = m.id.or(raw.uuid)?;
    let req = raw.request_id.as_deref().unwrap_or("");
    let cache_write = u.cache_creation_input_tokens;
    // 两档缓存写（文件头）。1 小时档不许超过合计 —— 字段对不上时宁可少算这一档的差价，
    // 也不凭空造出一截不存在的写入。
    let cache_write_1h = u.ephemeral_1h.clamp(0, cache_write);
    let mut model = m.model.unwrap_or_else(|| "未知模型".to_string());
    // 标准档之外的速度档（比如 fast 模式）另有价，不能跟标准档混在一个桶里按标准价算。
    // 带着后缀，价目里认不出就老老实实进「没有官方价」。
    if let Some(speed) = u.speed.as_deref() {
        if !speed.is_empty() && speed != "standard" {
            model = format!("{model} ({speed})");
        }
    }
    Some(Entry {
        key: format!("{id}:{req}"),
        at: raw
            .timestamp
            .as_deref()
            .and_then(|s| chrono::DateTime::parse_from_rfc3339(s).ok())
            .map(|t| t.timestamp_millis())
            .unwrap_or(i64::MIN),
        model,
        input: u.input_tokens,
        output: u.output_tokens,
        cache_write,
        cache_write_1h,
        cache_read: u.cache_read_input_tokens,
        stop: m.stop_reason.as_deref().is_some_and(|s| !s.is_empty()),
        project: String::new(),
        session: String::new(),
    })
}

/// 缓存里保存的精简条目：`project` / `session` 挂在文件级，模型名跨文件共享 `Arc<str>`。
#[derive(Debug, Clone)]
struct CachedEntry {
    key: Box<str>,
    at: i64,
    model: Arc<str>,
    input: i64,
    output: i64,
    cache_write: i64,
    cache_write_1h: i64,
    cache_read: i64,
    stop: bool,
}

impl CachedEntry {
    fn is_empty(&self) -> bool {
        self.input == 0 && self.output == 0 && self.cache_write == 0 && self.cache_read == 0
    }

    fn completeness(&self) -> (bool, bool, i64, i64, std::cmp::Reverse<i64>) {
        (
            !self.is_empty(),
            self.stop,
            self.output,
            self.input + self.cache_write + self.cache_read,
            std::cmp::Reverse(self.at),
        )
    }

    fn from_entry(e: Entry, models: &mut StringInterner) -> Self {
        Self {
            key: e.key.into_boxed_str(),
            at: e.at,
            model: models.intern(&e.model),
            input: e.input,
            output: e.output,
            cache_write: e.cache_write,
            cache_write_1h: e.cache_write_1h,
            cache_read: e.cache_read,
            stop: e.stop,
        }
    }
}

/// 去重时比较「谁更完整」。见文件头：有用量 > 带 `stop_reason` > 输出大 > 读写大 > 时刻早。
fn completeness(e: &Entry) -> (bool, bool, i64, i64, std::cmp::Reverse<i64>) {
    (
        !e.is_empty(),
        e.stop,
        e.output,
        e.input + e.cache_write + e.cache_read,
        std::cmp::Reverse(e.at),
    )
}

/// 按 `key` 去重，同一个键留最完整的那一份。返回留下的与丢掉的条数。
///
/// 留下的顺序是「每个键第一次出现的位置」—— 结果不依赖谁后来把谁顶掉。
pub fn dedupe(entries: Vec<Entry>) -> (Vec<Entry>, i64) {
    let mut at: HashMap<String, usize> = HashMap::new();
    let mut kept: Vec<Entry> = Vec::new();
    let mut dropped = 0;
    for e in entries {
        match at.get(&e.key) {
            None => {
                at.insert(e.key.clone(), kept.len());
                kept.push(e);
            }
            Some(&i) => {
                dropped += 1;
                if completeness(&e) > completeness(&kept[i]) {
                    kept[i] = e;
                }
            }
        }
    }
    (kept, dropped)
}

/// 聚合成「日 × 模型」。返回桶与没有时刻、落不进任何一天的条数。
pub fn buckets_of(entries: &[Entry]) -> (Vec<TokenBucket>, i64) {
    use std::collections::BTreeMap;
    let mut map: BTreeMap<(String, String), TokenBucket> = BTreeMap::new();
    let mut undated = 0;
    for e in entries {
        let Some(day) = local_day(e.at) else {
            undated += 1;
            continue;
        };
        let b = map
            .entry((day.clone(), e.model.clone()))
            .or_insert_with(|| TokenBucket {
                day,
                model: e.model.clone(),
                input: 0,
                output: 0,
                cache_write: 0,
                cache_write_1h: 0,
                cache_read: 0,
                messages: 0,
            });
        b.input += e.input;
        b.output += e.output;
        b.cache_write += e.cache_write;
        b.cache_write_1h += e.cache_write_1h;
        b.cache_read += e.cache_read;
        b.messages += 1;
    }
    // BTreeMap 的键就是 (day, model)，迭代出来已经是那个顺序。
    (map.into_values().collect(), undated)
}

/// `since_ms` 之后的回复，按「日 × 小时 × 模型」聚合，按时间升序。
pub fn hourly_of(entries: &[Entry], since_ms: i64) -> Vec<TokenHourBucket> {
    use std::collections::BTreeMap;
    let mut map: BTreeMap<(String, u8, String), TokenHourBucket> = BTreeMap::new();
    for e in entries
        .iter()
        .filter(|e| e.at != i64::MIN && e.at >= since_ms)
    {
        let Some((day, hour, _)) = local_parts(e.at) else {
            continue;
        };
        let b = map
            .entry((day.clone(), hour, e.model.clone()))
            .or_insert_with(|| TokenHourBucket {
                day,
                hour,
                model: e.model.clone(),
                input: 0,
                output: 0,
                cache_write: 0,
                cache_write_1h: 0,
                cache_read: 0,
                messages: 0,
            });
        b.input += e.input;
        b.output += e.output;
        b.cache_write += e.cache_write;
        b.cache_write_1h += e.cache_write_1h;
        b.cache_read += e.cache_read;
        b.messages += 1;
    }
    map.into_values().collect()
}

/// 最近的 `cap` 条回复，新的在前。没有时刻的不列 —— 排不进时间线。
pub fn recent_of(entries: &[Entry], cap: usize) -> Vec<TokenRequest> {
    let mut dated: Vec<&Entry> = entries.iter().filter(|e| e.at != i64::MIN).collect();
    dated.sort_by_key(|e| std::cmp::Reverse(e.at));
    dated
        .into_iter()
        .take(cap)
        .filter_map(|e| {
            let (day, _, time) = local_parts(e.at)?;
            Some(TokenRequest {
                day,
                time,
                model: e.model.clone(),
                input: e.input,
                output: e.output,
                cache_write: e.cache_write,
                cache_write_1h: e.cache_write_1h,
                cache_read: e.cache_read,
                project: e.project.clone(),
                session: e.session.chars().take(8).collect(),
            })
        })
        .collect()
}

/// 毫秒 → 本地日期 `YYYY-MM-DD`。没有时刻的回 `None`。
fn local_day(ms: i64) -> Option<String> {
    local_parts(ms).map(|(day, _, _)| day)
}

/// 毫秒 → 本地（日期、小时、`HH:MM:SS`）。
fn local_parts(ms: i64) -> Option<(String, u8, String)> {
    if ms == i64::MIN {
        return None;
    }
    use chrono::{TimeZone, Timelike};
    match chrono::Local.timestamp_millis_opt(ms) {
        chrono::LocalResult::Single(t) => Some((
            t.format("%Y-%m-%d").to_string(),
            t.hour() as u8,
            t.format("%H:%M:%S").to_string(),
        )),
        _ => None,
    }
}

// ------------------------------------------------------------------ 内存缓存与增量读取

#[derive(Debug, Clone)]
struct CachedTranscript {
    stamp: FileStamp,
    committed_offset: u64,
    anchor: PrefixAnchor,
    project: Arc<str>,
    session: Arc<str>,
    /// `0..committed_offset` 范围内文件内已去重的条目（保持首次出现顺序）。
    committed_entries: Vec<CachedEntry>,
    /// `0..committed_offset` 范围内文件内去重丢掉的条数。
    committed_intra_dups: i64,
    /// `0..committed_offset` 的第 ③ 级 `ownerAccountUuid` 扫描结果：
    /// `None` = 尚未扫描；`Some(None)` = 已扫、文件里没有；`Some(Some(uuid))` = 已找到。
    committed_owner: Option<Option<Arc<str>>>,
    /// 末尾无 `\n` 残行解析出的条目（0 或 1 条）。下次文件变长时会从 `committed_offset` 重读取代。
    tail_entries: Vec<CachedEntry>,
    /// 末尾无 `\n` 残行解析出的 `ownerAccountUuid`。
    tail_owner: Option<Arc<str>>,
}

impl CachedTranscript {
    fn legacy_owner(&self) -> Option<&str> {
        self.committed_owner
            .as_ref()
            .and_then(|o| o.as_deref())
            .or(self.tail_owner.as_deref())
    }
}

/// Claude 转写文件的进程内缓存。
///
/// 按「路径 + 长度 + 修改时间」复用已解析条目；变长且锚点核对通过的文件仅从上次
/// 已提交偏移增量续读；已删除的文件和目录在扫描结束时移出缓存。
#[derive(Debug, Default)]
pub struct TranscriptCache {
    files: HashMap<PathBuf, CachedTranscript>,
    root_files: HashMap<PathBuf, HashSet<PathBuf>>,
    models: StringInterner,
    projects: StringInterner,
    owners: StringInterner,
}

fn global_transcript_cache() -> &'static Mutex<TranscriptCache> {
    static CACHE: OnceLock<Mutex<TranscriptCache>> = OnceLock::new();
    CACHE.get_or_init(|| Mutex::new(TranscriptCache::default()))
}

struct ParsedSegment {
    committed_entries: Vec<CachedEntry>,
    committed_intra_dups: i64,
    committed_offset: u64,
    committed_owner: Option<Arc<str>>,
    tail_entries: Vec<CachedEntry>,
    tail_owner: Option<Arc<str>>,
    end_pos: u64,
    bytes_read: u64,
    io_error: bool,
}

/// 文件内去重，保持首次出现顺序并留最完整的那一份。
fn dedupe_cached_in_place(
    existing: &mut Vec<CachedEntry>,
    existing_dups: &mut i64,
    incoming: Vec<CachedEntry>,
) {
    if incoming.is_empty() {
        return;
    }
    let mut index: HashMap<Box<str>, usize> =
        HashMap::with_capacity(existing.len() + incoming.len());
    for (i, e) in existing.iter().enumerate() {
        index.insert(e.key.clone(), i);
    }
    for e in incoming {
        match index.get(&e.key) {
            None => {
                index.insert(e.key.clone(), existing.len());
                existing.push(e);
            }
            Some(&i) => {
                *existing_dups += 1;
                if e.completeness() > existing[i].completeness() {
                    existing[i] = e;
                }
            }
        }
    }
}

/// 从 `file` 当前指针位置（`start_offset`）按字节逐行读到 EOF。
///
/// 复用调用方的 `line_buf`；先在字节里粗筛标记，命中才做 UTF-8 校验和零 DOM JSON 解析。
/// 错误处理保持原样：编码坏的行跳过，其他读错误停读这个文件（前面读到的照样算）。
fn read_segment(
    file: std::fs::File,
    start_offset: u64,
    anchor: &mut PrefixAnchor,
    find_owner: bool,
    models: &mut StringInterner,
    owners: &mut StringInterner,
    line_buf: &mut Vec<u8>,
) -> (std::fs::File, ParsedSegment) {
    let mut reader = BufReader::with_capacity(64 * 1024, CountingReader::new(file));
    let mut committed_entries = Vec::new();
    let mut committed_intra_dups = 0_i64;
    let mut committed_index: HashMap<Box<str>, usize> = HashMap::new();
    let mut committed_offset = start_offset;
    let mut committed_owner: Option<Arc<str>> = None;
    let mut tail_entries = Vec::new();
    let mut tail_owner: Option<Arc<str>> = None;
    let mut end_pos = start_offset;
    let mut io_error = false;

    loop {
        line_buf.clear();
        let n = match reader.read_until(b'\n', line_buf) {
            Ok(0) => break,
            Ok(n) => n,
            Err(_) => {
                // ⛔ 非编码读错误（磁盘 / 网络盘出错）立即停读，不在 spawn_blocking 里空转；
                // 前面读到的照样算，但调用方不把半截结果写进缓存。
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
        let want_usage = USAGE_NEEDLE.is_in(trimmed) && ASSISTANT_NEEDLE.is_in(trimmed);
        let want_owner = find_owner && committed_owner.is_none() && OWNER_NEEDLE.is_in(trimmed);

        if want_usage || want_owner {
            // 编码坏了的行跳过，不废掉整个文件（同原来 BufReader::lines 对 InvalidData 的处理）。
            if let Ok(line_str) = std::str::from_utf8(trimmed) {
                if want_usage {
                    if let Some(entry) = parse_line(line_str) {
                        let cached = CachedEntry::from_entry(entry, models);
                        if is_complete {
                            match committed_index.get(&cached.key) {
                                None => {
                                    committed_index
                                        .insert(cached.key.clone(), committed_entries.len());
                                    committed_entries.push(cached);
                                }
                                Some(&i) => {
                                    committed_intra_dups += 1;
                                    if cached.completeness() > committed_entries[i].completeness() {
                                        committed_entries[i] = cached;
                                    }
                                }
                            }
                        } else {
                            tail_entries.push(cached);
                        }
                    }
                }
                if want_owner {
                    if let Some(uuid) = parse_owner_marker(line_str) {
                        let arc = owners.intern(&uuid);
                        if is_complete {
                            committed_owner = Some(arc);
                        } else {
                            tail_owner = Some(arc);
                        }
                    }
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
        ParsedSegment {
            committed_entries,
            committed_intra_dups,
            committed_offset,
            committed_owner,
            tail_entries,
            tail_owner,
            end_pos,
            bytes_read,
            io_error,
        },
    )
}

enum RefreshOutcome {
    /// 已在 `TranscriptCache::files` 中就绪（缓存命中、增量续读或整份重读并入缓存）。
    Cached,
    /// 本次读取成功，但因为读到一半遇到 I/O 错误、缺少 mtime 或读期间文件截短，不落入缓存。
    Ephemeral(CachedTranscript),
}

impl TranscriptCache {
    pub fn new() -> Self {
        Self::default()
    }

    /// 刷新单份转写文件（缓存命中 / 增量续读 / 整份重读）。
    fn refresh_file(
        &mut self,
        t: &Transcript,
        stamp: Option<FileStamp>,
        need_owner: bool,
        stats: &mut ScanStats,
        line_buf: &mut Vec<u8>,
        on_disk_open: Option<&dyn Fn(&Path)>,
    ) -> std::io::Result<RefreshOutcome> {
        let project = self.projects.intern(&t.project);
        let session: Arc<str> = Arc::from(t.session_id.as_str());

        if let Some(stamp) = stamp {
            // 1. 完全命中：长度与修改时间都没变，且若需要第 ③ 级归属时已经扫过。
            if let Some(existing) = self.files.get(&t.path) {
                if existing.stamp == stamp && (!need_owner || existing.committed_owner.is_some()) {
                    stats.files_cache_hit += 1;
                    return Ok(RefreshOutcome::Cached);
                }
            }

            // 2. 尝试增量续读：文件严格变长、已有已提交偏移，且不需要回补前段的第 ③ 级归属。
            let can_try_tail = self.files.get(&t.path).is_some_and(|existing| {
                stamp.len > existing.stamp.len
                    && existing.committed_offset > 0
                    && (!need_owner || existing.committed_owner.is_some())
            });

            if can_try_tail {
                let mut existing = self.files.remove(&t.path).expect("checked above");
                if let Some(hook) = on_disk_open {
                    hook(&t.path);
                }
                let mut file = std::fs::File::open(&t.path)?;
                let mut anchor_bytes = 0_u64;
                let anchor_ok = existing.anchor.verify_and_seek(
                    &mut file,
                    existing.committed_offset,
                    &mut anchor_bytes,
                )?;
                stats.bytes_read += anchor_bytes;

                if anchor_ok {
                    // 只要之前扫过且还没找到 owner（`Some(None)`），续读时就顺带继续检查，
                    // 保证 `committed_owner` 始终覆盖整个 `0..committed_offset`。
                    let scan_owner_tail = existing.committed_owner == Some(None);
                    let already_has_owner = existing
                        .committed_owner
                        .as_ref()
                        .is_some_and(|o| o.is_some());
                    let start_offset = existing.committed_offset;
                    let (file, seg) = read_segment(
                        file,
                        start_offset,
                        &mut existing.anchor,
                        scan_owner_tail && !already_has_owner,
                        &mut self.models,
                        &mut self.owners,
                        line_buf,
                    );
                    stats.bytes_read += seg.bytes_read;
                    stats.files_tail_read += 1;

                    dedupe_cached_in_place(
                        &mut existing.committed_entries,
                        &mut existing.committed_intra_dups,
                        seg.committed_entries,
                    );
                    existing.committed_offset = seg.committed_offset;
                    if scan_owner_tail && seg.committed_owner.is_some() {
                        existing.committed_owner = Some(seg.committed_owner);
                    }
                    existing.tail_entries = seg.tail_entries;
                    existing.tail_owner = seg.tail_owner;
                    existing.project = project;
                    existing.session = session;

                    if seg.io_error {
                        return Ok(RefreshOutcome::Ephemeral(existing));
                    }

                    let meta_after = file
                        .metadata()
                        .ok()
                        .and_then(|m| FileStamp::from_metadata(&m));
                    match meta_after {
                        Some(after) if after.len == seg.end_pos => {
                            existing.stamp = after;
                            self.files.insert(t.path.clone(), existing);
                            return Ok(RefreshOutcome::Cached);
                        }
                        Some(after) if after.len > seg.end_pos => {
                            // 读到 EOF 之后文件又继续追加了：记下实际读完的偏移长度，下次只续读多出来的那截。
                            existing.stamp = FileStamp {
                                len: seg.end_pos,
                                modified: stamp.modified,
                            };
                            self.files.insert(t.path.clone(), existing);
                            return Ok(RefreshOutcome::Cached);
                        }
                        _ => {
                            // 读的过程中文件被截短了：不要缓存这一份，直接退回返回本次结果或下次整份重读。
                            return Ok(RefreshOutcome::Ephemeral(existing));
                        }
                    }
                } else {
                    // 锚点核对失败（偏移之前的内容被改写）：回到 0 整份重读。
                    file.seek(SeekFrom::Start(0))?;
                    return self.full_read_open_file(
                        file,
                        &t.path,
                        Some(stamp),
                        project,
                        session,
                        need_owner,
                        stats,
                        line_buf,
                    );
                }
            }
        } else {
            self.files.remove(&t.path);
        }

        // 3. 整份重读（冷启动、文件变短、同长改写、首次无 `\n`、或需要回补第 ③ 级归属）。
        self.files.remove(&t.path);
        if let Some(hook) = on_disk_open {
            hook(&t.path);
        }
        let file = std::fs::File::open(&t.path)?;
        self.full_read_open_file(
            file, &t.path, stamp, project, session, need_owner, stats, line_buf,
        )
    }

    #[allow(clippy::too_many_arguments)]
    fn full_read_open_file(
        &mut self,
        file: std::fs::File,
        path: &Path,
        stamp_before: Option<FileStamp>,
        project: Arc<str>,
        session: Arc<str>,
        need_owner: bool,
        stats: &mut ScanStats,
        line_buf: &mut Vec<u8>,
    ) -> std::io::Result<RefreshOutcome> {
        let mut anchor = PrefixAnchor::default();
        let (file, seg) = read_segment(
            file,
            0,
            &mut anchor,
            need_owner,
            &mut self.models,
            &mut self.owners,
            line_buf,
        );
        stats.bytes_read += seg.bytes_read;
        stats.files_full_read += 1;

        let committed_owner = if need_owner {
            Some(seg.committed_owner)
        } else {
            None
        };
        let fallback_stamp = stamp_before.unwrap_or(FileStamp {
            len: seg.end_pos,
            modified: std::time::UNIX_EPOCH,
        });
        let mut entry = CachedTranscript {
            stamp: fallback_stamp,
            committed_offset: seg.committed_offset,
            anchor,
            project,
            session,
            committed_entries: seg.committed_entries,
            committed_intra_dups: seg.committed_intra_dups,
            committed_owner,
            tail_entries: seg.tail_entries,
            tail_owner: seg.tail_owner,
        };

        if seg.io_error {
            return Ok(RefreshOutcome::Ephemeral(entry));
        }
        let Some(before) = stamp_before else {
            return Ok(RefreshOutcome::Ephemeral(entry));
        };
        let meta_after = file
            .metadata()
            .ok()
            .and_then(|m| FileStamp::from_metadata(&m));
        match meta_after {
            Some(after) if after.len == seg.end_pos => {
                entry.stamp = after;
                self.files.insert(path.to_path_buf(), entry);
                Ok(RefreshOutcome::Cached)
            }
            Some(after) if after.len > seg.end_pos => {
                entry.stamp = FileStamp {
                    len: seg.end_pos,
                    modified: before.modified,
                };
                self.files.insert(path.to_path_buf(), entry);
                Ok(RefreshOutcome::Cached)
            }
            _ => Ok(RefreshOutcome::Ephemeral(entry)),
        }
    }

    fn prune_root(&mut self, root: PathBuf, seen: HashSet<PathBuf>) {
        if let Some(old) = self.root_files.insert(root.clone(), seen) {
            let current = &self.root_files[&root];
            for removed in old.difference(current) {
                self.files.remove(removed);
            }
        }
    }

    fn prune_missing_roots(&mut self, scanned_roots: &HashSet<PathBuf>) {
        let stale: Vec<PathBuf> = self
            .root_files
            .keys()
            .filter(|r| !scanned_roots.contains(*r) && !r.is_dir())
            .cloned()
            .collect();
        for root in stale {
            if let Some(old) = self.root_files.remove(&root) {
                for p in old {
                    self.files.remove(&p);
                }
            }
        }
    }

    /// 供 `owner_of` 直接查单份转写的第 ③ 级旧标记（与 `scan_all_slots` 共用同一份缓存）。
    fn legacy_owner_of(&mut self, t: &Transcript) -> Option<String> {
        let stamp = FileStamp::from_path(&t.path);
        let mut stats = ScanStats::default();
        let mut line_buf = Vec::with_capacity(64 * 1024);
        match self.refresh_file(t, stamp, true, &mut stats, &mut line_buf, None) {
            Ok(RefreshOutcome::Cached) => self
                .files
                .get(&t.path)
                .and_then(|c| c.legacy_owner().map(str::to_string)),
            Ok(RefreshOutcome::Ephemeral(c)) => c.legacy_owner().map(str::to_string),
            Err(_) => None,
        }
    }

    /// 使用本缓存执行全体槽位扫描，同时返回本次 I/O 统计（单测与只读基准用）。
    pub fn scan_all_slots(
        &mut self,
        slots: &[SlotRef],
        default_dir: Option<&Path>,
        index: &OwnerIndex,
    ) -> (AllSlotsUsage, ScanStats) {
        self.scan_all_slots_hooked(slots, default_dir, index, None)
    }

    fn scan_all_slots_hooked(
        &mut self,
        slots: &[SlotRef],
        default_dir: Option<&Path>,
        index: &OwnerIndex,
        on_disk_open: Option<&dyn Fn(&Path)>,
    ) -> (AllSlotsUsage, ScanStats) {
        let mut stats = ScanStats::default();
        let mut line_buf = Vec::with_capacity(64 * 1024);
        let mut scanned_roots: HashSet<PathBuf> = HashSet::new();
        let mut ephemeral: HashMap<PathBuf, CachedTranscript> = HashMap::new();

        // Phase 1：刷新所有涉及文件的缓存，记录读取成功/失败计数与归属。
        let mut slot_paths: Vec<Vec<PathBuf>> = vec![Vec::new(); slots.len()];
        let mut files_read = vec![0_i64; slots.len()];
        let mut files_failed = vec![0_i64; slots.len()];

        for (i, s) in slots.iter().enumerate() {
            let root = s.dir.join("projects");
            scanned_roots.insert(root.clone());
            let mut seen = HashSet::new();
            for (t, stamp) in scan_transcripts(&root) {
                seen.insert(t.path.clone());
                match self.refresh_file(&t, stamp, false, &mut stats, &mut line_buf, on_disk_open) {
                    Ok(RefreshOutcome::Cached) => {
                        files_read[i] += 1;
                        slot_paths[i].push(t.path);
                    }
                    Ok(RefreshOutcome::Ephemeral(c)) => {
                        files_read[i] += 1;
                        ephemeral.insert(t.path.clone(), c);
                        slot_paths[i].push(t.path);
                    }
                    Err(_) => files_failed[i] += 1,
                }
            }
            self.prune_root(root, seen);
        }

        // 默认目录里的文件：前两级不碰文件，只有落空时在同一次扫描里顺带找第 ③ 级标记。
        let mut shared_items: Vec<(PathBuf, Option<String>)> = Vec::new();
        let mut shared_read = 0_i64;
        let mut shared_failed = 0_i64;
        if let Some(home) = default_dir {
            let root = home.join("projects");
            scanned_roots.insert(root.clone());
            let mut seen = HashSet::new();
            for (t, stamp) in scan_transcripts(&root) {
                seen.insert(t.path.clone());
                let tier12 = index
                    .owner_of_session(&t.session_id)
                    .map(str::to_string)
                    .or_else(|| owner_from_project_name(&t.project));
                let need_owner = tier12.is_none();
                match self.refresh_file(
                    &t,
                    stamp,
                    need_owner,
                    &mut stats,
                    &mut line_buf,
                    on_disk_open,
                ) {
                    Ok(RefreshOutcome::Cached) => {
                        shared_read += 1;
                        let owner = tier12.or_else(|| {
                            self.files
                                .get(&t.path)
                                .and_then(|c| c.legacy_owner().map(str::to_string))
                        });
                        shared_items.push((t.path, owner));
                    }
                    Ok(RefreshOutcome::Ephemeral(c)) => {
                        shared_read += 1;
                        let owner = tier12.or_else(|| c.legacy_owner().map(str::to_string));
                        ephemeral.insert(t.path.clone(), c);
                        shared_items.push((t.path, owner));
                    }
                    Err(_) => shared_failed += 1,
                }
            }
            self.prune_root(root, seen);
        }

        self.prune_missing_roots(&scanned_roots);

        // Phase 2：只读借用缓存条目，零拷贝完成去重与聚合。
        let lookup = |path: &Path| -> Option<&CachedTranscript> {
            ephemeral.get(path).or_else(|| self.files.get(path))
        };

        let mut own: Vec<Vec<EntryRef<'_>>> = vec![Vec::new(); slots.len()];
        let mut own_intra_dups = vec![0_i64; slots.len()];
        for (i, paths) in slot_paths.iter().enumerate() {
            for p in paths {
                if let Some(c) = lookup(p) {
                    push_cached_refs(c, &mut own[i], &mut own_intra_dups[i]);
                }
            }
        }

        let mut stray: Vec<EntryRef<'_>> = Vec::new();
        let mut stray_intra_dups = 0_i64;
        let mut other: Vec<EntryRef<'_>> = Vec::new();
        let mut other_intra_dups = 0_i64;
        for (p, owner) in &shared_items {
            let Some(c) = lookup(p) else { continue };
            match owner {
                Some(o) => match slots.iter().position(|s| {
                    s.account_uuid
                        .as_deref()
                        .is_some_and(|me| me.eq_ignore_ascii_case(o))
                }) {
                    // 归得上面板里的某个槽位。
                    Some(i) => push_cached_refs(c, &mut own[i], &mut own_intra_dups[i]),
                    // 归到别的账户去了 —— 跟这些槽位都无关。
                    None => push_cached_refs(c, &mut other, &mut other_intra_dups),
                },
                // 三级都归不出：既不能算给谁，也不能当它不存在。
                None => push_cached_refs(c, &mut stray, &mut stray_intra_dups),
            }
        }

        let mut day_cache = LocalDayCache::default();
        let unattributed = settled_buckets_refs(stray, &mut day_cache);
        let other_accounts = settled_buckets_refs(other, &mut day_cache);
        let since = chrono::Local::now().timestamp_millis() - HOURLY_WINDOW_MS;

        let slots_out = slots
            .iter()
            .zip(own)
            .enumerate()
            .map(|(i, (s, entries))| {
                let (kept, cross_dups) = dedupe_refs(entries);
                let duplicates = own_intra_dups[i] + cross_dups;
                let (kept, empty): (Vec<EntryRef<'_>>, Vec<EntryRef<'_>>) =
                    kept.into_iter().partition(|e| !e.entry.is_empty());
                let (buckets, undated) = buckets_of_refs(&kept, &mut day_cache);
                let sessions = kept.iter().map(|e| e.session).collect::<HashSet<_>>().len() as i64;
                let usage = TokenUsage {
                    buckets,
                    sessions,
                    files_read: files_read[i] + shared_read,
                    files_failed: files_failed[i] + shared_failed,
                    duplicates,
                    undated,
                    unattributed: unattributed.clone(),
                    empty_replies: empty.len() as i64,
                    empty_days: empty_days_of_refs(&empty, &mut day_cache),
                    hourly: hourly_of_refs(&kept, since),
                    recent: recent_of_refs(&kept, RECENT_CAP),
                };
                (s.label.clone(), usage)
            })
            .collect();

        (
            AllSlotsUsage {
                slots: slots_out,
                other_accounts,
            },
            stats,
        )
    }

    /// 缓存中的文件数。
    pub fn cached_file_count(&self) -> usize {
        self.files.len()
    }

    /// 缓存中的唯一回复条目总数。
    pub fn cached_entry_count(&self) -> usize {
        self.files
            .values()
            .map(|c| c.committed_entries.len() + c.tail_entries.len())
            .sum()
    }

    /// 估算本缓存常驻内存占用（字节，含结构体、去重键堆内存与路径，供基准和文档核对）。
    pub fn approximate_memory_bytes(&self) -> usize {
        let mut bytes = std::mem::size_of::<Self>();
        bytes += self.files.capacity()
            * (std::mem::size_of::<PathBuf>() + std::mem::size_of::<CachedTranscript>());
        for (path, c) in &self.files {
            bytes += path.as_os_str().len();
            bytes += c.anchor.head.capacity() + c.anchor.tail.capacity();
            bytes += c.session.len() + 16;
            bytes += (c.committed_entries.capacity() + c.tail_entries.capacity())
                * std::mem::size_of::<CachedEntry>();
            for e in c.committed_entries.iter().chain(&c.tail_entries) {
                bytes += e.key.len();
            }
        }
        bytes += (self.models.len() + self.projects.len() + self.owners.len()) * 64;
        bytes
    }
}

#[derive(Clone, Copy)]
struct EntryRef<'a> {
    entry: &'a CachedEntry,
    project: &'a str,
    session: &'a str,
}

fn push_cached_refs<'a>(
    c: &'a CachedTranscript,
    out: &mut Vec<EntryRef<'a>>,
    intra_dups: &mut i64,
) {
    *intra_dups += c.committed_intra_dups;
    let project = c.project.as_ref();
    let session = c.session.as_ref();
    out.reserve(c.committed_entries.len() + c.tail_entries.len());
    for entry in &c.committed_entries {
        out.push(EntryRef {
            entry,
            project,
            session,
        });
    }
    for entry in &c.tail_entries {
        out.push(EntryRef {
            entry,
            project,
            session,
        });
    }
}

fn dedupe_refs<'a>(entries: Vec<EntryRef<'a>>) -> (Vec<EntryRef<'a>>, i64) {
    let mut at: HashMap<&'a str, usize> = HashMap::with_capacity(entries.len());
    let mut kept: Vec<EntryRef<'a>> = Vec::with_capacity(entries.len());
    let mut dropped = 0_i64;
    for e in entries {
        match at.get(e.entry.key.as_ref()) {
            None => {
                at.insert(e.entry.key.as_ref(), kept.len());
                kept.push(e);
            }
            Some(&i) => {
                dropped += 1;
                if e.entry.completeness() > kept[i].entry.completeness() {
                    kept[i] = e;
                }
            }
        }
    }
    (kept, dropped)
}

type Ymd = (i32, u8, u8);

/// 单次聚合用的本地日期区间缓存：把 9 万次 `chrono::Local` 时区换算和字符串格式化
/// 压到每个日历日最多核实一次，且对夏令时切换日自动退回逐条精确换算。
#[derive(Default)]
struct LocalDayCache {
    spans: Vec<(i64, i64, Ymd)>,
    last: Option<(i64, i64, Ymd)>,
}

impl LocalDayCache {
    fn day_of(&mut self, ms: i64) -> Option<Ymd> {
        if ms == i64::MIN {
            return None;
        }
        if let Some((start, end, ymd)) = self.last {
            if ms >= start && ms < end {
                return Some(ymd);
            }
        }
        let idx = self.spans.partition_point(|&(start, _, _)| start <= ms);
        if idx > 0 {
            let span @ (start, end, ymd) = self.spans[idx - 1];
            if ms >= start && ms < end {
                self.last = Some(span);
                return Some(ymd);
            }
        }
        use chrono::{Datelike, TimeZone};
        let chrono::LocalResult::Single(dt) = chrono::Local.timestamp_millis_opt(ms) else {
            return None;
        };
        let date = dt.date_naive();
        let ymd = (date.year(), date.month() as u8, date.day() as u8);
        let offset_ms = i64::from(dt.offset().local_minus_utc()) * 1000;
        if let Some(local_ms) = ms.checked_add(offset_ms) {
            let local_start = local_ms.div_euclid(86_400_000).checked_mul(86_400_000);
            if let Some(start_ms) = local_start.and_then(|s| s.checked_sub(offset_ms)) {
                if let Some(end_ms) = start_ms.checked_add(86_400_000) {
                    let ok_start = matches!(
                        chrono::Local.timestamp_millis_opt(start_ms),
                        chrono::LocalResult::Single(s)
                            if s.date_naive() == date && s.offset() == dt.offset()
                    );
                    let ok_end = matches!(
                        chrono::Local.timestamp_millis_opt(end_ms - 1),
                        chrono::LocalResult::Single(e)
                            if e.date_naive() == date && e.offset() == dt.offset()
                    );
                    if ok_start && ok_end {
                        let span = (start_ms, end_ms, ymd);
                        self.spans.insert(idx, span);
                        self.last = Some(span);
                    }
                }
            }
        }
        Some(ymd)
    }
}

fn fmt_ymd((y, m, d): Ymd) -> String {
    format!("{y:04}-{m:02}-{d:02}")
}

fn buckets_of_refs<'a>(
    entries: &[EntryRef<'a>],
    day_cache: &mut LocalDayCache,
) -> (Vec<TokenBucket>, i64) {
    let mut map: HashMap<(Ymd, &'a str), TokenBucket> = HashMap::new();
    let mut undated = 0;
    for r in entries {
        let e = r.entry;
        let Some(ymd) = day_cache.day_of(e.at) else {
            undated += 1;
            continue;
        };
        let b = map
            .entry((ymd, e.model.as_ref()))
            .or_insert_with(|| TokenBucket {
                day: fmt_ymd(ymd),
                model: e.model.to_string(),
                input: 0,
                output: 0,
                cache_write: 0,
                cache_write_1h: 0,
                cache_read: 0,
                messages: 0,
            });
        b.input += e.input;
        b.output += e.output;
        b.cache_write += e.cache_write;
        b.cache_write_1h += e.cache_write_1h;
        b.cache_read += e.cache_read;
        b.messages += 1;
    }
    let mut out: Vec<TokenBucket> = map.into_values().collect();
    out.sort_by(|a, b| a.day.cmp(&b.day).then_with(|| a.model.cmp(&b.model)));
    (out, undated)
}

fn hourly_of_refs(entries: &[EntryRef<'_>], since_ms: i64) -> Vec<TokenHourBucket> {
    use std::collections::BTreeMap;
    let mut map: BTreeMap<(String, u8, String), TokenHourBucket> = BTreeMap::new();
    for r in entries
        .iter()
        .filter(|r| r.entry.at != i64::MIN && r.entry.at >= since_ms)
    {
        let e = r.entry;
        let Some((day, hour, _)) = local_parts(e.at) else {
            continue;
        };
        let b = map
            .entry((day.clone(), hour, e.model.to_string()))
            .or_insert_with(|| TokenHourBucket {
                day,
                hour,
                model: e.model.to_string(),
                input: 0,
                output: 0,
                cache_write: 0,
                cache_write_1h: 0,
                cache_read: 0,
                messages: 0,
            });
        b.input += e.input;
        b.output += e.output;
        b.cache_write += e.cache_write;
        b.cache_write_1h += e.cache_write_1h;
        b.cache_read += e.cache_read;
        b.messages += 1;
    }
    map.into_values().collect()
}

fn empty_days_of_refs(empty: &[EntryRef<'_>], day_cache: &mut LocalDayCache) -> Vec<TokenEmptyDay> {
    let mut map: HashMap<Ymd, i64> = HashMap::new();
    for r in empty {
        if let Some(ymd) = day_cache.day_of(r.entry.at) {
            *map.entry(ymd).or_default() += 1;
        }
    }
    let mut out: Vec<TokenEmptyDay> = map
        .into_iter()
        .map(|(ymd, replies)| TokenEmptyDay {
            day: fmt_ymd(ymd),
            replies,
        })
        .collect();
    out.sort_by(|a, b| a.day.cmp(&b.day));
    out
}

fn recent_of_refs(entries: &[EntryRef<'_>], cap: usize) -> Vec<TokenRequest> {
    if cap == 0 {
        return Vec::new();
    }
    let mut dated: Vec<(usize, &EntryRef<'_>)> = entries
        .iter()
        .enumerate()
        .filter(|(_, r)| r.entry.at != i64::MIN)
        .collect();
    let cmp = |a: &(usize, &EntryRef<'_>), b: &(usize, &EntryRef<'_>)| {
        b.1.entry.at.cmp(&a.1.entry.at).then_with(|| a.0.cmp(&b.0))
    };
    if dated.len() > cap {
        dated.select_nth_unstable_by(cap, cmp);
        dated.truncate(cap);
    }
    dated.sort_by(cmp);
    dated
        .into_iter()
        .filter_map(|(_, r)| {
            let e = r.entry;
            let (day, _, time) = local_parts(e.at)?;
            Some(TokenRequest {
                day,
                time,
                model: e.model.to_string(),
                input: e.input,
                output: e.output,
                cache_write: e.cache_write,
                cache_write_1h: e.cache_write_1h,
                cache_read: e.cache_read,
                project: r.project.to_string(),
                session: r.session.chars().take(8).collect(),
            })
        })
        .collect()
}

fn settled_buckets_refs(
    entries: Vec<EntryRef<'_>>,
    day_cache: &mut LocalDayCache,
) -> Vec<TokenBucket> {
    let (kept, _) = dedupe_refs(entries);
    let kept: Vec<EntryRef<'_>> = kept.into_iter().filter(|r| !r.entry.is_empty()).collect();
    buckets_of_refs(&kept, day_cache).0
}

// ------------------------------------------------------------------ 入口

/// 数一个槽位用掉的 token。
///
/// 槽位目录不存在、没有 `projects\`、一个转写都没有，都回一份全零的报告
/// 而不是错误 —— 「这个槽位还没跑过会话」是正常状态，不是故障。
pub fn for_slot(slot_dir: &Path) -> TokenUsage {
    for_slot_and_default(slot_dir, None, None, &OwnerIndex::empty())
}

/// 数一个槽位用掉的 token，可选地把默认目录里归得上的那部分也算进来。
///
/// `default_dir` 是 `~\.claude`，`account_uuid` 是这个槽位的
/// `oauthAccount.accountUuid`，`index` 是桌面端留下的会话归属索引。
/// 没有 uuid 就归不了属 —— 那时候默认目录里归得出主的一个字都不算给它，
/// 否则就是把别人的量算到这个账户头上。
///
/// 槽位目录不存在、没有 `projects\`、一个转写都没有，都回一份全零的报告
/// 而不是错误 —— 「这个槽位还没跑过会话」是正常状态，不是故障。
pub fn for_slot_and_default(
    slot_dir: &Path,
    default_dir: Option<&Path>,
    account_uuid: Option<&str>,
    index: &OwnerIndex,
) -> TokenUsage {
    let slot = SlotRef {
        label: String::new(),
        dir: slot_dir.to_path_buf(),
        account_uuid: account_uuid.map(str::to_string),
    };
    scan_all_slots(std::slice::from_ref(&slot), default_dir, index)
        .slots
        .pop()
        .map(|(_, u)| u)
        .unwrap_or_default()
}

/// [`scan_all_slots`] 的一个槽位。
#[derive(Debug, Clone)]
pub struct SlotRef {
    /// 原样带回结果里，方便调用方对上号。
    pub label: String,
    /// 槽位目录（不是 `claude-profile` 联结点）。
    pub dir: PathBuf,
    /// 槽位的 `oauthAccount.accountUuid`。没有就认领不了默认目录里的任何东西。
    pub account_uuid: Option<String>,
}

/// 所有槽位一起数的结果。
#[derive(Debug, Clone, Default, PartialEq)]
pub struct AllSlotsUsage {
    /// 按传进来的顺序，一个槽位一份；每份的 `unattributed` 都是同一份。
    pub slots: Vec<(String, TokenUsage)>,
    /// 默认目录里归得出主、但那个账户**不是面板里任何一个槽位**的用量。
    /// 不并进任何一行，也不算「未归属」—— 它有主，只是主不在这里。
    pub other_accounts: Vec<TokenBucket>,
}

/// 把默认目录分给所有槽位：默认目录只扫一遍、每份转写只判一次归属。
///
/// 走进程内互斥缓存：并发进来的第二次调用等第一次扫完直接复用缓存，绝不拿 `operations::exclusive()`。
/// 每个槽位的结果跟单独调 [`for_slot_and_default`] 一样（那个函数就是它的特例）：
/// 自己目录里的全算、默认目录里归到自己的算、归不出的进 `unattributed`。
pub fn scan_all_slots(
    slots: &[SlotRef],
    default_dir: Option<&Path>,
    index: &OwnerIndex,
) -> AllSlotsUsage {
    let mut cache = global_transcript_cache()
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    cache.scan_all_slots(slots, default_dir, index).0
}

/// 这份转写属于哪个账户 —— 文件头那三级判定，按代价从低到高。
///
/// 前两级不打开文件；第 ③ 级走进程内转写缓存（包括缓存「没有标记」），只在前两级都落空时做。
/// ⛔ 第 ③ 级读的是 `bridge-session` 行上的 `ownerAccountUuid`，**不是 assistant 行**
/// —— assistant 行上没有这个字段（实测 13,143 条，零命中）。
/// 一个文件只会有一个 owner（实测 60 个文件里没有例外），所以读到第一个就停。
pub fn owner_of(t: &Transcript, index: &OwnerIndex) -> Option<String> {
    if let Some(o) = index.owner_of_session(&t.session_id) {
        return Some(o.to_string());
    }
    if let Some(o) = owner_from_project_name(&t.project) {
        return Some(o);
    }
    let mut cache = global_transcript_cache()
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    cache.legacy_owner_of(t)
}

/// `projects\<项目>\<会话>.jsonl`、`projects\<项目>\<会话>\subagents\*.jsonl`
/// 与 `projects\<项目>\<会话>\subagents\workflows\<wf>\*.jsonl`。
///
/// 只认这三种形状 —— 官方就是这么排的，无限递归只会把别的东西卷进来。
/// 子代理与 Workflow 的转写归父会话（目录名），见文件头。
pub fn transcripts(projects: &Path) -> Vec<Transcript> {
    scan_transcripts(projects)
        .into_iter()
        .map(|(t, _)| t)
        .collect()
}

/// 枚举目录时顺带带上目录项的 [`FileStamp`]，避免缓存热命中时再逐个 `stat`。
fn scan_transcripts(projects: &Path) -> Vec<(Transcript, Option<FileStamp>)> {
    let Ok(rd) = std::fs::read_dir(projects) else {
        return Vec::new();
    };
    let jsonl_stamp = |e: &std::fs::DirEntry, p: &Path| -> Option<Option<FileStamp>> {
        if p.extension().is_none_or(|ext| ext != "jsonl") {
            return None;
        }
        // 常规文件直接复用目录枚举自带的元数据，避开逐个 stat；符号链接/重解析点退回按路径核实。
        if let Ok(ft) = e.file_type() {
            if ft.is_file() {
                return Some(FileStamp::from_dir_entry(e));
            }
            if !ft.is_symlink() {
                return None;
            }
        }
        if p.is_file() {
            Some(FileStamp::from_path(p))
        } else {
            None
        }
    };
    let is_dir_entry = |e: &std::fs::DirEntry, p: &Path| -> bool {
        match e.file_type() {
            Ok(ft) if ft.is_dir() => true,
            Ok(ft) if ft.is_file() => false,
            _ => p.is_dir(),
        }
    };
    let stem = |p: &Path| {
        p.file_stem()
            .map(|s| s.to_string_lossy().to_string())
            .unwrap_or_default()
    };
    let mut out = Vec::new();
    for project in rd.flatten() {
        let project_path = project.path();
        if !is_dir_entry(&project, &project_path) {
            continue;
        }
        let project_name = project.file_name().to_string_lossy().to_string();
        let Ok(entries) = std::fs::read_dir(&project_path) else {
            continue;
        };
        for e in entries.flatten() {
            let p = e.path();
            if let Some(stamp) = jsonl_stamp(&e, &p) {
                out.push((
                    Transcript {
                        session_id: stem(&p),
                        path: p,
                        project: project_name.clone(),
                    },
                    stamp,
                ));
            } else if is_dir_entry(&e, &p) {
                let Ok(subs) = std::fs::read_dir(p.join("subagents")) else {
                    continue;
                };
                let parent = e.file_name().to_string_lossy().to_string();
                let mut push = |path: PathBuf, stamp: Option<FileStamp>| {
                    out.push((
                        Transcript {
                            path,
                            session_id: parent.clone(),
                            project: project_name.clone(),
                        },
                        stamp,
                    ))
                };
                for s in subs.flatten() {
                    let sp = s.path();
                    if let Some(stamp) = jsonl_stamp(&s, &sp) {
                        push(sp, stamp);
                    } else if s.file_name() == "workflows" && is_dir_entry(&s, &sp) {
                        let Ok(flows) = std::fs::read_dir(&sp) else {
                            continue;
                        };
                        for wf in flows.flatten() {
                            let Ok(files) = std::fs::read_dir(wf.path()) else {
                                continue;
                            };
                            for f in files.flatten() {
                                let fp = f.path();
                                if let Some(stamp) = jsonl_stamp(&f, &fp) {
                                    push(fp, stamp);
                                }
                            }
                        }
                    }
                }
            }
        }
    }
    out.sort_by(|a, b| a.0.path.cmp(&b.0.path));
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn line(id: &str, req: &str, model: &str, out: i64, ts: &str) -> String {
        format!(
            concat!(
                r#"{{"type":"assistant","uuid":"u-{id}","requestId":"{req}","timestamp":"{ts}","#,
                r#""message":{{"id":"{id}","model":"{model}","usage":{{"#,
                r#""input_tokens":3,"output_tokens":{out},"#,
                r#""cache_creation_input_tokens":11,"cache_read_input_tokens":222}}}}}}"#
            ),
            id = id,
            req = req,
            model = model,
            out = out,
            ts = ts
        )
    }

    /// 现在的 Claude Code 写的完整形状：两档缓存写、`stop_reason`、`speed`。
    fn full_line(
        id: &str,
        out: i64,
        w5m: i64,
        w1h: i64,
        stop: Option<&str>,
        speed: &str,
    ) -> String {
        let stop = stop.map_or("null".to_string(), |s| format!("\"{s}\""));
        format!(
            concat!(
                r#"{{"type":"assistant","uuid":"u-{id}","requestId":"r-{id}","timestamp":"2026-09-24T06:00:00Z","#,
                r#""message":{{"id":"{id}","model":"claude-opus-5-5","stop_reason":{stop},"usage":{{"#,
                r#""input_tokens":2,"output_tokens":{out},"cache_creation_input_tokens":{total},"#,
                r#""cache_read_input_tokens":1000,"#,
                r#""cache_creation":{{"ephemeral_5m_input_tokens":{w5m},"ephemeral_1h_input_tokens":{w1h}}},"#,
                r#""speed":"{speed}"}}}}}}"#
            ),
            id = id,
            out = out,
            total = w5m + w1h,
            w5m = w5m,
            w1h = w1h,
            stop = stop,
            speed = speed
        )
    }

    /// 实机那一条 `<synthetic>` 报错的形状（`isApiErrorMessage`，四类全 0）。
    fn synthetic_line(id: &str, ts: &str) -> String {
        format!(
            concat!(
                r#"{{"type":"assistant","uuid":"u-{id}","timestamp":"{ts}","isApiErrorMessage":true,"#,
                r#""message":{{"id":"{id}","model":"<synthetic>","usage":{{"input_tokens":0,"output_tokens":0,"#,
                r#""cache_creation_input_tokens":0,"cache_read_input_tokens":0,"#,
                r#""cache_creation":{{"ephemeral_1h_input_tokens":0,"ephemeral_5m_input_tokens":0}}}}}}}}"#
            ),
            id = id,
            ts = ts
        )
    }

    #[test]
    fn a_plain_assistant_row_parses() {
        let e = parse_line(&line(
            "m1",
            "r1",
            "claude-opus-5",
            40,
            "2026-09-16T10:00:00.000Z",
        ))
        .expect("这是实机上真实的形状");
        assert_eq!(e.key, "m1:r1");
        assert_eq!(e.model, "claude-opus-5");
        assert_eq!(
            (e.input, e.output, e.cache_write, e.cache_read),
            (3, 40, 11, 222)
        );
        assert_eq!(
            e.cache_write_1h, 0,
            "没有 cache_creation 对象 = 全是 5 分钟档"
        );
        assert!(!e.stop);
    }

    /// 实机 2026-09-24：缓存写全是 1 小时档。合计照旧，1 小时档单独记下来。
    #[test]
    fn the_one_hour_cache_write_is_split_out_of_the_total() {
        let e = parse_line(&full_line(
            "m1",
            40,
            10,
            1_000,
            Some("end_turn"),
            "standard",
        ))
        .unwrap();
        assert_eq!(e.cache_write, 1_010);
        assert_eq!(e.cache_write_1h, 1_000);
        assert!(e.stop);
        assert_eq!(e.model, "claude-opus-5-5", "standard 档不带后缀");
    }

    /// 1 小时档大过合计是字段对不上 —— 不许凭空造出一截写入。
    #[test]
    fn the_one_hour_share_never_exceeds_the_total() {
        let row = r#"{"type":"assistant","uuid":"u1","timestamp":"2026-09-24T06:00:00Z",
            "message":{"id":"m1","model":"m","usage":{"input_tokens":1,"output_tokens":1,
            "cache_creation_input_tokens":5,"cache_creation":{"ephemeral_1h_input_tokens":99}}}}"#;
        let e = parse_line(row).unwrap();
        assert_eq!((e.cache_write, e.cache_write_1h), (5, 5));
    }

    /// 不是标准档的回复另有价，不许跟标准档混进一个桶。
    #[test]
    fn a_non_standard_speed_is_kept_apart_in_the_model_name() {
        let e = parse_line(&full_line("m1", 40, 0, 10, Some("end_turn"), "fast")).unwrap();
        assert_eq!(e.model, "claude-opus-5-5 (fast)");
    }

    #[test]
    fn rows_that_are_not_assistant_usage_are_skipped() {
        assert_eq!(
            parse_line(r#"{"type":"user","message":{"content":"hi"}}"#),
            None
        );
        assert_eq!(
            parse_line(r#"{"type":"assistant","message":{"id":"m"}}"#),
            None
        );
        assert_eq!(parse_line("not json"), None);
        assert_eq!(parse_line(r#"{"type":"queue-operation"}"#), None);
    }

    /// 文件头那条：不去重就是两倍。实机上 6049 条里 2860 条是重放。
    #[test]
    fn replayed_rows_are_counted_once() {
        let rows = vec![
            parse_line(&line(
                "m1",
                "r1",
                "claude-opus-5",
                40,
                "2026-09-16T10:00:00Z",
            ))
            .unwrap(),
            parse_line(&line(
                "m2",
                "r2",
                "claude-opus-5",
                60,
                "2026-09-16T10:01:00Z",
            ))
            .unwrap(),
            // 续接之后重放的同两条
            parse_line(&line(
                "m1",
                "r1",
                "claude-opus-5",
                40,
                "2026-09-16T10:00:00Z",
            ))
            .unwrap(),
            parse_line(&line(
                "m2",
                "r2",
                "claude-opus-5",
                60,
                "2026-09-16T10:01:00Z",
            ))
            .unwrap(),
        ];
        let (kept, dropped) = dedupe(rows);
        assert_eq!(dropped, 2);
        let (buckets, _) = buckets_of(&kept);
        assert_eq!(buckets.len(), 1);
        assert_eq!(buckets[0].output, 100, "重放的那两条不许再加一遍");
        assert_eq!(buckets[0].messages, 2);
    }

    /// 同一条消息真的发了两次请求 = 两次真实开销，不许合成一条。
    #[test]
    fn the_same_message_with_two_request_ids_stays_two_rows() {
        let rows = vec![
            parse_line(&line(
                "m1",
                "r1",
                "claude-opus-5",
                40,
                "2026-09-16T10:00:00Z",
            ))
            .unwrap(),
            parse_line(&line(
                "m1",
                "r2",
                "claude-opus-5",
                40,
                "2026-09-16T10:00:05Z",
            ))
            .unwrap(),
        ];
        let (kept, dropped) = dedupe(rows);
        assert_eq!((kept.len(), dropped), (2, 0));
    }

    /// 同一个键先来一份 `message_start` 那一刻的快照（输出 1、没有 stop_reason），
    /// 后来才是完整的那一份：留完整的，不留先到的（cc-switch 实测过的形状）。
    #[test]
    fn dedupe_keeps_the_most_complete_copy_not_the_first_one() {
        let snapshot = parse_line(&full_line("m1", 1, 0, 50, None, "standard")).unwrap();
        let complete =
            parse_line(&full_line("m1", 700, 0, 50, Some("tool_use"), "standard")).unwrap();
        let (kept, dropped) = dedupe(vec![snapshot, complete]);
        assert_eq!(dropped, 1);
        assert_eq!(kept.len(), 1);
        assert_eq!(kept[0].output, 700);
        assert!(kept[0].stop);
    }

    /// 完全一样的两份（重放）留时刻早的那份 —— 那是原件。
    #[test]
    fn identical_copies_keep_the_earliest_timestamp() {
        let original = parse_line(&line("m1", "r1", "m", 5, "2026-09-16T10:00:00Z")).unwrap();
        let replay = parse_line(&line("m1", "r1", "m", 5, "2026-09-17T09:00:00Z")).unwrap();
        let (kept, _) = dedupe(vec![replay, original.clone()]);
        assert_eq!(kept[0].at, original.at);
    }

    #[test]
    fn buckets_split_by_day_and_by_model() {
        let rows = vec![
            parse_line(&line(
                "a",
                "1",
                "claude-opus-5",
                10,
                "2026-09-15T10:00:00+08:00",
            ))
            .unwrap(),
            parse_line(&line(
                "b",
                "2",
                "claude-sonnet-5",
                20,
                "2026-09-15T11:00:00+08:00",
            ))
            .unwrap(),
            parse_line(&line(
                "c",
                "3",
                "claude-opus-5",
                30,
                "2026-09-16T11:00:00+08:00",
            ))
            .unwrap(),
        ];
        let (buckets, undated) = buckets_of(&rows);
        assert_eq!(undated, 0);
        assert!(buckets.len() >= 2, "至少按模型和天分开了");
        let days: Vec<_> = buckets.iter().map(|b| b.day.as_str()).collect();
        assert!(days.windows(2).all(|w| w[0] <= w[1]), "{days:?} 不是升序");
    }

    /// 没有时刻的条目落不进任何一天。要有个数，不能悄悄消失。
    #[test]
    fn rows_without_a_timestamp_are_counted_not_dropped_silently() {
        let e = parse_line(
            r#"{"type":"assistant","uuid":"u1","message":{"id":"m1","model":"x",
               "usage":{"input_tokens":1,"output_tokens":2}}}"#,
        )
        .expect("没有 timestamp 也要解得出来");
        assert_eq!(e.at, i64::MIN);
        let (buckets, undated) = buckets_of(&[e]);
        assert!(buckets.is_empty());
        assert_eq!(undated, 1);
    }

    /// 缺字段按 0 算，不是整条丢掉 —— 实机上 `<synthetic>` 那几条就没有
    /// 缓存字段。模型名原样留着，界面自己决定要不要筛掉。
    #[test]
    fn missing_token_fields_count_as_zero_and_the_model_name_is_kept_verbatim() {
        let e = parse_line(
            r#"{"type":"assistant","uuid":"u1","timestamp":"2026-09-16T10:00:00Z",
               "message":{"id":"m1","model":"<synthetic>","usage":{"input_tokens":5}}}"#,
        )
        .unwrap();
        assert_eq!((e.output, e.cache_write, e.cache_read), (0, 0, 0));
        assert_eq!(e.model, "<synthetic>");
    }

    /// 按小时的桶只收窗口里的，按时间升序；最近请求新的在前、有封顶。
    #[test]
    fn hourly_buckets_and_recent_requests() {
        let rows: Vec<Entry> = (0..5)
            .map(|i| {
                parse_line(&line(
                    &format!("m{i}"),
                    "r",
                    "m",
                    10 + i,
                    &format!("2026-09-24T0{i}:30:00Z"),
                ))
                .unwrap()
            })
            .collect();
        let since = rows[2].at;
        let hourly = hourly_of(&rows, since);
        assert_eq!(
            hourly.iter().map(|b| b.messages).sum::<i64>(),
            3,
            "窗口外的两条不进"
        );
        let recent = recent_of(&rows, 2);
        assert_eq!(recent.len(), 2);
        assert_eq!(recent[0].output, 14, "新的在前");
        assert_eq!(recent[1].output, 13);
    }

    fn scratch(tag: &str) -> std::path::PathBuf {
        // ⛔ 单测不许碰 `%LOCALAPPDATA%\ClaudeIpGate\`。
        let d = std::env::temp_dir().join(format!(
            "qbgate-tokens-{tag}-{}-{}",
            std::process::id(),
            chrono::Local::now().format("%H%M%S%f")
        ));
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    /// 没跑过会话的槽位是正常状态，不是故障。
    #[test]
    fn a_slot_with_no_transcripts_reports_zeroes_not_an_error() {
        let d = scratch("empty");
        let got = for_slot(&d);
        assert_eq!(got.files_read, 0);
        assert_eq!(got.files_failed, 0);
        assert!(got.buckets.is_empty());
        let _ = std::fs::remove_dir_all(&d);
    }

    /// 两个转写文件、其中一条是重放，走完整条 I/O 路径。
    #[test]
    fn a_slot_is_read_across_project_folders() {
        let d = scratch("read");
        let p1 = d.join("projects/proj-a");
        let p2 = d.join("projects/proj-b");
        std::fs::create_dir_all(&p1).unwrap();
        std::fs::create_dir_all(&p2).unwrap();
        std::fs::write(
            p1.join("s1.jsonl"),
            format!(
                "{}\n{}\n{}\n",
                r#"{"type":"user","message":{"content":"hi"}}"#,
                line("m1", "r1", "claude-opus-5", 40, "2026-09-16T10:00:00Z"),
                line("m2", "r2", "claude-opus-5", 60, "2026-09-16T10:01:00Z"),
            ),
        )
        .unwrap();
        // 续接出来的第二个会话，重放了 m2。
        std::fs::write(
            p2.join("s2.jsonl"),
            format!(
                "{}\n{}\n",
                line("m2", "r2", "claude-opus-5", 60, "2026-09-16T10:01:00Z"),
                line("m3", "r3", "claude-opus-5", 5, "2026-09-16T10:02:00Z"),
            ),
        )
        .unwrap();
        // 不是 .jsonl 的不许扫进来。
        std::fs::write(p2.join("notes.txt"), "\"usage\"").unwrap();

        let got = for_slot(&d);
        assert_eq!(got.files_read, 2);
        assert_eq!(got.sessions, 2);
        assert_eq!(got.duplicates, 1, "m2 被重放了一次");
        let total: i64 = got.buckets.iter().map(|b| b.output).sum();
        assert_eq!(total, 105, "40 + 60 + 5，重放的那条不再加");
        assert_eq!(got.recent.len(), 3);
        assert_eq!(got.recent[0].project, "proj-b", "最近请求带着项目目录名");
        let _ = std::fs::remove_dir_all(&d);
    }

    /// 截图那一刻的形状：槽位今天只有一条 `<synthetic>` 报错。
    /// 它不许算成「1 条回复」，要单独报出来。
    #[test]
    fn an_all_zero_error_row_is_an_empty_reply_not_a_message() {
        let d = scratch("synthetic");
        let p = d.join("projects/C--Users-x");
        std::fs::create_dir_all(&p).unwrap();
        std::fs::write(
            p.join("s1.jsonl"),
            format!(
                "{}\n{}\n",
                synthetic_line("e1", "2026-09-24T06:30:41Z"),
                line("m1", "r1", "claude-opus-5", 40, "2026-09-24T06:40:00Z"),
            ),
        )
        .unwrap();
        let got = for_slot(&d);
        assert_eq!(got.empty_replies, 1);
        assert_eq!(got.empty_days.iter().map(|d| d.replies).sum::<i64>(), 1);
        assert_eq!(got.buckets.iter().map(|b| b.messages).sum::<i64>(), 1);
        assert!(got.buckets.iter().all(|b| b.model != "<synthetic>"));
        assert!(got.recent.iter().all(|r| r.model != "<synthetic>"));
        let _ = std::fs::remove_dir_all(&d);
    }

    // ------------------------------------------------------------ 归属

    // ⛔ 这几个 uuid 一律编造。别从本机的会话目录、桌面端记录里抄真的进来 ——
    // 那是账户与组织的标识，仓库是公开的（2026-09-24 推 GitHub 前查出来换掉过一次）。
    const ME: &str = "0000aaaa-1111-4222-8333-444455556666";
    const OTHER: &str = "0000bbbb-1111-4222-8333-444455556666";
    /// 面板里没有这个账户的槽位。随便编的 uuid —— 只要形状对。
    const STRANGER: &str = "00000000-0000-4000-8000-000000000007";
    const ORG: &str = "0000cccc-1111-4222-8333-444455556666";

    /// 写一份只有一条回复的转写，回输出 token 数好核对。
    fn transcript(dir: &Path, name: &str, id: &str, out: i64, extra_line: Option<&str>) {
        std::fs::create_dir_all(dir).unwrap();
        let mut text = String::new();
        if let Some(l) = extra_line {
            text.push_str(l);
            text.push('\n');
        }
        text.push_str(&line(
            id,
            &format!("r-{id}"),
            "claude-opus-5",
            out,
            "2026-09-19T10:00:00Z",
        ));
        text.push('\n');
        std::fs::write(dir.join(name), text).unwrap();
    }

    /// 桌面端的会话记录：`claude-code-sessions\<账户>\<org>\local_<id>.json`。
    fn desktop_record(profile: &Path, account: &str, cli_session: &str) {
        let d = profile.join("claude-code-sessions").join(account).join(ORG);
        std::fs::create_dir_all(&d).unwrap();
        std::fs::write(
            d.join(format!("local_{cli_session}.json")),
            format!(
                r#"{{"sessionId":"local_{cli_session}","cliSessionId":"{cli_session}","cwd":"D:\\x","isArchived":false}}"#
            ),
        )
        .unwrap();
    }

    fn output_total(usage: &TokenUsage) -> i64 {
        usage.buckets.iter().map(|b| b.output).sum()
    }
    fn stray_total(usage: &TokenUsage) -> i64 {
        usage.unattributed.iter().map(|b| b.output).sum()
    }

    #[test]
    fn uuid_shape_is_checked_not_trusted() {
        assert!(looks_like_uuid(ME));
        assert!(!looks_like_uuid("not-a-uuid"));
        assert!(!looks_like_uuid("0000aaaa-1111-4222-8333-44445555666g"));
        assert!(!looks_like_uuid("0000aaaax1111-4222-8333-444455556666"));
    }

    /// 第 ② 级：项目目录名就是编码过的 cwd，账户 uuid 原样活在里面。
    #[test]
    fn a_scratch_workspace_project_name_carries_the_account_uuid() {
        let name = format!("C--Users-x-AppData-Roaming-Claude-demo-scratch-workspaces-{ME}-{ORG}-scratch-2026-09-19-d67e6d");
        assert_eq!(owner_from_project_name(&name).as_deref(), Some(ME));
        assert_eq!(owner_from_project_name("D--claude-gate"), None);
        assert_eq!(
            owner_from_project_name("x-scratch-workspaces-not-a-uuid"),
            None
        );
    }

    /// 第 ① 级：桌面端记录里的 `cliSessionId` 对上转写文件名。
    #[test]
    fn the_desktop_session_record_attributes_a_new_format_transcript() {
        let d = scratch("index");
        let profile = d.join("Claude-demo");
        desktop_record(&profile, ME, "S1");
        desktop_record(&profile, OTHER, "S2");
        // 不像 uuid 的目录不算账户目录。
        desktop_record(&profile, "junk", "S3");
        let index = OwnerIndex::scan(&[profile.clone()]);
        assert_eq!(index.len(), 2);
        assert_eq!(index.owner_of_session("s1"), Some(ME), "大小写不敏感");
        assert_eq!(index.owner_of_session("S2"), Some(OTHER));
        assert_eq!(index.owner_of_session("S3"), None);

        let home = d.join("home");
        let slot = d.join("slot");
        std::fs::create_dir_all(slot.join("projects")).unwrap();
        // 三份新格式转写（没有 bridge-session 行）：我的、别人的、谁都归不出的。
        transcript(&home.join("projects/D--proj"), "S1.jsonl", "m1", 10, None);
        transcript(&home.join("projects/D--proj"), "S2.jsonl", "m2", 20, None);
        transcript(&home.join("projects/D--proj"), "S9.jsonl", "m9", 40, None);

        let got = for_slot_and_default(&slot, Some(&home), Some(ME), &index);
        assert_eq!(got.files_read, 3);
        assert_eq!(output_total(&got), 10, "只有 S1 归我");
        assert_eq!(
            stray_total(&got),
            40,
            "S9 三级都归不出，进未归属；S2 是别人的，一个字不提"
        );
        let _ = std::fs::remove_dir_all(&d);
    }

    /// 第 ③ 级还活着：旧转写靠 `bridge-session` 行归属。
    #[test]
    fn the_legacy_bridge_session_marker_still_counts() {
        let d = scratch("legacy");
        let home = d.join("home");
        let slot = d.join("slot");
        let marker = format!(
            r#"{{"type":"bridge-session","sessionId":"L1","ownerAccountUuid":"{ME}","ownerOrganizationUuid":"{ORG}"}}"#
        );
        transcript(
            &home.join("projects/D--old"),
            "L1.jsonl",
            "m1",
            7,
            Some(&marker),
        );
        let got = for_slot_and_default(&slot, Some(&home), Some(ME), &OwnerIndex::empty());
        assert_eq!(output_total(&got), 7);
        assert_eq!(stray_total(&got), 0);
        let _ = std::fs::remove_dir_all(&d);
    }

    /// 第 ② 级走通整条路径：不用索引、不用旧标记。
    #[test]
    fn a_scratch_session_is_attributed_by_its_project_name_alone() {
        let d = scratch("cwd");
        let home = d.join("home");
        let slot = d.join("slot");
        let project = format!("C--x-scratch-workspaces-{ME}-{ORG}-scratch-1");
        transcript(
            &home.join("projects").join(project),
            "W1.jsonl",
            "m1",
            3,
            None,
        );
        let got = for_slot_and_default(&slot, Some(&home), Some(ME), &OwnerIndex::empty());
        assert_eq!(output_total(&got), 3);
        let _ = std::fs::remove_dir_all(&d);
    }

    /// 子代理转写归父会话：父会话归谁它就归谁，槽位目录里的也要数。
    #[test]
    fn subagent_transcripts_follow_their_parent_session() {
        let d = scratch("subagents");
        let profile = d.join("Claude-demo");
        desktop_record(&profile, ME, "P1");
        let index = OwnerIndex::scan(&[profile]);
        let home = d.join("home");
        let slot = d.join("slot");
        transcript(&home.join("projects/D--p"), "P1.jsonl", "m1", 5, None);
        transcript(
            &home.join("projects/D--p/P1/subagents"),
            "agent-a1.jsonl",
            "m2",
            11,
            None,
        );
        // 槽位自己的子代理转写，整个目录都是它的。
        transcript(
            &slot.join("projects/D--q/Q1/subagents"),
            "agent-b.jsonl",
            "m3",
            100,
            None,
        );
        let found = transcripts(&home.join("projects"));
        assert_eq!(found.len(), 2);
        assert!(found.iter().all(|t| t.session_id == "P1"), "{found:?}");
        let got = for_slot_and_default(&slot, Some(&home), Some(ME), &index);
        assert_eq!(output_total(&got), 116, "5 + 11 + 100");
        let _ = std::fs::remove_dir_all(&d);
    }

    /// Workflow 的子代理多套一层 `workflows\wf_<ID>\`（cc-switch 的扫描里有这一层）。
    /// 一样归父会话；`journal.jsonl` 这种不带用量的行自然解析不出东西。
    #[test]
    fn workflow_subagent_transcripts_are_counted_under_their_parent() {
        let d = scratch("workflows");
        let slot = d.join("slot");
        let wf = slot.join("projects/D--p/S1/subagents/workflows/wf_abc");
        transcript(&wf, "agent-w1.jsonl", "m1", 9, None);
        std::fs::write(wf.join("journal.jsonl"), "{\"type\":\"journal\"}\n").unwrap();
        let found = transcripts(&slot.join("projects"));
        assert_eq!(found.len(), 2);
        assert!(found.iter().all(|t| t.session_id == "S1"), "{found:?}");
        assert_eq!(output_total(&for_slot(&slot)), 9);
        let _ = std::fs::remove_dir_all(&d);
    }

    /// 没有账户 uuid 时默认目录一个字都不数 —— 归不了属就不能数。
    #[test]
    fn without_an_account_uuid_the_default_dir_is_never_credited() {
        let d = scratch("nouuid");
        let profile = d.join("Claude-demo");
        desktop_record(&profile, ME, "S1");
        let index = OwnerIndex::scan(&[profile]);
        let home = d.join("home");
        let slot = d.join("slot");
        transcript(&home.join("projects/D--p"), "S1.jsonl", "m1", 9, None);
        let got = for_slot_and_default(&slot, Some(&home), None, &index);
        assert_eq!(output_total(&got), 0);
        assert_eq!(
            stray_total(&got),
            0,
            "归得出属、只是不属于这个槽位：不进未归属"
        );
        let _ = std::fs::remove_dir_all(&d);
    }

    /// 一次把默认目录分给所有槽位：各归各的，归不出的进未归属，
    /// 归到面板里没有的账户的单独一堆 —— 跟逐个调 `for_slot_and_default` 结果一致。
    #[test]
    fn scanning_all_slots_splits_the_default_dir_by_owner() {
        let d = scratch("all");
        let profile = d.join("Claude-x");
        desktop_record(&profile, ME, "S1");
        desktop_record(&profile, OTHER, "S2");
        desktop_record(&profile, STRANGER, "S7");
        let index = OwnerIndex::scan(&[profile]);
        let home = d.join("home");
        transcript(&home.join("projects/D--p"), "S1.jsonl", "m1", 10, None);
        transcript(&home.join("projects/D--p"), "S2.jsonl", "m2", 20, None);
        transcript(&home.join("projects/D--p"), "S7.jsonl", "m7", 70, None);
        transcript(&home.join("projects/D--p"), "S9.jsonl", "m9", 40, None);
        let me_dir = d.join("slot-me");
        transcript(&me_dir.join("projects/D--own"), "O1.jsonl", "m0", 1, None);
        let other_dir = d.join("slot-other");

        let slots = vec![
            SlotRef {
                label: "me".into(),
                dir: me_dir.clone(),
                account_uuid: Some(ME.into()),
            },
            SlotRef {
                label: "other".into(),
                dir: other_dir.clone(),
                account_uuid: Some(OTHER.to_ascii_uppercase()),
            },
        ];
        let all = scan_all_slots(&slots, Some(&home), &index);
        assert_eq!(all.slots.len(), 2);
        assert_eq!(all.slots[0].0, "me");
        assert_eq!(
            output_total(&all.slots[0].1),
            11,
            "自己目录 1 + 默认目录 S1 的 10"
        );
        assert_eq!(output_total(&all.slots[1].1), 20, "uuid 大小写不敏感");
        assert_eq!(stray_total(&all.slots[0].1), 40);
        assert_eq!(
            stray_total(&all.slots[1].1),
            40,
            "未归属对每个槽位都是同一份"
        );
        assert_eq!(
            all.other_accounts.iter().map(|b| b.output).sum::<i64>(),
            70,
            "S7 有主，只是主不在面板里"
        );

        let single = for_slot_and_default(&me_dir, Some(&home), Some(ME), &index);
        assert_eq!(
            single.buckets, all.slots[0].1.buckets,
            "特例跟全体扫描一个口径"
        );
        let _ = std::fs::remove_dir_all(&d);
    }

    // ------------------------------------------------------------ 缓存与并发

    /// 独立无缓存参考实现：每次从头逐行直读，不做文件内去重、不做增量续读。
    /// 单测拿它与缓存结果逐项 `assert_eq!`，验证缓存不会悄悄算偏任何一项。
    fn reference_uncached_scan(
        slots: &[SlotRef],
        default_dir: Option<&Path>,
        index: &OwnerIndex,
    ) -> AllSlotsUsage {
        fn read_raw(t: &Transcript) -> std::io::Result<Vec<Entry>> {
            let file = std::fs::File::open(&t.path)?;
            let mut out = Vec::new();
            for l in std::io::BufReader::new(file).lines() {
                let l = match l {
                    Ok(s) => s,
                    Err(e) if e.kind() == std::io::ErrorKind::InvalidData => continue,
                    Err(_) => break,
                };
                if !l.contains("\"usage\"") {
                    continue;
                }
                if let Some(mut e) = parse_line(&l) {
                    e.project = t.project.clone();
                    e.session = t.session_id.clone();
                    out.push(e);
                }
            }
            Ok(out)
        }
        fn legacy_raw(path: &Path) -> Option<String> {
            let file = std::fs::File::open(path).ok()?;
            for l in std::io::BufReader::new(file).lines() {
                let l = match l {
                    Ok(s) => s,
                    Err(e) if e.kind() == std::io::ErrorKind::InvalidData => continue,
                    Err(_) => break,
                };
                if !l.contains("ownerAccountUuid") {
                    continue;
                }
                if let Some(v) = parse_owner_marker(&l) {
                    return Some(v);
                }
            }
            None
        }

        let mut own: Vec<Vec<Entry>> = vec![Vec::new(); slots.len()];
        let mut files_read = vec![0_i64; slots.len()];
        let mut files_failed = vec![0_i64; slots.len()];
        for (i, s) in slots.iter().enumerate() {
            for t in transcripts(&s.dir.join("projects")) {
                match read_raw(&t) {
                    Ok(found) => {
                        files_read[i] += 1;
                        own[i].extend(found);
                    }
                    Err(_) => files_failed[i] += 1,
                }
            }
        }
        let mut stray = Vec::new();
        let mut other = Vec::new();
        let mut shared_read = 0_i64;
        let mut shared_failed = 0_i64;
        if let Some(home) = default_dir {
            for t in transcripts(&home.join("projects")) {
                let owner = index
                    .owner_of_session(&t.session_id)
                    .map(str::to_string)
                    .or_else(|| owner_from_project_name(&t.project))
                    .or_else(|| legacy_raw(&t.path));
                match read_raw(&t) {
                    Ok(found) => {
                        shared_read += 1;
                        match owner {
                            Some(o) => match slots.iter().position(|s| {
                                s.account_uuid
                                    .as_deref()
                                    .is_some_and(|me| me.eq_ignore_ascii_case(&o))
                            }) {
                                Some(i) => own[i].extend(found),
                                None => other.extend(found),
                            },
                            None => stray.extend(found),
                        }
                    }
                    Err(_) => shared_failed += 1,
                }
            }
        }
        let settle = |entries: Vec<Entry>| -> Vec<TokenBucket> {
            let (kept, _) = dedupe(entries);
            let kept: Vec<Entry> = kept.into_iter().filter(|e| !e.is_empty()).collect();
            buckets_of(&kept).0
        };
        let unattributed = settle(stray);
        let other_accounts = settle(other);
        let since = chrono::Local::now().timestamp_millis() - HOURLY_WINDOW_MS;
        let slots_out = slots
            .iter()
            .zip(own)
            .enumerate()
            .map(|(i, (s, entries))| {
                let (kept, duplicates) = dedupe(entries);
                let (kept, empty): (Vec<Entry>, Vec<Entry>) =
                    kept.into_iter().partition(|e| !e.is_empty());
                let (buckets, undated) = buckets_of(&kept);
                let sessions = kept
                    .iter()
                    .map(|e| e.session.as_str())
                    .collect::<HashSet<_>>()
                    .len() as i64;
                let mut empty_map: std::collections::BTreeMap<String, i64> =
                    std::collections::BTreeMap::new();
                for e in &empty {
                    if let Some(day) = local_day(e.at) {
                        *empty_map.entry(day).or_default() += 1;
                    }
                }
                let empty_days = empty_map
                    .into_iter()
                    .map(|(day, replies)| TokenEmptyDay { day, replies })
                    .collect();
                (
                    s.label.clone(),
                    TokenUsage {
                        buckets,
                        sessions,
                        files_read: files_read[i] + shared_read,
                        files_failed: files_failed[i] + shared_failed,
                        duplicates,
                        undated,
                        unattributed: unattributed.clone(),
                        empty_replies: empty.len() as i64,
                        empty_days,
                        hourly: hourly_of(&kept, since),
                        recent: recent_of(&kept, RECENT_CAP),
                    },
                )
            })
            .collect();
        AllSlotsUsage {
            slots: slots_out,
            other_accounts,
        }
    }

    fn bump_mtime(path: &Path, secs: u64) {
        let f = std::fs::OpenOptions::new().write(true).open(path).unwrap();
        let cur = f.metadata().unwrap().modified().unwrap();
        f.set_modified(cur + std::time::Duration::from_secs(secs))
            .unwrap();
    }

    /// 缓存结果与无缓存直读逐项一致，覆盖：冷扫、热命中（零磁盘读）、追加新行（增量续读）、
    /// 半行未写完与补齐、文件变短、同长度内容改写、改写前段变长（锚点失效回退整份重读）、
    /// 新增文件、删除文件移出缓存。
    #[test]
    fn cached_scan_matches_uncached_across_append_rewrite_delete_add_and_half_line() {
        let d = scratch("cache-parity");
        let profile = d.join("Claude-demo");
        desktop_record(&profile, ME, "S1");
        let index = OwnerIndex::scan_uncached(&[profile]);
        let home = d.join("home");
        let slot = d.join("slot");

        // 槽位文件（含重复键的快照 -> 完整版、报错空行）
        let slot_file = slot.join("projects/D--slot/S0.jsonl");
        std::fs::create_dir_all(slot_file.parent().unwrap()).unwrap();
        let initial_slot = format!(
            "{}\n{}\n{}\n",
            full_line("dup1", 1, 0, 50, None, "standard"),
            synthetic_line("err1", "2026-09-24T06:00:00Z"),
            line("m0", "r0", "claude-opus-5", 10, "2026-09-24T06:01:00Z"),
        );
        std::fs::write(&slot_file, &initial_slot).unwrap();

        // 默认目录：第 ① 级、第 ② 级、第 ③ 级、未归属（无标记）、子代理、Workflow
        transcript(&home.join("projects/D--p"), "S1.jsonl", "m1", 20, None);
        transcript(
            &home.join("projects/D--p/S1/subagents"),
            "agent-1.jsonl",
            "m2",
            30,
            None,
        );
        transcript(
            &home.join("projects/D--p/S1/subagents/workflows/wf_1"),
            "agent-w1.jsonl",
            "m3",
            40,
            None,
        );
        let scratch_proj = format!("C--x-scratch-workspaces-{ME}-{ORG}-scratch-1");
        transcript(
            &home.join("projects").join(scratch_proj),
            "W1.jsonl",
            "m4",
            50,
            None,
        );
        let legacy_marker = format!(
            r#"{{"type":"bridge-session","sessionId":"L1","ownerAccountUuid":"{ME}","ownerOrganizationUuid":"{ORG}"}}"#
        );
        transcript(
            &home.join("projects/D--old"),
            "L1.jsonl",
            "m5",
            60,
            Some(&legacy_marker),
        );
        // 2.1.271+ 无标记转写（归不到槽位）
        let stray_file = home.join("projects/D--stray/N1.jsonl");
        transcript(stray_file.parent().unwrap(), "N1.jsonl", "m6", 70, None);

        let slots = vec![SlotRef {
            label: "me".into(),
            dir: slot.clone(),
            account_uuid: Some(ME.into()),
        }];
        let mut cache = TranscriptCache::new();

        // 1. 冷启动：全部 7 份文件整份读取，结果与独立无缓存扫描逐项一致。
        let (cold, s1) = cache.scan_all_slots(&slots, Some(&home), &index);
        assert_eq!(cold, reference_uncached_scan(&slots, Some(&home), &index));
        assert_eq!(s1.files_full_read, 7);
        assert_eq!(s1.files_tail_read, 0);
        assert_eq!(s1.files_cache_hit, 0);
        assert!(s1.bytes_read > 0);
        assert_eq!(cache.cached_file_count(), 7);

        // 2. 第二次无变化：全部命中缓存，零字节磁盘读（包括无标记的第 ③ 级判定）。
        let (warm, s2) = cache.scan_all_slots(&slots, Some(&home), &index);
        assert_eq!(warm, cold);
        assert_eq!(s2.bytes_read, 0);
        assert_eq!(s2.files_full_read, 0);
        assert_eq!(s2.files_tail_read, 0);
        assert_eq!(s2.files_cache_hit, 7);

        // 3. 追加新行（包含 dup1 的完整版与一条新回复）：仅增量续读这 1 份文件，读取量远小于整份长度。
        let appended = format!(
            "{}\n{}\n",
            full_line("dup1", 700, 0, 50, Some("end_turn"), "standard"),
            line("m7", "r7", "claude-opus-5", 15, "2026-09-24T06:02:00Z"),
        );
        {
            use std::io::Write;
            let mut f = std::fs::OpenOptions::new()
                .append(true)
                .open(&slot_file)
                .unwrap();
            f.write_all(appended.as_bytes()).unwrap();
        }
        let full_len = std::fs::metadata(&slot_file).unwrap().len();
        let (after_append, s3) = cache.scan_all_slots(&slots, Some(&home), &index);
        assert_eq!(
            after_append,
            reference_uncached_scan(&slots, Some(&home), &index)
        );
        assert_eq!(s3.files_tail_read, 1);
        assert_eq!(s3.files_full_read, 0);
        assert_eq!(s3.files_cache_hit, 6);
        assert!(
            s3.bytes_read < full_len,
            "增量续读应少于整份文件长度：{} vs {full_len}",
            s3.bytes_read
        );

        // 4. 最后一行只写了一半（无换行、半截 JSON），随后补齐并换行。
        let complete_line = format!(
            "{}\n",
            line("m8", "r8", "claude-opus-5", 88, "2026-09-24T06:03:00Z")
        );
        let split = complete_line.len() / 2;
        {
            use std::io::Write;
            let mut f = std::fs::OpenOptions::new()
                .append(true)
                .open(&slot_file)
                .unwrap();
            f.write_all(&complete_line.as_bytes()[..split]).unwrap();
        }
        let (after_half, s4a) = cache.scan_all_slots(&slots, Some(&home), &index);
        assert_eq!(
            after_half,
            reference_uncached_scan(&slots, Some(&home), &index)
        );
        assert_eq!(s4a.files_tail_read, 1);
        assert_eq!(s4a.files_full_read, 0);

        {
            use std::io::Write;
            let mut f = std::fs::OpenOptions::new()
                .append(true)
                .open(&slot_file)
                .unwrap();
            f.write_all(&complete_line.as_bytes()[split..]).unwrap();
        }
        let (after_finish, s4b) = cache.scan_all_slots(&slots, Some(&home), &index);
        assert_eq!(
            after_finish,
            reference_uncached_scan(&slots, Some(&home), &index)
        );
        assert_eq!(s4b.files_tail_read, 1);
        assert_eq!(s4b.files_full_read, 0);
        assert_eq!(
            output_total(&after_finish.slots[0].1),
            output_total(&after_half.slots[0].1) + 88,
            "半行补齐后必须被完整计入"
        );

        // 5. 文件被改写变短：必须退回整份重读，不能沿用旧缓存。
        let shorter = format!(
            "{}\n",
            line("m9", "r9", "claude-opus-5", 12, "2026-09-24T06:04:00Z")
        );
        std::fs::write(&slot_file, &shorter).unwrap();
        let (after_shrink, s5) = cache.scan_all_slots(&slots, Some(&home), &index);
        assert_eq!(
            after_shrink,
            reference_uncached_scan(&slots, Some(&home), &index)
        );
        assert_eq!(s5.files_full_read, 1);
        assert_eq!(s5.files_tail_read, 0);

        // 6. 长度完全不变但内容被改写（输出 12 → 99，同字节长度）+ 修改时间前移：必须整份重读。
        let same_len = format!(
            "{}\n",
            line("m9", "r9", "claude-opus-5", 99, "2026-09-24T06:04:00Z")
        );
        assert_eq!(same_len.len(), shorter.len());
        std::fs::write(&slot_file, &same_len).unwrap();
        bump_mtime(&slot_file, 2);
        let (after_same_len, s6) = cache.scan_all_slots(&slots, Some(&home), &index);
        assert_eq!(
            after_same_len,
            reference_uncached_scan(&slots, Some(&home), &index)
        );
        assert_eq!(s6.files_full_read, 1);
        assert_eq!(s6.files_tail_read, 0);

        // 7. 改写前段同时把文件写得更长：锚点校验必须识破并回退到从 0 整份重读。
        let rewritten_longer = format!(
            "{}\n{}\n",
            line("mx", "rx", "claude-opus-5", 333, "2026-09-24T06:05:00Z"),
            line("my", "ry", "claude-opus-5", 444, "2026-09-24T06:06:00Z"),
        );
        assert!(rewritten_longer.len() > same_len.len());
        std::fs::write(&slot_file, &rewritten_longer).unwrap();
        bump_mtime(&slot_file, 4);
        let (after_anchor_fail, s7) = cache.scan_all_slots(&slots, Some(&home), &index);
        assert_eq!(
            after_anchor_fail,
            reference_uncached_scan(&slots, Some(&home), &index)
        );
        assert_eq!(s7.files_full_read, 1);
        assert_eq!(s7.files_tail_read, 0);

        // 8. 新增文件：只读新增那 1 份，原有 7 份全命中。
        let added_file = slot.join("projects/D--slot/S_new.jsonl");
        transcript(
            added_file.parent().unwrap(),
            "S_new.jsonl",
            "mnew",
            55,
            None,
        );
        let (after_add, s8) = cache.scan_all_slots(&slots, Some(&home), &index);
        assert_eq!(
            after_add,
            reference_uncached_scan(&slots, Some(&home), &index)
        );
        assert_eq!(s8.files_full_read, 1);
        assert_eq!(s8.files_cache_hit, 7);
        assert_eq!(cache.cached_file_count(), 8);

        // 9. 删除文件：从缓存移出，结果同步减少。
        std::fs::remove_file(&stray_file).unwrap();
        let (after_del, s9) = cache.scan_all_slots(&slots, Some(&home), &index);
        assert_eq!(
            after_del,
            reference_uncached_scan(&slots, Some(&home), &index)
        );
        assert_eq!(s9.bytes_read, 0);
        assert_eq!(s9.files_cache_hit, 7);
        assert_eq!(cache.cached_file_count(), 7);
        assert_eq!(stray_total(&after_del.slots[0].1), 0);

        let _ = std::fs::remove_dir_all(&d);
    }

    /// 编码坏掉的行跳过，前后正常行照常入账（对齐原来 `BufReader::lines` 对 `InvalidData` 的语义）。
    #[test]
    fn invalid_utf8_line_is_skipped_without_failing_the_file() {
        let d = scratch("bad-utf8");
        let p = d.join("projects/D--bad");
        std::fs::create_dir_all(&p).unwrap();
        let mut raw = Vec::new();
        raw.extend_from_slice(
            line("m1", "r1", "claude-opus-5", 11, "2026-09-24T06:00:00Z").as_bytes(),
        );
        raw.push(b'\n');
        raw.extend_from_slice(b"{\"type\":\"assistant\",\"usage\":\xff\xfe}\n");
        raw.extend_from_slice(
            line("m2", "r2", "claude-opus-5", 22, "2026-09-24T06:01:00Z").as_bytes(),
        );
        raw.push(b'\n');
        std::fs::write(p.join("bad.jsonl"), raw).unwrap();

        let slots = vec![SlotRef {
            label: "me".into(),
            dir: d.clone(),
            account_uuid: None,
        }];
        let mut cache = TranscriptCache::new();
        let (got, _) = cache.scan_all_slots(&slots, None, &OwnerIndex::empty());
        assert_eq!(
            got,
            reference_uncached_scan(&slots, None, &OwnerIndex::empty())
        );
        assert_eq!(output_total(&got.slots[0].1), 33);
        assert_eq!(got.slots[0].1.files_failed, 0);
        let _ = std::fs::remove_dir_all(&d);
    }

    /// `OwnerIndexCache`：二次扫描零读取，改写/新增/删除文件均与无缓存一致。
    #[test]
    fn owner_index_cache_skips_unchanged_and_tracks_updates_and_deletes() {
        let d = scratch("owner-cache");
        let profile = d.join("Claude-demo");
        desktop_record(&profile, ME, "S1");
        desktop_record(&profile, OTHER, "S2");
        let mut cache = OwnerIndexCache::new();

        let (idx1, s1) = cache.scan(&[profile.clone()]);
        assert_eq!(s1.files_full_read, 2);
        assert_eq!(s1.files_cache_hit, 0);
        assert_eq!(idx1.owner_of_session("s1"), Some(ME));
        assert_eq!(idx1.owner_of_session("s2"), Some(OTHER));

        // 第二次零读取。
        let (idx2, s2) = cache.scan(&[profile.clone()]);
        assert_eq!(s2.bytes_read, 0);
        assert_eq!(s2.files_full_read, 0);
        assert_eq!(s2.files_cache_hit, 2);
        assert_eq!(idx2.len(), 2);

        // 修改其中一个（同长度改 cliSessionId + 推进 mtime）、新增一个、删除另一个。
        let f1 = profile
            .join("claude-code-sessions")
            .join(ME)
            .join(ORG)
            .join("local_S1.json");
        std::fs::write(
            &f1,
            r#"{"sessionId":"local_S1","cliSessionId":"S9","cwd":"D:\\x","isArchived":false}"#,
        )
        .unwrap();
        bump_mtime(&f1, 2);
        desktop_record(&profile, ME, "S3");
        let f2 = profile
            .join("claude-code-sessions")
            .join(OTHER)
            .join(ORG)
            .join("local_S2.json");
        std::fs::remove_file(&f2).unwrap();

        let (idx3, s3) = cache.scan(&[profile.clone()]);
        let uncached = OwnerIndex::scan_uncached(&[profile.clone()]);
        assert_eq!(s3.files_full_read, 2, "修改的 S1 + 新增的 S3");
        assert_eq!(idx3.len(), uncached.len());
        assert_eq!(idx3.owner_of_session("s1"), None);
        assert_eq!(idx3.owner_of_session("s2"), None);
        assert_eq!(idx3.owner_of_session("s9"), Some(ME));
        assert_eq!(idx3.owner_of_session("s3"), Some(ME));
        assert_eq!(cache.files.len(), 2, "删掉的 S2 已移出缓存");
        let _ = std::fs::remove_dir_all(&d);
    }

    /// 两个请求同时进来（共享同一把缓存锁）：第二个等第一个扫完直接复用缓存，磁盘文件只读一遍。
    #[test]
    fn concurrent_scans_serialize_and_read_each_file_only_once() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        use std::sync::{Condvar, Mutex};

        let d = scratch("concurrent");
        let slot = d.join("slot");
        transcript(&slot.join("projects/D--p"), "A.jsonl", "m1", 10, None);
        transcript(&slot.join("projects/D--p"), "B.jsonl", "m2", 20, None);
        let slots = Arc::new(vec![SlotRef {
            label: "me".into(),
            dir: slot.clone(),
            account_uuid: Some(ME.into()),
        }]);

        let cache = Arc::new(Mutex::new(TranscriptCache::new()));
        let opens = Arc::new(AtomicUsize::new(0));
        // 线程 1 拿到锁开始读第一个文件后唤醒线程 2，并稍等片刻让线程 2 确实阻塞在锁外。
        let gate = Arc::new((Mutex::new(0_u8), Condvar::new()));

        let c1 = Arc::clone(&cache);
        let s1 = Arc::clone(&slots);
        let o1 = Arc::clone(&opens);
        let g1 = Arc::clone(&gate);
        let t1 = std::thread::spawn(move || {
            let mut guard = c1.lock().unwrap();
            let hook = move |_: &Path| {
                let n = o1.fetch_add(1, Ordering::SeqCst);
                if n == 0 {
                    let (lock, cv) = &*g1;
                    let mut stage = lock.lock().unwrap();
                    *stage = 1;
                    cv.notify_all();
                    // 等线程 2 发出「即将抢锁」信号，确保两请求真正并发重叠。
                    let _ =
                        cv.wait_timeout_while(stage, std::time::Duration::from_secs(2), |s| *s < 2);
                }
            };
            guard.scan_all_slots_hooked(&s1, None, &OwnerIndex::empty(), Some(&hook))
        });

        let c2 = Arc::clone(&cache);
        let s2 = Arc::clone(&slots);
        let o2 = Arc::clone(&opens);
        let g2 = Arc::clone(&gate);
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
            guard.scan_all_slots_hooked(&s2, None, &OwnerIndex::empty(), Some(&hook))
        });

        let (res1, stats1) = t1.join().unwrap();
        let (res2, stats2) = t2.join().unwrap();
        assert_eq!(res1, res2);
        assert_eq!(opens.load(Ordering::SeqCst), 2, "两份文件合计只打开一次");
        assert_eq!(stats1.files_full_read, 2);
        assert_eq!(stats2.files_full_read, 0);
        assert_eq!(stats2.bytes_read, 0);
        assert_eq!(stats2.files_cache_hit, 2);

        let _ = std::fs::remove_dir_all(&d);
    }
}
