//! 账户槽位与凭证到期。
//!
//! 一个槽位 `<标签>` 由至多三处组成，都靠目录联结点(junction)指过去：
//!
//! | 谁在用 | 指向「当前」的那个联结点 | 槽位本体 |
//! |---|---|---|
//! | Claude Code（面板启动的） | `%LOCALAPPDATA%\ClaudeIpGate\claude-profile` | `%LOCALAPPDATA%\ClaudeIpGate\claude-profile-<标签>` |
//! | 酒馆桥接（装了才有） | `%LOCALAPPDATA%\ClaudeTavernBridge\claude-profile` | 同上，**同一个目录** |
//! | 桌面端（可选） | `%APPDATA%\Claude`；MSIX 版在包的私有 Roaming 里（见下） | `%APPDATA%\Claude-<标签>` |
//!
//! # 2026-12-10：MSIX 版桌面端的联结点不能建在 `%APPDATA%\Claude`
//!
//! 官方桌面端换成 MSIX 包之后，它对 `%APPDATA%` 的写入走文件系统虚拟化。真实 `%APPDATA%` 里
//! **外面建的联结点**（就是面板切桌面端账户建的那个）经这层虚拟化只能读、只能覆盖写，「新建文件」一律报
//! 「文件已存在」—— 桌面端存会话、存设置都是先建 `*.tmp` 再改名，于是一条都存不下，新会话不进列表。
//! 同一个联结点建在**包的私有 Roaming**（`%LOCALAPPDATA%\Packages\<包家族名>\LocalCache\Roaming\Claude`）
//! 里就一切正常（本机逐项实测，见 `claude_msix::container_roaming`）。所以 MSIX 版时：
//!   * 「当前」联结点建在包里（[`AccountRoots::desktop_link`]）；
//!   * 真实 `%APPDATA%\Claude` 上原来那个联结点拆掉（只拆壳，槽位资料一个字节都不动）——
//!     它跟包里那个同时在的时候，「新建文件」照样失败；
//!   * 读（用量、会话归属）两处都看。
//!
//! 挪位置不是换账户：[`repair_desktop_link`] 只把旧联结点挪进包里、指向不变，
//! 面板启动时和起桌面端之前（桌面端没开着才做）各跑一次。
//!
//! # v0.8.0：面板启动的 Claude Code 原来根本不读槽位 ★
//!
//! 旧脚本 `ClaudeIpGate.ps1` 在启动 Claude Code 之前设 `CLAUDE_CONFIG_DIR`，
//! 移植成 Rust 时这一行丢了（`launch.rs` 只是 `cmd /c start "" claude.exe`）。
//! 于是切换只改了一个没人读的联结点，Claude Code 读的永远是默认的 `~\.claude`
//! —— 那里从来没登录过，**切到哪个槽位都弹登录界面**。
//!
//! 现在 `launch.rs` 启动时把 `CLAUDE_CONFIG_DIR` 设成**具体的槽位目录**
//! （[`active_slot_dir`]），不是 `claude-profile` 这个联结点：
//! 联结点换了指向之后，一个没收掉的旧会话刷新 token 时会穿过联结点，
//! 把 A 账户的 token 写进 B 的槽位。钉死在具体目录上，旧会话只会继续用 A。
//!
//! # v0.8.0：凭证只留一份
//!
//! 酒馆桥接不再有自己的一份槽位：它的「当前」联结点跟面板指向**同一个**槽位目录，
//! 切换时一起换（[`switch_in`]）。早先从旧脚本迁过来的机器上两边各有一份凭证，
//! 那时有个 `sync_bridge` 把它们合成一份；账户页早就不在列槽位时跑它了，
//! 2026-09-27 连同 `AccountsReport.sync` 一起删掉。
//!
//! # 四条政策边界
//!
//! 改这个文件之前先读 `DISCLAIMER.md` 第 4 节（README 的「免责声明」一节也列了）：
//!   1. 只读官方客户端写在本机的用量缓存用于**显示**；不发网络请求、
//!      不调用任何额度接口，也不存在「用完自动换号」的路径
//!   2. 切换只能由人在界面上手动触发，没有定时器、没有 watchdog、没有自动调用点
//!   3. 任意时刻只有一个账户激活
//!   4. 所有账户必须是使用者本人拥有的
//!
//! # 判断上的两个坑，合并了就出事
//!
//!   - **「已登录」和「没过期」是两件事。** 凭证过期的账户**必须仍然可切**，
//!     因为你得先切过去才能在那个槽里重新登录。合并了就把自己锁在门外。
//!     所以 `logged_in` 只看凭证文件在不在，到期与否单独算，且只用于显示。
//!   - `config.json` 的 `lastKnownAccountUuid` 回答不了「还登着吗」——
//!     登出 / 过期之后它也不消失，只能回答「这个目录是谁的」。

use crate::error::{GateError, Result};
use serde::Serialize;
use ts_rs::TS;
pub mod tokens;
mod transaction;
pub mod usage;
use std::path::{Path, PathBuf};

/// 指向「当前槽位」的那个联结点的名字（面板与桥接两边都叫这个）。
const LINK: &str = "claude-profile";
/// 槽位目录的前缀。
const PREFIX: &str = "claude-profile-";

#[derive(Debug, Clone, Serialize, TS)]
#[ts(export)]
pub struct Slot {
    pub label: String,
    pub active: bool,
    /// 只看凭证文件在不在 —— 不掺到期判断。
    pub logged_in: bool,
    /// refreshToken 剩余天数。负数表示已过期。
    ///
    /// `#[ts(type = "number")]`：ts-rs 默认把 `i64` 映射成 `bigint`，而
    /// `serde_json` 发出去的是一个普通 JSON 数字，`JSON.parse` 收到的也是
    /// `number` —— 声明成 `bigint` 的话类型和运行时对不上，做算术会当场抛。
    /// 天数这个量级离 2^53 远得很，`number` 是对的。
    ///  的可空性要一起写进去 ——  是**整个类型**的替换，
    /// 只写 number 的话生成出来就不带 null 了，而它确实可能是 null。
    #[ts(type = "number | null")]
    pub cli_days_left: Option<i64>,
    pub account_uuid: Option<String>,
    /// 登录邮箱。读自本槽位 `.claude.json` 的 `oauthAccount`，**不联网**。
    /// 详情页靠它区分两个槽位到底是不是同一个人。
    pub email: Option<String>,
    /// 组织名。同上。
    pub org_name: Option<String>,
    /// refreshToken 的到期时刻（本地时间，`YYYY-MM-DD HH:MM`）。
    ///
    /// 跟 `cli_days_left` 是同一个时间戳的两种说法：列表里「剩 N 天」够用，
    /// 详情页要给得出具体哪一天 —— 「剩 0 天」和「今晚 23:41 到期」
    /// 对使用者是两种紧迫程度。
    pub expires_at: Option<String>,
    /// 槽位目录的绝对路径。
    ///
    /// 由后端给而不是让界面自己拼：路径怎么拼全项目只有 `AccountRoots` 一处。
    pub dir: String,
    /// 桌面端资料目录的绝对路径（`%APPDATA%` 读得出来时才有）。
    /// 它**在不在**看 `desktop_profile`，这里只给路径。
    pub desktop_dir: Option<String>,
    /// 套餐，例如 `Claude Pro`。读自本槽位的 `.claude.json`，**不联网**。
    pub plan: Option<String>,
    /// 计费方式，例如 `Google Play 订阅`。同上。
    pub billing: Option<String>,
    /// 官方客户端上次刷新这份档案的时间。界面上要标出来 —— 这是缓存，可能过期。
    pub plan_fetched_at: Option<String>,
    /// 桌面端有没有这个槽位自己的资料目录 `%APPDATA%\Claude-<标签>`。
    pub desktop_profile: bool,
    /// 五小时 / 七天窗口的用量与恢复时刻。这一层读的是官方客户端写在本机的文件，**不联网**，详见 [`usage`]；
    /// 2026-10-26 起点刷新图标时 `qb-app` 会向官方问一次（`claude_quota`），比本机读数新就盖上来（来源标 `official`）。
    /// 都没有就是 `None`。
    pub usage: Option<usage::SlotUsage>,
    /// 联网额度那条路问出来的「服务端不认这份登录了」（以「登录已失效」开头的一句话）。
    /// 这一层永远给 `None`，由 `qb-app` 的 `claude_quota::overlay` 叠上来（跟 GPT 那边同一套 `login_health`）。
    pub login_problem: Option<String>,
}

/// 界面上怎么称呼一个槽位：**「邮箱 - 命名」**，读不到邮箱就只剩命名（0.27.0，使用者定的）。
///
/// # 为什么是显示层的事
///
/// `label` 仍然是**标识**：槽位目录名（`claude-profile-<label>`）、托盘菜单项的 id、
/// 审计日志与启动日志里那一句「账户槽位 main」，全都还用它，一个字不许改
/// （`src/lib/logline.ts` 就是按那个格式把槽位名解析出来的）。这里只管**显示**。
///
/// # 邮箱可能没有
///
/// 没登录、`.claude.json` 还没写、或者官方客户端换了格式，`email` 都会是 `None`；
/// 拿到空字符串也算没有。那时候退回只显示命名 —— 显示成「 - NEW1」这种东西比不改还糟。
///
/// 前端有一份同语义的 `src/lib/slotName.ts`，两边改要一起改。
pub fn display_name(email: Option<&str>, label: &str) -> String {
    match email.map(str::trim).filter(|e| !e.is_empty()) {
        Some(e) => format!("{e} - {label}"),
        None => label.to_string(),
    }
}

impl Slot {
    /// 见 [`display_name`]。
    pub fn display_name(&self) -> String {
        display_name(self.email.as_deref(), &self.label)
    }
}

/// 这个槽位登录的是哪个账户（`oauthAccount.accountUuid`）。
///
/// 数 token 时拿它跟默认目录里转写的 `ownerAccountUuid` 对账 ——
/// 那是把默认目录那部分用量归到某个槽位的**唯一**依据。
pub fn account_uuid_of(slot_dir: &std::path::Path) -> Option<String> {
    read_profile(slot_dir)?
        .get("accountUuid")?
        .as_str()
        .map(str::to_string)
}

/// 套餐是**读文件读出来的，不是查接口查出来的**。
///
/// `~/.claude.json` 的 `oauthAccount` 是官方客户端自己写下的一份档案缓存，
/// 每个槽位目录里各有一份 —— 所以不用切过去就能看到每个槽位的套餐。
///
/// 这符合第 1 条政策边界：读的是官方客户端**自己写在本机的文件**，不发任何网络请求。
/// 用量（见 [`usage`]）这一层同样只读本机；2026-10-26 起使用者点刷新图标时，`qb-app` 会带这个账户的令牌
/// 向官方额度接口问一次（中转站重构阶段 6 · U2，使用者勾的）—— 两样都**只用于显示**，面板不据此做任何决定，
/// 切换依然只能由人手动触发。
///
/// **不要**顺手把 `organizationRateLimitTier` / `userRateLimitTier` 显示出来。
/// 那两个字段名里带 rateLimit，展示它们会让这条边界变得可疑，
/// 而它们对用户的价值几乎为零。
pub const PLAN_CAVEAT: &str =
    "套餐、计费方式读自官方客户端写在本机的文件（槽位的 .claude.json），不联网；5 小时 / 7 天额度平时也只读本机（桌面端的 plan-usage-history.json 与 Claude Code 的快照），点那一行的刷新图标时才用这个账户的令牌向官方问一次，只显示、不做任何自动决定。";

/// 剩余天数只能回答「名义上到期没」，回答不了「服务端还认不认」。
///
/// 凭证被风控提前作废（改密码 / 网页端撤销 / 风控下线）时，本地时间戳一字不变，
/// 看起来依旧健康。界面上必须固定打这行，避免「剩 N 天」给出虚假的安全感。
pub const EXPIRY_CAVEAT: &str =
    "剩余天数只读本地时间戳，查不出「被风控下线」。唯一能确认的办法是实际发一次认证请求。";

// ---------------------------------------------------------------- 根目录

/// 槽位相关的三个根目录。平时用 [`AccountRoots::current`]，单测自己搭 ——
/// 档案 §1 第 8 条：单测不许碰真实的运行期状态。
#[derive(Debug, Clone)]
pub struct AccountRoots {
    /// 面板的槽位根：`%LOCALAPPDATA%\ClaudeIpGate`
    pub panel: PathBuf,
    /// 酒馆桥接的数据目录：`%LOCALAPPDATA%\ClaudeTavernBridge`。**不存在就是 None** ——
    /// 没装酒馆的人不该平白多出这个目录。
    pub bridge: Option<PathBuf>,
    /// `%APPDATA%`。桌面端的 `Claude` / `Claude-<标签>` 在这下面。
    pub appdata: Option<PathBuf>,
    /// MSIX 版桌面端的包私有 Roaming（`%LOCALAPPDATA%\Packages\<包家族名>\LocalCache\Roaming`）；
    /// 装的是 Squirrel 版或者没装桌面端就是 `None`。见文件头。
    ///
    /// 第一次用到时才查（`claude_msix::cached`，最多起一次 PowerShell）：只用 `panel` 的调用方
    /// （比如启动时结清切换记录）不为它多等这一下。
    desktop_container: std::sync::OnceLock<Option<PathBuf>>,
}

impl AccountRoots {
    pub fn current() -> Self {
        let bridge = crate::paths::tavern_bridge_dir();
        Self {
            panel: crate::paths::state_dir(),
            bridge: bridge.is_dir().then_some(bridge),
            appdata: dirs::config_dir(),
            desktop_container: std::sync::OnceLock::new(),
        }
    }

    /// MSIX 版桌面端的包私有 Roaming。见字段说明。
    fn container(&self) -> Option<&Path> {
        self.desktop_container
            .get_or_init(|| {
                let local = dirs::data_local_dir()?;
                let m = crate::install::claude_msix::cached()?;
                crate::install::claude_msix::container_roaming(&local, &m.family)
            })
            .as_deref()
    }

    fn link(&self) -> PathBuf {
        self.panel.join(LINK)
    }

    pub fn slot_dir(&self, label: &str) -> PathBuf {
        self.panel.join(format!("{PREFIX}{label}"))
    }

    /// 真实的 `%APPDATA%\Claude`。Squirrel 版的「当前」联结点就建在这；MSIX 版时这里的联结点是
    /// 旧布局，会让桌面端什么都存不下（文件头），要挪进包里。
    fn legacy_desktop_link(&self) -> Option<PathBuf> {
        self.appdata.as_ref().map(|a| a.join("Claude"))
    }

    /// 桌面端「当前」联结点**该在**哪：MSIX 版在包的私有 Roaming 里，否则 `%APPDATA%\Claude`。
    fn desktop_link(&self) -> Option<PathBuf> {
        match self.container() {
            Some(c) => Some(c.join("Claude")),
            None => self.legacy_desktop_link(),
        }
    }

    /// 读的时候两处都看：包里的新位置在前，`%APPDATA%\Claude`（挪走之前 / Squirrel 版）在后。
    fn desktop_links(&self) -> Vec<PathBuf> {
        let mut v: Vec<PathBuf> = self
            .container()
            .map(|c| c.join("Claude"))
            .into_iter()
            .collect();
        v.extend(self.legacy_desktop_link());
        v
    }

    /// MSIX 版时真实 `%APPDATA%\Claude` 上还留着的东西（联结点或真目录）。Squirrel 版永远 `None`。
    fn msix_legacy(&self) -> Option<PathBuf> {
        self.container()?;
        let old = self.legacy_desktop_link()?;
        std::fs::symlink_metadata(&old).is_ok().then_some(old)
    }

    /// 某个槽位的桌面端资料目录。完全卸载桌面端时要连它一起清，
    /// 所以是 `pub` —— 路径怎么拼全项目只有这一处。
    pub fn desktop_dir(&self, label: &str) -> Option<PathBuf> {
        self.appdata
            .as_ref()
            .map(|a| a.join(format!("Claude-{label}")))
    }

    /// 官方客户端的**默认**配置目录 `~\.claude`。
    ///
    /// 没有激活槽位时 Claude Code 用的就是它；而桌面端 Code 页里跑的会话
    /// **不管有没有槽位都用它**（不吃 `CLAUDE_CONFIG_DIR`，档案 §7.26）。
    /// 所以数 token 时绕不开它 —— 详见 `tokens.rs` 文件头。
    pub fn default_config_dir(&self) -> Option<PathBuf> {
        dirs::home_dir().map(|h| h.join(".claude"))
    }

    /// 桌面端**所有**资料目录：`%APPDATA%\Claude`（联结点或真目录）加上每一个
    /// `%APPDATA%\Claude-<标签>`（含改名留底的 `Claude-backup-*`，它们里面同样有会话记录）。
    ///
    /// 数 token 时拿它们建 `tokens::OwnerIndex`：桌面端 Code 页的每个会话都在
    /// **它自己的资料目录**里留了 `claude-code-sessions\<账户>\…\local_*.json`，
    /// 那是 Claude Code 2.1.271 起转写里不再带归属标记之后唯一确定的归属依据
    /// （见 `tokens.rs` 文件头）。联结点和它指向的真目录是同一处，按
    /// `canonicalize` 去重 —— 否则当前槽位的记录会被扫两遍。
    pub fn desktop_profile_dirs(&self) -> Vec<PathBuf> {
        let Some(appdata) = self.appdata.as_ref() else {
            return Vec::new();
        };
        let mut out: Vec<PathBuf> = Vec::new();
        let mut seen = std::collections::HashSet::new();
        let mut push = |p: PathBuf| {
            if !p.is_dir() {
                return;
            }
            let key = std::fs::canonicalize(&p).unwrap_or_else(|_| p.clone());
            if seen.insert(key) {
                out.push(p);
            }
        };
        for link in self.desktop_links() {
            push(link);
        }
        // 包的私有 Roaming 里也可能有：新机器上 MSIX 版第一次跑时整份资料就落在那里，
        // 改名留底的 `Claude-backup-*` 也可能在那里。
        let roots = std::iter::once(appdata.clone()).chain(self.container().map(Path::to_path_buf));
        for root in roots {
            if let Ok(rd) = std::fs::read_dir(&root) {
                for e in rd.flatten() {
                    if e.file_name().to_string_lossy().starts_with("Claude-") {
                        push(e.path());
                    }
                }
            }
        }
        out
    }

    /// 这个槽位的桌面端用量历史可能在哪几份文件里。
    ///
    /// **两条，不是一条**：`Claude` 那个联结点只指向**当前**槽位的资料目录，
    /// 别的槽位的历史在自己的 `Claude-<标签>` 里。只读前者的后果是非当前
    /// 槽位永远读不到实时样本，界面退回十几天前的缓存打「快照已过期」——
    /// 而数据其实是新的，只是在另一个目录。详见 `usage.rs` 文件头。
    ///
    /// 对当前槽位这两条会指到同一个文件，合并样本时由 `usage::dedupe` 收掉。
    pub fn history_files(&self, label: &str) -> Vec<PathBuf> {
        const HISTORY: &str = "plan-usage-history.json";
        self.desktop_links()
            .into_iter()
            .chain(self.desktop_dir(label))
            .map(|d| d.join(HISTORY))
            .collect()
    }
}

/// 槽位名的规矩。
///
/// 字母、数字（含中文）、`-` `_` `.`，最长 32 个字符，不能以点开头或结尾。
/// 冒号尤其不行 —— 托盘菜单的 id 拿冒号分段（`tray.rs`），名字里有冒号就会
/// 静默落到「什么都不做」那条分支上。
pub fn validate_label(label: &str) -> Result<()> {
    if label_ok(label) && label.chars().count() <= 32 {
        Ok(())
    } else {
        Err(GateError::Other(format!(
            "槽位名「{label}」不合规：只能用字母、数字、中文和 - _ .，最长 32 个字符，不能以点开头或结尾。"
        )))
    }
}

/// **已经在磁盘上**的槽位（切换、删除）：字符规矩同 [`validate_label`]，只是不卡 32 个字符。
///
/// 长度只该在起新名字时卡。老布局改名备份出来的 `claude-profile-backup-<时间戳 + 32 位>`
/// 按 [`clear_link`] 的意思就是要被当成一个槽位列出来的，名字 55 个字符 —— 原来切换、删除都先过
/// `validate_label`，于是这一行列在那里、却切不过去也删不掉（2026-09-25 查出）。
pub fn validate_existing_label(label: &str) -> Result<()> {
    if label_ok(label) {
        Ok(())
    } else {
        Err(GateError::Other(format!(
            "槽位名「{label}」不合规：只能用字母、数字、中文和 - _ .，不能以点开头或结尾。"
        )))
    }
}

fn label_ok(label: &str) -> bool {
    !label.is_empty()
        && label
            .chars()
            .all(|c| c.is_alphanumeric() || c == '-' || c == '_' || c == '.')
        && !label.starts_with('.')
        && !label.ends_with('.')
}

// ---------------------------------------------------------------- 联结点

/// 这个路径上是不是一个重解析点（联结点 / 符号链接）。
///
/// 直接读文件属性位，不走 `Path::is_symlink()` —— 后者认不认目录联结点
/// 取决于标准库对 reparse tag 的取舍，而这里必须问的是一个更朴素的问题：
/// 「它是不是一层壳，摘掉不会动到里面的东西」。
#[cfg(windows)]
fn is_reparse_point(meta: &std::fs::Metadata) -> bool {
    use std::os::windows::fs::MetadataExt;
    const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x0000_0400;
    meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0
}

#[cfg(not(windows))]
fn is_reparse_point(meta: &std::fs::Metadata) -> bool {
    meta.file_type().is_symlink()
}

/// 联结点指向哪里。不是联结点（或者根本不存在）就是 `None`。
fn junction_target(link: &Path) -> Option<PathBuf> {
    let meta = std::fs::symlink_metadata(link).ok()?;
    if !is_reparse_point(&meta) {
        return None;
    }
    std::fs::read_link(link).ok()
}

/// 建一个目录联结点。
#[cfg(windows)]
fn make_junction(link: &Path, target: &Path) -> Result<()> {
    if [link, target]
        .iter()
        .any(|p| p.to_string_lossy().contains(['%', '"', '\r', '\n']))
    {
        return Err(GateError::Other(
            "账户路径含不支持的命令字符，未更改指向".into(),
        ));
    }
    use std::os::windows::process::CommandExt;
    let mut cmd = crate::process::hidden_std(std::process::Command::new("cmd"));
    // 路径自己加引号，不交给标准库：不含空格、但含 & ^ 的用户名（比如 Tom&Jerry），
    // 标准库不会替它加引号，cmd 就会在 & 处把命令截成两条。
    // Windows 路径里不可能出现双引号，所以这样拼是安全的。/D 关掉注册表里的 AutoRun。
    cmd.raw_arg(format!(
        "/D /V:OFF /C mklink /J \"{}\" \"{}\"",
        link.display(),
        target.display()
    ));
    let out = cmd.output()?;
    if !out.status.success() {
        return Err(GateError::Other(format!(
            "建立联结点 {} → {} 失败：{}",
            link.display(),
            target.display(),
            String::from_utf8_lossy(&out.stderr).trim()
        )));
    }
    Ok(())
}

#[cfg(not(windows))]
fn make_junction(_link: &Path, _target: &Path) -> Result<()> {
    Err(GateError::Other("仅 Windows 支持".into()))
}

// ---------------------------------------------------------------- 读状态

/// 面板当前激活的槽位名。
pub fn active_label(r: &AccountRoots) -> Option<String> {
    let t = junction_target(&r.link())?;
    let name = t.file_name()?.to_string_lossy().to_string();
    let label = name.strip_prefix(PREFIX)?.to_string();
    r.slot_dir(&label).is_dir().then_some(label)
}

/// 面板当前激活的槽位**具体目录**。启动 Claude Code 时 `CLAUDE_CONFIG_DIR` 就设成它。
///
/// 返回具体目录而不是联结点，理由见文件头。没有激活槽位（没建过、联结点悬空）
/// 就是 `None` —— 那时候 Claude Code 用它自己的默认目录 `~\.claude`，界面上要说清楚。
pub fn active_slot_dir(r: &AccountRoots) -> Option<PathBuf> {
    active_label(r).map(|l| r.slot_dir(&l))
}

pub fn slots() -> Vec<Slot> {
    slots_in(&AccountRoots::current())
}

pub fn slots_in(r: &AccountRoots) -> Vec<Slot> {
    let Ok(rd) = std::fs::read_dir(&r.panel) else {
        return Vec::new();
    };
    let active = active_label(r);

    let mut out: Vec<Slot> = rd
        .filter_map(|e| e.ok())
        .filter(|e| e.path().is_dir())
        .filter_map(|e| {
            let name = e.file_name().into_string().ok()?;
            let label = name.strip_prefix(PREFIX)?.to_string();
            let dir = e.path();
            let profile = read_profile(&dir);
            let expiry = refresh_token_expiry(&dir);
            Some(Slot {
                active: active.as_deref() == Some(label.as_str()),
                logged_in: dir.join(".credentials.json").exists(),
                cli_days_left: expiry.map(days_from),
                account_uuid: profile
                    .as_ref()
                    .and_then(|v| v.get("accountUuid"))
                    .and_then(|v| v.as_str())
                    .map(String::from),
                email: profile.as_ref().and_then(|v| text_of(v, "emailAddress")),
                org_name: profile
                    .as_ref()
                    .and_then(|v| text_of(v, "organizationName")),
                expires_at: expiry.and_then(local_stamp),
                dir: dir.display().to_string(),
                desktop_dir: r.desktop_dir(&label).map(|d| d.display().to_string()),
                plan: profile.as_ref().and_then(plan_of),
                billing: profile.as_ref().and_then(billing_of),
                plan_fetched_at: profile.as_ref().and_then(fetched_at_of),
                desktop_profile: r.desktop_dir(&label).is_some_and(|d| d.is_dir()),
                usage: usage::for_slot(
                    &r.history_files(&label),
                    &dir,
                    profile
                        .as_ref()
                        .and_then(|v| v.get("organizationUuid"))
                        .and_then(|v| v.as_str()),
                ),
                login_problem: None,
                label,
            })
        })
        .collect();
    out.sort_by(|a, b| a.label.cmp(&b.label));
    out
}

/// 桌面端现在归不归面板管、用的是哪个槽位的资料。
#[derive(Debug, Clone, Serialize, TS)]
#[ts(export)]
pub struct DesktopState {
    /// `%APPDATA%\Claude` 是联结点（面板在管）。是真目录或不存在就是 false。
    pub managed: bool,
    /// 指向的是 `Claude-<标签>` 时的那个标签。
    pub active: Option<String>,
}

pub fn desktop_state(r: &AccountRoots) -> DesktopState {
    // MSIX 版先看包里那个，再看 `%APPDATA%\Claude`（还没挪过去的旧布局也算面板在管）。
    for link in r.desktop_links() {
        if let Some(t) = junction_target(&link) {
            let name = t
                .file_name()
                .map(|n| n.to_string_lossy().to_string())
                .unwrap_or_default();
            // 文件系统不分大小写，前缀也别分。
            let active = name
                .get(..7)
                .filter(|p| p.eq_ignore_ascii_case("Claude-"))
                .map(|_| name[7..].to_string());
            return DesktopState {
                managed: true,
                active,
            };
        }
    }
    DesktopState {
        managed: false,
        active: None,
    }
}

/// `refreshTokenExpiresAt` 剩余天数。
///
/// **只看 refreshToken，不看 accessToken。** accessToken 8–12 小时过期是正常的，
/// 客户端自己拿 refreshToken 静默换新，用户无感 —— 因此故意不为它报警。
fn refresh_token_expiry(dir: &std::path::Path) -> Option<i64> {
    let text = std::fs::read_to_string(dir.join(".credentials.json")).ok()?;
    let v: serde_json::Value = serde_json::from_str(&text).ok()?;
    v.get("claudeAiOauth")?
        .get("refreshTokenExpiresAt")?
        .as_i64()
}

fn days_from(ms: i64) -> i64 {
    days_left(ms, chrono::Utc::now().timestamp_millis(), &chrono::Local)
}

/// 凭证还剩几天。**纯函数**，时区由调用方给（单测给固定时区）。
///
/// - 已经过了：**至少 −1**。界面据此写「凭证已过期」、按钮写「切换并重登」、当前槽位给「重新登录」；
/// - 还没过：按**本地日历**数 —— 今天到期是 0、明天是 1（跟界面上「今天到期」那句的意思一致）。
///
/// 原来是 `(到期 − 现在) / 一天`（2026-09-25 查出）：整数除法向零截断，过期不到 24 小时算出来是 0，
/// 界面写黄色的「今天到期」，按钮写「切换」，当前槽位显示「使用中」而不是「重新登录」；
/// 反过来 23 小时后（已经是明天）到期的也写成「今天到期」，跟详情页的到期日对不上。
fn days_left<Tz: chrono::TimeZone>(expiry_ms: i64, now_ms: i64, tz: &Tz) -> i64 {
    const DAY_MS: i64 = 86_400_000;
    if expiry_ms <= now_ms {
        return (expiry_ms - now_ms).div_euclid(DAY_MS).min(-1);
    }
    let day = |ms: i64| {
        chrono::DateTime::from_timestamp_millis(ms).map(|t| t.with_timezone(tz).date_naive())
    };
    match (day(expiry_ms), day(now_ms)) {
        (Some(e), Some(n)) => (e - n).num_days(),
        _ => (expiry_ms - now_ms) / DAY_MS,
    }
}

/// 毫秒时间戳 → 本地 `YYYY-MM-DD HH:MM`。
fn local_stamp(ms: i64) -> Option<String> {
    Some(
        chrono::DateTime::from_timestamp_millis(ms)?
            .with_timezone(&chrono::Local)
            .format("%Y-%m-%d %H:%M")
            .to_string(),
    )
}

/// 读本槽位的 `oauthAccount`。**纯文件读取，不发任何请求。**
fn read_profile(dir: &std::path::Path) -> Option<serde_json::Value> {
    let text = std::fs::read_to_string(dir.join(".claude.json")).ok()?;
    let v: serde_json::Value = serde_json::from_str(&text).ok()?;
    v.get("oauthAccount").cloned()
}

/// 套餐名。
///
/// 优先 `seatTier`（Team / Enterprise 席位才有值），退回 `organizationType`
/// （个人订阅是 `claude_pro` / `claude_max` 这种）。**认不出来就如实回原值**，
/// 不猜成 Pro —— 猜错了用户会以为自己买的是别的套餐。
fn plan_of(o: &serde_json::Value) -> Option<String> {
    let raw = o
        .get("seatTier")
        .and_then(|v| v.as_str())
        .filter(|s| !s.is_empty())
        .or_else(|| {
            o.get("organizationType")
                .and_then(|v| v.as_str())
                .filter(|s| !s.is_empty())
        })?;
    Some(pretty_plan(raw))
}

pub fn pretty_plan(raw: &str) -> String {
    match raw {
        "claude_pro" => "Claude Pro".into(),
        "claude_max" => "Claude Max".into(),
        "claude_team" => "Claude Team".into(),
        "claude_enterprise" => "Claude Enterprise".into(),
        "claude_free" => "免费版".into(),
        // 认不出来就原样显示，不猜。
        other => other.to_string(),
    }
}

fn billing_of(o: &serde_json::Value) -> Option<String> {
    let raw = o
        .get("billingType")
        .and_then(|v| v.as_str())
        .filter(|s| !s.is_empty())?;
    Some(pretty_billing(raw))
}

pub fn pretty_billing(raw: &str) -> String {
    match raw {
        "google_play_subscription" => "Google Play 订阅".into(),
        "apple_subscription" => "App Store 订阅".into(),
        "stripe_subscription" => "信用卡订阅".into(),
        other => other.to_string(),
    }
}

/// `profileFetchedAt` 是毫秒时间戳。界面上要标出来 —— 这是缓存，可能过期。
fn fetched_at_of(o: &serde_json::Value) -> Option<String> {
    local_stamp(o.get("profileFetchedAt")?.as_i64()?)
}

/// `oauthAccount` 里的一个字符串字段，空串当没有。
///
/// ⛔ **不许拿它去读 `organizationRateLimitTier` / `userRateLimitTier`。**
/// 理由见 `PLAN_CAVEAT` 上面那段，`plan_reading_never_touches_rate_limit_fields`
/// 那条测试钉着。
fn text_of(o: &serde_json::Value, key: &str) -> Option<String> {
    o.get(key)
        .and_then(|v| v.as_str())
        .filter(|s| !s.is_empty())
        .map(String::from)
}

// ---------------------------------------------------------------- 新建

#[derive(Debug, Clone, Serialize, TS)]
#[ts(export)]
pub struct CreateOutcome {
    pub label: String,
    /// 原来一个激活槽位都没有，这个新槽位直接成了当前的。
    pub activated: bool,
    pub notes: Vec<String>,
}

/// 新建一个空槽位。**不复制任何凭证** —— 新槽位要在里面登录一次。
///
/// 为什么不从 `~\.claude` 把现成的登录「导入」进来：复制凭证就是又造一份
/// 同样的 refresh token，正是文件头那条「凭证只留一份」要消灭的局面；
/// 挪走则会把直接敲 `claude` 用的默认目录登出。
///
/// 原来没有任何激活槽位时，新槽位直接成为当前的（面板与桥接两处指向它，
/// 桌面端不动）。那不算「切换账户」：之前面板启动的 Claude Code 用的是默认目录，
/// 没有别的槽位被切走。
pub fn create_slot(r: &AccountRoots, label: &str) -> Result<CreateOutcome> {
    validate_label(label)?;
    let dir = r.slot_dir(label);
    if std::fs::symlink_metadata(&dir).is_ok() {
        return Err(GateError::Other(format!("槽位 {label} 已经存在")));
    }
    std::fs::create_dir_all(&dir)?;

    let mut notes = Vec::new();
    let activated = active_label(r).is_none();
    if activated {
        notes.extend(transaction::switch(r, label, DesktopMode::Keep)?.notes);
    }
    Ok(CreateOutcome {
        label: label.to_string(),
        activated,
        notes,
    })
}

// ---------------------------------------------------------------- 删除

#[derive(Debug, Clone, Serialize, TS)]
#[ts(export)]
pub struct DeleteOutcome {
    pub label: String,
    /// 真的删掉了哪几个目录。界面照它报数，不照请求报数。
    pub removed: Vec<String>,
    pub notes: Vec<String>,
}

/// 删掉一个槽位。**不可恢复** —— 那个账户在这台机器上要重新登录一次。
///
/// # ⛔ 当前激活的槽位一律拒删
///
/// 不是「谨慎」，是没人收拾得了后面那摊：删掉目录之后 `claude-profile`
/// 那个联结点就悬在半空，而全项目**没有任何东西**会去修它 ——
/// [`active_label`] 只是 `is_dir()` 一查回 `None`，于是下一次启动
/// Claude Code 不设 `CLAUDE_CONFIG_DIR`，安安静静退回默认目录
/// `~\.claude`。症状是「我明明有账户，一开就让我登录」，
/// 而界面上什么都没报 —— 那正是 §7.26 那个坑的形态。
///
/// 要删它就先切到别的槽位去，那条路会把三处指向一起换好。
///
/// # 桌面端资料跟不跟着删
///
/// `drop_desktop` 为真时连 `%APPDATA%\Claude-<标签>` 一起删。**默认应该跟着删**：
/// 留下的话，以后建一个同名槽位会静默继承这一份旧的桌面端身份 ——
/// 新槽位是空的、桌面端却还登着上一个人，两边对不上而没有任何提示。
///
/// 这个函数只删目录，不关进程、不动别的槽位、不碰凭证以外的任何东西。
/// 清场与否由调用方决定 —— 删的是非当前槽位，正在跑的会话钉在别的目录上
/// （`CLAUDE_CONFIG_DIR` 是具体目录，见文件头），不受影响。
pub fn delete_slot(r: &AccountRoots, label: &str, drop_desktop: bool) -> Result<DeleteOutcome> {
    validate_existing_label(label)?;
    let dir = r.slot_dir(label);
    if !dir.is_dir() {
        return Err(GateError::Other(format!("槽位 {label} 不存在")));
    }
    if active_label(r).as_deref() == Some(label) {
        return Err(GateError::Other(format!(
            "{label} 是当前账户，删不了。请先切换到另一个账户，再回来删它。"
        )));
    }
    // ⛔ **「当前」有两个，不是一个。** 面板的当前槽位是 `claude-profile` 指向谁，
    // 桌面端的是 `%APPDATA%\Claude` 指向谁 —— 两者**故意可以分开**
    // （`DesktopMode::Keep` 就是让它们分开的那一档）。
    //
    // 只挡前者的后果：面板在 A、桌面端在 B 时删 B 会被放行，
    // `%APPDATA%\Claude-B` 被删掉，而 `%APPDATA%\Claude` 那个联结点悬在半空 ——
    // 桌面端下次启动数据目录是空的，**界面上一个字都不报**。
    // 桌面端正开着时删除多半会因为文件占用而失败，但那是运气，不是防线。
    if desktop_state(r).active.as_deref() == Some(label) {
        return Err(GateError::Other(format!(
            "桌面端正用着 {label} 的资料，删不了。请先在切换对话框里把桌面端切到别的账户，再回来删它。"
        )));
    }

    let mut removed = Vec::new();
    let mut notes = Vec::new();
    // ⛔ 先改名、再删（2026-09-25）。`remove_dir_all` 不是原子的：里面有文件被占着（编辑器、索引、
    // 杀软）时它删到一半就停 —— 凭证可能已经没了、目录还在，而界面照着报错写「删除失败，槽位没有变动」。
    // 同一个目录底下改名是原子的：改名失败 = 真的一个文件都没动；改名成功之后槽位就不在列表里了
    // （暂存名不以 `claude-profile-` 开头），删不干净的只剩一个报得出路径的残留目录。
    let staged = r
        .panel
        .join(format!(".deleting-{label}-{}", crate::config_io::id()));
    // 被占着时退避重试约 3 秒，还不行就报出是谁占着（`archive_dir`，三家共用）。
    crate::archive_dir::move_dir(&dir, &staged).map_err(|e| {
        if crate::archive_dir::is_busy(&e) {
            e
        } else {
            GateError::Other(format!(
                "槽位 {label} 的目录改不了名（{e}），一个文件都没动。"
            ))
        }
    })?;
    removed.push(dir.display().to_string());
    if let Err(e) = std::fs::remove_dir_all(&staged) {
        notes.push(format!(
            "槽位已删除，但目录没删干净：{}（{e}）。里面是它剩下的文件，可以稍后手动删掉。",
            staged.display()
        ));
    }

    if drop_desktop {
        match r.desktop_dir(label) {
            Some(d) if d.is_dir() => {
                // 桌面端那份删不掉不该让整个删除失败 —— 槽位本体已经没了，
                // 报一句让使用者知道那里还剩什么，比回滚一个删不回来的目录诚实。
                match std::fs::remove_dir_all(&d) {
                    Ok(()) => removed.push(d.display().to_string()),
                    Err(e) => notes.push(format!(
                        "槽位已删除，但桌面端资料 {} 没删掉（{e}）。它可能正开着。",
                        d.display()
                    )),
                }
            }
            _ => {}
        }
    } else if r.desktop_dir(label).is_some_and(|d| d.is_dir()) {
        notes.push(format!(
            "桌面端资料 Claude-{label} 保留着。以后建同名槽位会接着用这一份。"
        ));
    }

    Ok(DeleteOutcome {
        label: label.to_string(),
        removed,
        notes,
    })
}

// ---------------------------------------------------------------- 切换

/// 桌面端这次跟不跟着切。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DesktopMode {
    /// `Claude-<标签>` 在就跟着切，不在就不动。托盘、档案、快照回滚走这一档。
    Auto,
    /// 跟着切；`Claude-<标签>` 不在就建一份空白的（桌面端要重新登录）。
    Follow,
    /// 这次不动桌面端。
    Keep,
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct SwitchOutcome {
    /// 这次动了哪几处指向，给人看的。
    pub switched: Vec<String>,
    /// 顺带发生的事（改名备份、新建空白资料……），给人看、也写日志。
    pub notes: Vec<String>,
}

/// 桌面端那一侧要做什么。先算好，再动手 —— 算的阶段不碰文件系统里的任何东西。
struct DesktopPlan {
    link: PathBuf,
    target: PathBuf,
    /// `Claude-<标签>` 还不存在，要新建空白的。
    create: bool,
    /// `link` 上现在是真目录：先改名成这个，才能换成联结点。
    adopt_to: Option<PathBuf>,
    /// MSIX 版：真实 `%APPDATA%\Claude` 上的东西要先挪开（文件头）。
    /// `(那个位置, 真目录时存成什么)`；联结点只拆壳，第二项是 `None`。
    legacy: Option<(PathBuf, Option<PathBuf>)>,
    /// 只挪开 `legacy`，`link` 不动（包里已经有桌面端一直在用的那份了）。
    keep_link: bool,
}

fn plan_desktop(
    r: &AccountRoots,
    label: &str,
    mode: DesktopMode,
    from: Option<&str>,
) -> Option<DesktopPlan> {
    let (link, target) = (r.desktop_link()?, r.desktop_dir(label)?);
    let exists = target.is_dir();
    let follow = match mode {
        DesktopMode::Keep => false,
        DesktopMode::Auto => exists,
        DesktopMode::Follow => true,
    };
    if !follow {
        return None;
    }
    let legacy = r.msix_legacy();
    if legacy.is_none()
        && junction_target(&link).is_some_and(|t| crate::install::inventory::same_path(&t, &target))
    {
        return None; // 已经指着它了
    }
    // 真目录 = 桌面端还没交给面板管过。它就是使用者一直在用的那份资料，
    // 存成「切走之前那个槽位」的桌面端资料；那个名字被占了（或者已经分给了另一份）才退回备份名。
    let from_dir = from.and_then(|f| r.desktop_dir(f));
    let adopt = |at: &Path, taken: Option<&Path>| -> Option<PathBuf> {
        is_real_dir(at).then(|| {
            from_dir
                .clone()
                .filter(|d| std::fs::symlink_metadata(d).is_err())
                .filter(|d| !taken.is_some_and(|t| crate::install::inventory::same_path(t, d)))
                .unwrap_or_else(|| {
                    at.with_file_name(format!("Claude-backup-{}", crate::config_io::id()))
                })
        })
    };
    // MSIX 版：`%APPDATA%\Claude` 上的先挪（它是使用者原来用的那份），再看包里那个位置。
    let legacy = legacy.map(|old| {
        let to = adopt(&old, None);
        (old, to)
    });
    let legacy_to = legacy.as_ref().and_then(|(_, to)| to.clone());
    let adopt_to = adopt(&link, legacy_to.as_deref());
    // 真目录恰好就存成了目标（切的就是它原来那个槽位）时，不算「新建空白」。
    let create = !exists
        && ![legacy_to.as_deref(), adopt_to.as_deref()]
            .into_iter()
            .flatten()
            .any(|a| crate::install::inventory::same_path(a, &target));
    Some(DesktopPlan {
        link,
        target,
        create,
        adopt_to,
        legacy,
        keep_link: false,
    })
}

fn is_real_dir(p: &Path) -> bool {
    std::fs::symlink_metadata(p).is_ok_and(|m| !is_reparse_point(&m) && m.is_dir())
}

/// MSIX 版：真实 `%APPDATA%\Claude` 上是面板以前建的联结点时，把它挪进包的私有 Roaming，**指向不变**。
///
/// 那里是真目录（没交给面板管过）就不动：MSIX 版在已有的真目录里原地读写，没有问题。
/// 包里那个位置已经有东西时（桌面端一直在用的其实是它 —— 两处都有时读写走包里那个），
/// 只拆旧的；旧联结点指向的目录没了也只拆旧的，不替它建一个空的出来。
fn plan_migration(r: &AccountRoots) -> Option<DesktopPlan> {
    let old = r.msix_legacy()?;
    let pointed = junction_target(&old)?;
    let link = r.desktop_link()?;
    let keep_link = std::fs::symlink_metadata(&link).is_ok() || !pointed.is_dir();
    Some(DesktopPlan {
        link,
        target: pointed,
        create: false,
        adopt_to: None,
        legacy: Some((old, None)),
        keep_link,
    })
}

/// 桌面端从 MSIX 版退回旧装法（Squirrel）之后（2026-12-10）：包里那个「当前」联结点跟着包一起没了，
/// 真实 `%APPDATA%\Claude` 也空着 —— 旧装法的桌面端会当成新装，在那里建一份空资料、要求重新登录。
/// 这时把联结点建回桌面端原来用的那个槽位目录：上次记下的（[`remember_desktop_target`]），
/// 没记下就用面板当前槽位的桌面端资料；那个目录得真的在，不替它建空的。
///
/// `%APPDATA%\Claude` 上已经有东西（联结点或真目录）、MSIX 版还在时都不动。
fn plan_restore(r: &AccountRoots) -> Option<DesktopPlan> {
    if r.container().is_some() {
        return None;
    }
    let link = r.legacy_desktop_link()?;
    if std::fs::symlink_metadata(&link).is_ok() {
        return None;
    }
    let target = remembered_desktop_target(r).or_else(|| {
        active_label(r)
            .and_then(|l| r.desktop_dir(&l))
            .filter(|d| d.is_dir())
    })?;
    Some(DesktopPlan {
        link,
        target,
        create: false,
        adopt_to: None,
        legacy: None,
        keep_link: false,
    })
}

/// 记桌面端「当前」联结点指向哪个槽位目录的那个文件。
fn desktop_memo(r: &AccountRoots) -> PathBuf {
    r.panel.join("desktop-slot.txt")
}

/// 看一眼桌面端「当前」联结点指向哪，记下来（变了才写）。MSIX 版卸掉之后包里的联结点跟着没了，
/// 只能靠这份记录知道它原来用的是哪个槽位（[`plan_restore`]）。
fn remember_desktop_target(r: &AccountRoots) {
    let Some(target) = r
        .desktop_link()
        .and_then(|l| junction_target(&l))
        .filter(|t| t.is_dir())
    else {
        return;
    };
    let text = target.to_string_lossy().to_string();
    let path = desktop_memo(r);
    if crate::config_io::read_optional(&path)
        .ok()
        .flatten()
        .is_some_and(|b| b == text.as_bytes())
    {
        return;
    }
    let _ = crate::config_io::replace(&path, Some(text.as_bytes()));
}

/// 上次记下的桌面端槽位目录。只认 `%APPDATA%\Claude-*` 下、现在还在的目录 —— 记录被改坏了也不会指到别处去。
fn remembered_desktop_target(r: &AccountRoots) -> Option<PathBuf> {
    let bytes = crate::config_io::read_optional(&desktop_memo(r)).ok()??;
    let p = PathBuf::from(String::from_utf8(bytes).ok()?.trim());
    let appdata = r.appdata.as_ref()?;
    let ok = p
        .parent()
        .is_some_and(|parent| crate::install::inventory::same_path(parent, appdata))
        && p.file_name()
            .is_some_and(|n| n.to_string_lossy().starts_with("Claude-"))
        && p.is_dir();
    ok.then_some(p)
}

/// 切换激活槽位：Claude Code、酒馆桥接、桌面端三处指向一起换。
///
/// **只在用户手动点击时调用。不要给它加任何自动调用点** —— 加了就变成
/// 自动轮换账户，直接踩政策线。
///
/// # 前提：调用之前已经把全部 Claude 关掉了
///
/// v0.9.0 起「切换账户」的语义是**先清场再切**：调用方（`lib.rs::accounts_switch`、
/// 托盘、`profile_apply`）在进来之前已经 `killswitch::execute()` 收掉了全部正在跑的
/// Claude（桌面端也在内）。所以这里不再检查「桌面端开着吗」—— 它已经关了。
/// 在一个跑着的桌面端脚下换它的资料目录会把两个账户的东西搅在一起，而清场恰好消除了这件事。
///
/// 要么全换，要么都不换：中途哪一步失败，已经换过的指向会还原回去，
/// 报错文案才能如实说「槽位没有变动」。
pub fn switch_in(r: &AccountRoots, label: &str, mode: DesktopMode) -> Result<SwitchOutcome> {
    transaction::switch(r, label, mode)
}
/// 启动时结清没做完的账户切换。返回**结不清的那几条**（路径 + 原因），
/// 由 `startup` 交给恢复页显示，不再直接把面板拦在门外。
/// MSIX 版桌面端：把面板以前建在 `%APPDATA%\Claude` 上的联结点挪进包的私有 Roaming（文件头），
/// **指向不变** —— 这不是换账户，用的还是原来那个槽位的资料。反方向（退回旧装法、包里的联结点跟着包没了）
/// 在 `%APPDATA%\Claude` 建回去（[`plan_restore`]）。顺手记下桌面端当前指向哪（[`remember_desktop_target`]）。
/// 返回给人看的一句话，没什么可做的就是 `None`。
///
/// # 前提：桌面端没开着
///
/// 调用方（面板启动时、起桌面端之前）先用 `killswitch::desktop_running` 确认过；开着就别调。
/// 中途失败照切换的规矩整份还原（同一套恢复记录）。
pub fn repair_desktop_link() -> Result<Option<String>> {
    let r = AccountRoots::current();
    let out = transaction::repair(&r)?;
    if let Some(n) = &out {
        crate::audit::write(n);
    }
    remember_desktop_target(&r);
    Ok(out)
}

pub fn recover_switches() -> Result<Vec<(PathBuf, String)>> {
    transaction::recover(&AccountRoots::current().panel)
}

/// 清掉结清已久的账户切换记录。见 `transaction::retain`。
pub fn retain_switches(cutoff: std::time::SystemTime) -> Result<Vec<String>> {
    transaction::retain(&AccountRoots::current().panel, cutoff)
}

/// 档案应用与快照回滚走的切换：桌面端有自己的资料就跟着切，没有就不动。
///
/// **前提同 [`switch_in`]：调用方已经清场。** 这两条路在 `lib.rs` 的命令层
/// 先 `clear_before_account_change`（要换号才关全部 Claude）再调到这里。
pub fn preflight_switch(label: &str) -> Result<()> {
    validate_existing_label(label)?;
    let target = AccountRoots::current().slot_dir(label);
    if !target.is_dir() {
        return Err(GateError::NotFound(target.display().to_string()));
    }
    Ok(())
}
pub fn switch(label: &str) -> Result<SwitchOutcome> {
    let out = switch_in(&AccountRoots::current(), label, DesktopMode::Auto)?;
    log_outcome(label, &out);
    // ⚠ 让会话内门禁跟到新槽位这一步**不在这里** —— 它在
    // `usecase::account_ops::switch`。理由见那个模块的文件头：
    // 放在这里会让 accounts 反过来依赖 gate。**别把它加回来**，
    // 也别绕过 account_ops 直接调本函数。
    Ok(out)
}

/// 面板对话框与托盘走的切换。对话框由使用者勾选（`Follow` / `Keep`）；托盘没有复选框，
/// 用 `Auto` —— 等于那个复选框的默认值（这个槽位有自己的桌面端资料才跟）。
///
/// **前提同 [`switch_in`]：调用方已经清场**（`lib.rs::clear_for_switch`，失败就不许调到这里）。
pub fn switch_with(label: &str, mode: DesktopMode) -> Result<SwitchOutcome> {
    preflight_switch(label)?;
    let out = switch_in(&AccountRoots::current(), label, mode)?;
    log_outcome(label, &out);
    Ok(out)
}

fn log_outcome(label: &str, out: &SwitchOutcome) {
    for n in &out.notes {
        crate::audit::write(n);
    }
    crate::audit::write(&format!(
        "账户槽位切换为 {label}（{}）",
        out.switched.join("，")
    ));
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 槽位显示名：有邮箱就「邮箱 - 命名」，没有就只剩命名。
    ///
    /// **空字符串也算没有** —— 官方客户端写过空值、或者槽位还没登录时会拿到它，
    /// 显示成「 - NEW1」比不改还糟。
    #[test]
    fn a_slot_shows_its_email_first_and_falls_back_to_the_nickname() {
        assert_eq!(
            display_name(Some("someone@example.com"), "NEW1"),
            "someone@example.com - NEW1"
        );
        assert_eq!(display_name(None, "NEW1"), "NEW1");
        assert_eq!(display_name(Some(""), "NEW1"), "NEW1");
        assert_eq!(display_name(Some("   "), "NEW1"), "NEW1");
        // 命名本身是空的（理论上建不出来）也不许拼出一个只有分隔符的名字。
        assert_eq!(display_name(None, ""), "");
    }

    /// 一台临时的假机器：面板根、桥接根、%APPDATA%。结束时整棵删掉。
    struct Machine {
        base: PathBuf,
        roots: AccountRoots,
    }

    impl Machine {
        fn new(tag: &str, with_bridge: bool) -> Self {
            let base = std::env::temp_dir().join(format!(
                "qbgate-accounts-{tag}-{}-{}",
                std::process::id(),
                chrono::Local::now().format("%H%M%S%f")
            ));
            let _ = std::fs::remove_dir_all(&base);
            let panel = base.join("ClaudeIpGate");
            let bridge = base.join("ClaudeTavernBridge");
            let appdata = base.join("Roaming");
            std::fs::create_dir_all(&panel).unwrap();
            std::fs::create_dir_all(&appdata).unwrap();
            if with_bridge {
                std::fs::create_dir_all(&bridge).unwrap();
            }
            Self {
                roots: AccountRoots {
                    panel,
                    bridge: with_bridge.then_some(bridge),
                    appdata: Some(appdata),
                    desktop_container: std::sync::OnceLock::from(None),
                },
                base,
            }
        }

        /// 装的是 MSIX 版桌面端的假机器：包的私有 Roaming 在 `<base>\Packages\Claude_test\LocalCache\Roaming`。
        fn new_msix(tag: &str) -> Self {
            let mut m = Self::new(tag, false);
            let c = m.base.join(r"Packages\Claude_test\LocalCache\Roaming");
            std::fs::create_dir_all(&c).unwrap();
            m.roots.desktop_container = std::sync::OnceLock::from(Some(c));
            m
        }

        fn container(&self) -> PathBuf {
            self.roots.container().unwrap().to_path_buf()
        }

        fn slot(&self, label: &str, cred: Option<&str>) -> PathBuf {
            let d = self.roots.slot_dir(label);
            std::fs::create_dir_all(&d).unwrap();
            if let Some(c) = cred {
                std::fs::write(d.join(".credentials.json"), c).unwrap();
            }
            d
        }

        fn appdata(&self) -> PathBuf {
            self.roots.appdata.clone().unwrap()
        }

        fn bridge(&self) -> PathBuf {
            self.roots.bridge.clone().unwrap()
        }
    }

    impl Drop for Machine {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.base);
        }
    }

    fn points_at(link: &Path, want: &Path) -> bool {
        junction_target(link).is_some_and(|t| crate::install::inventory::same_path(&t, want))
    }

    #[test]
    fn expired_slot_is_still_switchable() {
        // 回归测试：logged_in 只看文件在不在，与到期天数无关。
        // 合并这两件事会导致凭证过期后切不过去，也就没法重新登录。
        let s = Slot {
            label: "main".into(),
            active: false,
            logged_in: true,
            cli_days_left: Some(-3),
            account_uuid: None,
            email: None,
            org_name: None,
            expires_at: None,
            dir: String::new(),
            desktop_dir: None,
            plan: None,
            billing: None,
            plan_fetched_at: None,
            usage: None,
            desktop_profile: false,
            login_problem: None,
        };
        assert!(s.logged_in, "过期不得影响可切换性");
        assert!(s.cli_days_left.is_some_and(|d| d < 0));
    }

    #[test]
    fn plan_prefers_seat_tier_then_org_type() {
        // Team / Enterprise 席位有 seatTier，个人订阅只有 organizationType。
        let team =
            serde_json::json!({ "seatTier": "claude_team", "organizationType": "claude_pro" });
        assert_eq!(plan_of(&team).as_deref(), Some("Claude Team"));

        let personal = serde_json::json!({ "seatTier": "", "organizationType": "claude_pro" });
        assert_eq!(plan_of(&personal).as_deref(), Some("Claude Pro"));

        // 两个都没有就是 None，不许猜一个出来。
        assert_eq!(plan_of(&serde_json::json!({})), None);
        assert_eq!(
            plan_of(&serde_json::json!({ "seatTier": "", "organizationType": "" })),
            None
        );
    }

    #[test]
    fn unknown_plan_is_shown_as_is_not_guessed() {
        // 认不出来的套餐原样显示。猜成 Pro 会让用户以为买错了东西。
        assert_eq!(pretty_plan("claude_something_new"), "claude_something_new");
        assert_eq!(pretty_billing("some_new_channel"), "some_new_channel");
    }

    #[test]
    fn plan_reading_never_touches_rate_limit_fields() {
        // 政策边界：字段名里带 rateLimit 的一律不读。
        let o = serde_json::json!({
            "organizationType": "claude_pro",
            "organizationRateLimitTier": "default_claude_ai",
            "userRateLimitTier": "tier_x"
        });
        let plan = plan_of(&o).unwrap();
        assert_eq!(plan, "Claude Pro");
        assert!(!plan.contains("default_claude_ai"));
        assert!(!plan.contains("tier_x"));
    }

    /// 上面那条只管 `plan_of`。0.20.0 给 `Slot` 加了邮箱、组织名、到期时刻，
    /// 每加一个从 `oauthAccount` 读出来的字段，都是一次「顺手把限流档位
    /// 也带出去」的机会。所以这条钉的是**整个 Slot 序列化之后的文本**：
    /// 不管以后加什么字段，那两个值都不许出现在发给界面的 JSON 里。
    #[test]
    fn nothing_on_a_slot_ever_carries_a_rate_limit_tier() {
        let m = Machine::new("no-tier", false);
        let dir = m.slot("main", Some("{}"));
        std::fs::write(
            dir.join(".claude.json"),
            serde_json::json!({
                "oauthAccount": {
                    "organizationType": "claude_pro",
                    "emailAddress": "someone@example.com",
                    "organizationName": "Example Inc",
                    "organizationRateLimitTier": "default_claude_ai",
                    "userRateLimitTier": "tier_x"
                }
            })
            .to_string(),
        )
        .unwrap();

        let slots = slots_in(&m.roots);
        let json = serde_json::to_string(&slots).unwrap();
        assert!(json.contains("someone@example.com"), "邮箱该给：{json}");
        assert!(
            !json.contains("default_claude_ai"),
            "限流档位漏出去了：{json}"
        );
        assert!(!json.contains("tier_x"), "限流档位漏出去了：{json}");
        assert!(!json.contains("RateLimit"), "限流字段名漏出去了：{json}");
    }

    #[test]
    fn fetched_at_is_formatted_or_absent() {
        // profileFetchedAt 是毫秒时间戳。界面要标出来 —— 这是缓存，可能过期。
        let o = serde_json::json!({ "profileFetchedAt": 1788865933692i64 });
        let got = fetched_at_of(&o).expect("应当格式化出来");
        assert!(got.starts_with("20"), "格式不对：{got}");
        assert_eq!(fetched_at_of(&serde_json::json!({})), None);
    }

    #[test]
    fn labels_follow_the_rules() {
        for ok in ["main", "NEW1", "工作号", "a-b_c.d"] {
            assert!(validate_label(ok).is_ok(), "{ok}");
        }
        // 冒号会让托盘菜单的分发静默失效；路径分隔符会逃出槽位根。
        let long = "x".repeat(33);
        for bad in ["", "a:b", "a/b", r"a\b", ".x", "x.", "a b", long.as_str()] {
            assert!(validate_label(bad).is_err(), "{bad:?}");
        }
    }

    #[cfg(windows)]
    #[test]
    fn switching_points_code_and_bridge_at_the_same_concrete_dir() {
        let m = Machine::new("switch", true);
        let main = m.slot("main", Some("{}"));
        let new1 = m.slot("NEW1", Some("{}"));
        switch_in(&m.roots, "main", DesktopMode::Keep).unwrap();
        assert_eq!(
            active_slot_dir(&m.roots)
                .as_deref()
                .map(|d| crate::install::inventory::same_path(d, &main)),
            Some(true)
        );

        let out = switch_in(&m.roots, "NEW1", DesktopMode::Keep).unwrap();
        assert!(points_at(&m.roots.link(), &new1));
        // 桥接指向**面板的具体槽位目录**，不是它自己那边的 claude-profile-NEW1。
        assert!(points_at(&m.bridge().join(LINK), &new1));
        assert_eq!(
            std::fs::read_to_string(m.bridge().join("active-profile.txt")).unwrap(),
            "NEW1"
        );
        assert_eq!(out.switched.len(), 2, "{:?}", out.switched);
        assert_eq!(active_label(&m.roots).as_deref(), Some("NEW1"));
    }

    #[cfg(windows)]
    #[test]
    fn a_dangling_link_does_not_block_switching() {
        // §7.18：目标目录没了的联结点，exists() 回 false，旧代码就此切不过去。
        let m = Machine::new("dangling", false);
        let gone = m.slot("gone", None);
        let keep = m.slot("keep", None);
        make_junction(&m.roots.link(), &gone).unwrap();
        std::fs::remove_dir_all(&gone).unwrap();
        switch_in(&m.roots, "keep", DesktopMode::Keep).unwrap();
        assert!(points_at(&m.roots.link(), &keep));
    }

    #[cfg(windows)]
    #[test]
    fn switching_desktop_no_longer_checks_whether_it_is_running() {
        // v0.9.0：调用方进来之前已经清场（关掉全部 Claude，桌面端也在内），
        // 所以 switch_in 不再自己查「桌面端开着吗」，直接换。
        let m = Machine::new("desk-nogate", false);
        m.slot("main", None);
        m.slot("NEW1", None);
        std::fs::create_dir_all(m.appdata().join("Claude-NEW1")).unwrap();
        switch_in(&m.roots, "main", DesktopMode::Keep).unwrap();

        let out = switch_in(&m.roots, "NEW1", DesktopMode::Auto).unwrap();
        assert!(
            out.switched.iter().any(|s| s.starts_with("桌面端")),
            "{:?}",
            out.switched
        );
        assert!(points_at(
            &m.appdata().join("Claude"),
            &m.appdata().join("Claude-NEW1")
        ));
        assert_eq!(active_label(&m.roots).as_deref(), Some("NEW1"));
    }

    #[cfg(windows)]
    #[test]
    fn the_first_managed_desktop_switch_adopts_the_existing_profile() {
        // 桌面端从没交给面板管过（%APPDATA%\Claude 是真目录）。第一次切过去时，
        // 那份资料要存成「切走之前那个槽位」的，不能被改成一个找不回来的备份名。
        let m = Machine::new("adopt", false);
        m.slot("main", None);
        m.slot("work", None);
        switch_in(&m.roots, "main", DesktopMode::Keep).unwrap();
        let real = m.appdata().join("Claude");
        std::fs::create_dir_all(&real).unwrap();
        std::fs::write(real.join("marker"), "main 的桌面端资料").unwrap();

        let out = switch_in(&m.roots, "work", DesktopMode::Follow).unwrap();
        assert!(
            out.switched.iter().any(|s| s.starts_with("桌面端")),
            "{:?}",
            out.switched
        );
        assert_eq!(
            std::fs::read_to_string(m.appdata().join("Claude-main").join("marker")).unwrap(),
            "main 的桌面端资料"
        );
        assert!(points_at(&real, &m.appdata().join("Claude-work")));
        assert_eq!(desktop_state(&m.roots).active.as_deref(), Some("work"));

        // 切回去：main 的资料原样回来。
        switch_in(&m.roots, "main", DesktopMode::Auto).unwrap();
        assert!(real.join("marker").is_file());
        let slots = slots_in(&m.roots);
        assert!(slots.iter().all(|s| s.desktop_profile), "{slots:?}");
    }

    #[cfg(windows)]
    #[test]
    fn auto_mode_leaves_the_desktop_alone_when_the_slot_has_no_desktop_profile() {
        let m = Machine::new("auto", false);
        m.slot("main", None);
        let real = m.appdata().join("Claude");
        std::fs::create_dir_all(&real).unwrap();
        let out = switch_in(&m.roots, "main", DesktopMode::Auto).unwrap();
        assert_eq!(out.switched, vec!["Claude Code → main".to_string()]);
        let meta = std::fs::symlink_metadata(&real).unwrap();
        assert!(!is_reparse_point(&meta), "没有 Claude-main 时不许动桌面端");
    }

    /// 2026-12-10：MSIX 版桌面端经 `%APPDATA%\Claude` 上的联结点什么都存不下（文件头）。
    /// 不跟着切（`Keep`）也要把旧联结点挪进包里、指向不变；跟着切时包里那个改指，旧的不再出现。
    #[cfg(windows)]
    #[test]
    fn with_the_msix_desktop_the_link_lives_in_the_package_and_the_old_one_goes() {
        let m = Machine::new_msix("msix-switch");
        m.slot("main", None);
        m.slot("NEW1", None);
        let new1 = m.appdata().join("Claude-NEW1");
        std::fs::create_dir_all(&new1).unwrap();
        std::fs::write(new1.join("marker"), "NEW1 的桌面端资料").unwrap();
        let legacy = m.appdata().join("Claude");
        make_junction(&legacy, &new1).unwrap();
        assert_eq!(desktop_state(&m.roots).active.as_deref(), Some("NEW1"));

        let out = switch_in(&m.roots, "main", DesktopMode::Keep).unwrap();
        assert!(
            !out.switched.iter().any(|s| s.starts_with("桌面端")),
            "Keep 不换桌面端账户：{:?}",
            out.switched
        );
        assert!(
            std::fs::symlink_metadata(&legacy).is_err(),
            "旧联结点要拆掉"
        );
        let link = m.container().join("Claude");
        assert!(points_at(&link, &new1), "包里那个指向不变");
        assert_eq!(
            std::fs::read_to_string(new1.join("marker")).unwrap(),
            "NEW1 的桌面端资料",
            "槽位资料一个字节都不动"
        );
        assert_eq!(desktop_state(&m.roots).active.as_deref(), Some("NEW1"));
        assert!(m.roots.history_files("NEW1")[0].starts_with(&link));

        switch_in(&m.roots, "main", DesktopMode::Follow).unwrap();
        assert!(points_at(&link, &m.appdata().join("Claude-main")));
        assert!(std::fs::symlink_metadata(&legacy).is_err());
        assert_eq!(desktop_state(&m.roots).active.as_deref(), Some("main"));
        switch_in(&m.roots, "NEW1", DesktopMode::Auto).unwrap();
        assert!(link.join("marker").is_file());
    }

    /// 退回旧装法（2026-12-10）：MSIX 版没了、`%APPDATA%\Claude` 空着 → 按记录建回联结点，资料一个字节不动。
    #[cfg(windows)]
    #[test]
    fn back_from_msix_the_link_is_rebuilt_where_the_memo_points() {
        let m = Machine::new("back-memo", false);
        m.slot("NEW1", None);
        let ture = m.appdata().join("Claude-ture");
        std::fs::create_dir_all(&ture).unwrap();
        std::fs::write(ture.join("marker"), "ture 的桌面端资料").unwrap();
        std::fs::create_dir_all(m.appdata().join("Claude-NEW1")).unwrap();
        crate::config_io::replace(
            &desktop_memo(&m.roots),
            Some(ture.to_string_lossy().as_bytes()),
        )
        .unwrap();

        let note = transaction::repair(&m.roots)
            .unwrap()
            .expect("要建回联结点");
        assert!(note.contains("建回"), "{note}");
        let legacy = m.appdata().join("Claude");
        assert!(
            points_at(&legacy, &ture),
            "按记录指向原来那个槽位，而不是面板当前槽位"
        );
        assert_eq!(
            std::fs::read_to_string(legacy.join("marker")).unwrap(),
            "ture 的桌面端资料"
        );
        assert!(
            transaction::repair(&m.roots).unwrap().is_none(),
            "建好之后不再动"
        );
    }

    #[cfg(windows)]
    #[test]
    fn back_from_msix_without_a_memo_the_active_slot_is_used_if_its_profile_exists() {
        let m = Machine::new("back-active", false);
        let slot = m.slot("NEW1", None);
        make_junction(&m.roots.link(), &slot).unwrap();
        assert!(
            transaction::repair(&m.roots).unwrap().is_none(),
            "当前槽位没有桌面端资料：不替它建空的"
        );
        let new1 = m.appdata().join("Claude-NEW1");
        std::fs::create_dir_all(&new1).unwrap();
        transaction::repair(&m.roots)
            .unwrap()
            .expect("要建回联结点");
        assert!(points_at(&m.appdata().join("Claude"), &new1));
    }

    #[cfg(windows)]
    #[test]
    fn nothing_is_rebuilt_over_existing_data_while_msix_is_installed_or_from_a_bad_memo() {
        // `%APPDATA%\Claude` 是真目录（从没交给面板管过）：不动
        let m = Machine::new("back-real", false);
        let slot = m.slot("NEW1", None);
        make_junction(&m.roots.link(), &slot).unwrap();
        std::fs::create_dir_all(m.appdata().join("Claude-NEW1")).unwrap();
        std::fs::create_dir_all(m.appdata().join("Claude")).unwrap();
        assert!(transaction::repair(&m.roots).unwrap().is_none());

        // MSIX 版还在：这是正方向的事，反方向不插手
        let m = Machine::new_msix("back-msix");
        std::fs::create_dir_all(m.appdata().join("Claude-NEW1")).unwrap();
        crate::config_io::replace(
            &desktop_memo(&m.roots),
            Some(m.appdata().join("Claude-NEW1").to_string_lossy().as_bytes()),
        )
        .unwrap();
        assert!(plan_restore(&m.roots).is_none());

        // 记录被改成 %APPDATA% 以外的地方：不认
        let m = Machine::new("back-badmemo", false);
        let outside = m.base.join("elsewhere").join("Claude-x");
        std::fs::create_dir_all(&outside).unwrap();
        crate::config_io::replace(
            &desktop_memo(&m.roots),
            Some(outside.to_string_lossy().as_bytes()),
        )
        .unwrap();
        assert!(remembered_desktop_target(&m.roots).is_none());
        assert!(plan_restore(&m.roots).is_none());
    }

    #[cfg(windows)]
    #[test]
    fn the_desktop_target_is_remembered_from_the_current_link() {
        let m = Machine::new_msix("memo");
        let new1 = m.appdata().join("Claude-NEW1");
        std::fs::create_dir_all(&new1).unwrap();
        make_junction(&m.container().join("Claude"), &new1).unwrap();
        remember_desktop_target(&m.roots);
        assert_eq!(remembered_desktop_target(&m.roots), Some(new1.clone()));
    }

    /// MSIX 版、桌面端没交给面板管过（`%APPDATA%\Claude` 是真目录）：不跟着切时原地不动；
    /// 第一次跟着切时那份资料存成切走之前那个槽位的，`%APPDATA%\Claude` 不再留东西。
    #[cfg(windows)]
    #[test]
    fn with_the_msix_desktop_an_unmanaged_profile_is_adopted_not_left_behind() {
        let m = Machine::new_msix("msix-adopt");
        m.slot("main", None);
        m.slot("work", None);
        switch_in(&m.roots, "main", DesktopMode::Keep).unwrap();
        let real = m.appdata().join("Claude");
        std::fs::create_dir_all(&real).unwrap();
        std::fs::write(real.join("marker"), "main 的桌面端资料").unwrap();

        switch_in(&m.roots, "main", DesktopMode::Keep).unwrap();
        assert!(is_real_dir(&real), "真目录原地读写没问题，不跟着切时不动");
        assert_eq!(transaction::repair(&m.roots).unwrap(), None);

        let out = switch_in(&m.roots, "work", DesktopMode::Follow).unwrap();
        assert!(
            out.switched.iter().any(|s| s.starts_with("桌面端")),
            "{:?}",
            out.switched
        );
        assert_eq!(
            std::fs::read_to_string(m.appdata().join("Claude-main").join("marker")).unwrap(),
            "main 的桌面端资料"
        );
        assert!(std::fs::symlink_metadata(&real).is_err());
        let link = m.container().join("Claude");
        assert!(points_at(&link, &m.appdata().join("Claude-work")));
        switch_in(&m.roots, "main", DesktopMode::Auto).unwrap();
        assert!(link.join("marker").is_file());
    }

    /// 启动面板 / 起桌面端之前的修复：只挪一次，第二次没什么可挪。
    #[cfg(windows)]
    #[test]
    fn repairing_moves_the_old_link_into_the_package_once() {
        let m = Machine::new_msix("msix-repair");
        let new1 = m.appdata().join("Claude-NEW1");
        std::fs::create_dir_all(&new1).unwrap();
        let legacy = m.appdata().join("Claude");
        make_junction(&legacy, &new1).unwrap();
        let note = transaction::repair(&m.roots).unwrap();
        assert!(note.is_some_and(|n| n.contains("Claude-NEW1")));
        assert!(std::fs::symlink_metadata(&legacy).is_err());
        assert!(points_at(&m.container().join("Claude"), &new1));
        assert_eq!(transaction::repair(&m.roots).unwrap(), None);
    }

    /// 包里已经有一份（两处都有时桌面端读写走包里那个）：只拆旧的，不动包里那份。
    #[cfg(windows)]
    #[test]
    fn repairing_keeps_what_the_package_already_has() {
        let m = Machine::new_msix("msix-repair-keep");
        let new1 = m.appdata().join("Claude-NEW1");
        std::fs::create_dir_all(&new1).unwrap();
        make_junction(&m.appdata().join("Claude"), &new1).unwrap();
        let inside = m.container().join("Claude");
        std::fs::create_dir_all(&inside).unwrap();
        std::fs::write(inside.join("marker"), "包里那份").unwrap();
        transaction::repair(&m.roots).unwrap();
        assert!(std::fs::symlink_metadata(m.appdata().join("Claude")).is_err());
        assert!(is_real_dir(&inside) && inside.join("marker").is_file());
    }

    #[cfg(windows)]
    // -------------------------------------------------- 删除槽位（0.20.0）

    /// ⛔ 删当前槽位会留下一个悬空的 `claude-profile`，而没有任何东西会去修它
    /// —— 下一次启动就安安静静退回 `~\.claude`，界面上什么都不报。
    #[test]
    fn the_active_slot_cannot_be_deleted() {
        let m = Machine::new("del-active", true);
        create_slot(&m.roots, "main").unwrap();
        create_slot(&m.roots, "work").unwrap();
        assert_eq!(active_label(&m.roots).as_deref(), Some("main"));

        let err = delete_slot(&m.roots, "main", true).unwrap_err().to_string();
        assert!(err.contains("当前账户"), "报错要说清为什么：{err}");
        assert!(
            m.roots.slot_dir("main").is_dir(),
            "拒绝之后一个字节都不许动"
        );
        assert!(points_at(&m.roots.link(), &m.roots.slot_dir("main")));
    }

    /// ⛔ 「当前」有两个。面板在 main、桌面端在 work 时，work 也删不得 ——
    /// 删了它 `%APPDATA%\Claude` 就悬空，桌面端下次启动数据目录是空的，
    /// 而界面上一个字都不报。
    #[test]
    fn a_slot_the_desktop_is_using_cannot_be_deleted_either() {
        let m = Machine::new("del-desktop-active", false);
        create_slot(&m.roots, "main").unwrap();
        create_slot(&m.roots, "work").unwrap();

        // 桌面端指到 work（面板仍然在 main）。
        let target = m.roots.desktop_dir("work").unwrap();
        std::fs::create_dir_all(&target).unwrap();
        make_junction(&m.appdata().join("Claude"), &target).unwrap();
        assert_eq!(desktop_state(&m.roots).active.as_deref(), Some("work"));
        assert_eq!(active_label(&m.roots).as_deref(), Some("main"));

        let err = delete_slot(&m.roots, "work", true).unwrap_err().to_string();
        assert!(err.contains("桌面端"), "报错要说清是哪个「当前」：{err}");
        assert!(
            m.roots.slot_dir("work").is_dir(),
            "拒绝之后一个字节都不许动"
        );
        assert!(target.is_dir());
    }

    #[test]
    fn deleting_a_slot_takes_its_desktop_profile_when_asked() {
        let m = Machine::new("del-desktop", false);
        create_slot(&m.roots, "main").unwrap();
        create_slot(&m.roots, "work").unwrap();
        let desktop = m.roots.desktop_dir("work").unwrap();
        std::fs::create_dir_all(&desktop).unwrap();
        std::fs::write(desktop.join("config.json"), "{}").unwrap();

        let out = delete_slot(&m.roots, "work", true).unwrap();
        assert!(!m.roots.slot_dir("work").exists());
        assert!(!desktop.exists(), "跟着删的那一档要真的删掉");
        assert_eq!(out.removed.len(), 2);
        // 当前槽位一点没动。
        assert!(m.roots.slot_dir("main").is_dir());
        assert_eq!(active_label(&m.roots).as_deref(), Some("main"));
    }

    /// 不跟着删也行，但**必须说出来**：以后建同名槽位会接着用那一份，
    /// 新槽位是空的、桌面端却还登着上一个人，两边对不上而没有提示。
    #[test]
    fn keeping_the_desktop_profile_is_reported_not_silent() {
        let m = Machine::new("del-keep", false);
        create_slot(&m.roots, "main").unwrap();
        create_slot(&m.roots, "work").unwrap();
        let desktop = m.roots.desktop_dir("work").unwrap();
        std::fs::create_dir_all(&desktop).unwrap();

        let out = delete_slot(&m.roots, "work", false).unwrap();
        assert!(desktop.is_dir());
        assert_eq!(out.removed.len(), 1);
        assert!(
            out.notes.iter().any(|n| n.contains("保留")),
            "留下东西不许不吭声：{:?}",
            out.notes
        );
    }

    #[test]
    fn deleting_a_slot_that_is_not_there_is_an_error_not_a_silent_success() {
        let m = Machine::new("del-missing", false);
        create_slot(&m.roots, "main").unwrap();
        assert!(delete_slot(&m.roots, "nope", true).is_err());
        assert!(delete_slot(&m.roots, "a:b", true).is_err(), "名字先过校验");
    }

    /// 2026-09-25：删除先改名、再删。删完不许留下暂存目录，暂存名也不许被当成槽位列出来。
    #[test]
    fn deleting_goes_through_a_staged_name_and_leaves_nothing_listed() {
        let m = Machine::new("del-staged", false);
        create_slot(&m.roots, "main").unwrap();
        create_slot(&m.roots, "work").unwrap();
        std::fs::write(m.roots.slot_dir("work").join(".credentials.json"), "{}").unwrap();

        let out = delete_slot(&m.roots, "work", false).unwrap();
        assert!(
            out.notes.iter().all(|n| !n.contains("没删干净")),
            "{:?}",
            out.notes
        );
        let leftovers: Vec<String> = std::fs::read_dir(&m.roots.panel)
            .unwrap()
            .filter_map(|e| e.ok())
            .map(|e| e.file_name().to_string_lossy().to_string())
            .filter(|n| n.starts_with(".deleting-"))
            .collect();
        assert!(leftovers.is_empty(), "暂存目录要删掉：{leftovers:?}");

        // 删不干净时留下的暂存目录（这里手搭一个）不许被列成槽位。
        std::fs::create_dir_all(m.roots.panel.join(".deleting-ghost-1")).unwrap();
        let labels: Vec<String> = slots_in(&m.roots).into_iter().map(|s| s.label).collect();
        assert_eq!(labels, vec!["main".to_string()]);
    }

    /// 老布局改名备份出来的槽位名 55 个字符：列得出来，就得切得过去、删得掉。
    #[test]
    fn a_long_backup_slot_can_still_be_deleted() {
        let m = Machine::new("del-long", false);
        create_slot(&m.roots, "main").unwrap();
        let label = "backup-20260925-101500-0123456789abcdef0123456789abcdef";
        assert!(validate_label(label).is_err(), "新起的名字照旧卡 32 个字符");
        assert!(validate_existing_label(label).is_ok());
        m.slot(label, None);
        switch_in(&m.roots, label, DesktopMode::Keep).expect("列出来的槽位要切得过去");
        switch_in(&m.roots, "main", DesktopMode::Keep).unwrap();
        delete_slot(&m.roots, label, false).expect("列出来的槽位要删得掉");
        assert!(!m.roots.slot_dir(label).exists());
        // 字符规矩照旧：冒号、路径分隔符一个都不许。
        assert!(validate_existing_label("a:b").is_err());
        assert!(validate_existing_label(r"..\x").is_err());
    }

    #[test]
    fn days_left_counts_calendar_days_and_never_calls_an_expired_token_today() {
        use chrono::TimeZone;
        let tz = chrono::FixedOffset::east_opt(8 * 3600).unwrap();
        let at = |d: u32, h: u32, mi: u32| {
            tz.with_ymd_and_hms(2026, 9, d, h, mi, 0)
                .unwrap()
                .timestamp_millis()
        };
        let now = at(25, 23, 0);
        // 原来整数除法向零截断：三小时前过期算出来是 0，界面写「今天到期」。
        assert_eq!(days_left(at(25, 20, 0), now, &tz), -1);
        assert_eq!(days_left(at(24, 20, 0), now, &tz), -2);
        assert_eq!(days_left(now, now, &tz), -1, "到点就算过期");
        assert_eq!(days_left(at(25, 23, 30), now, &tz), 0, "今晚到期");
        assert_eq!(
            days_left(at(26, 22, 0), now, &tz),
            1,
            "23 小时后、但已经是明天"
        );
        assert_eq!(days_left(at(30, 9, 0), now, &tz), 5);
    }

    /// 用量历史要两条路径都给出来：只给联结点那条，非当前槽位就永远
    /// 读不到实时样本（0.19.2 的「快照已过期」就是这么来的）。
    #[test]
    fn history_files_covers_both_the_junction_and_the_slots_own_desktop_dir() {
        let m = Machine::new("history-files", false);
        let got = m.roots.history_files("main");
        assert_eq!(got.len(), 2, "两条路径，不是一条");
        assert!(got[0].starts_with(m.appdata().join("Claude")));
        assert!(got[1].starts_with(m.appdata().join("Claude-main")));
        assert!(got
            .iter()
            .all(|p| p.file_name().unwrap() == "plan-usage-history.json"));
    }

    #[test]
    fn creating_the_first_slot_activates_it_without_touching_the_desktop() {
        let m = Machine::new("create", true);
        let real = m.appdata().join("Claude");
        std::fs::create_dir_all(&real).unwrap();

        let c = create_slot(&m.roots, "main").unwrap();
        assert!(c.activated);
        assert!(points_at(&m.roots.link(), &m.roots.slot_dir("main")));
        assert!(points_at(&m.bridge().join(LINK), &m.roots.slot_dir("main")));
        assert!(!is_reparse_point(
            &std::fs::symlink_metadata(&real).unwrap()
        ));

        // 第二个不抢「当前」。
        let c2 = create_slot(&m.roots, "work").unwrap();
        assert!(!c2.activated);
        assert_eq!(active_label(&m.roots).as_deref(), Some("main"));
        // 新槽位是空的：没有凭证，也没从别处拷。
        assert!(!m.roots.slot_dir("work").join(".credentials.json").exists());
        assert!(create_slot(&m.roots, "work").is_err(), "重名要报错");
        assert!(create_slot(&m.roots, "a:b").is_err());
    }
}

/// 账户页要的一整份现状。
///
/// # 为什么它是个结构体而不是 `serde_json::json!{}`
///
/// 同 [`super::detect::SoftwareReport`] 的理由：临时拼出来的对象在 Rust 侧
/// 没有类型，前端手抄的那一份也就没有源头 —— 抄错了、过期了，没有任何东西
/// 会发现。而这是首页的主数据源。
///
/// 两条 caveat 也在里面，**它们是界面上必须固定打出来的话**：
/// 「剩余天数查不出被风控下线」「套餐读的是本机文件不是接口」。
/// 放进契约里，前端就不可能漏显示（少了字段编译不过）。
#[derive(Debug, Clone, Serialize, TS)]
#[ts(export)]
#[serde(rename_all = "camelCase")]
pub struct AccountsReport {
    pub slots: Vec<Slot>,
    /// 剩余天数只读本地时间戳，查不出「被风控下线」。
    pub caveat: String,
    /// 套餐是怎么读出来的 —— 界面上要如实说明，不能让人以为是查了接口。
    pub plan_caveat: String,
    pub desktop: DesktopState,
    /// 本机有酒馆桥接的数据目录 —— 有的话切换会一起切它。
    pub bridge_present: bool,
    /// 读不出槽位所在目录时的原因（2026-09-25）。有它时 `slots` 是空的，但**不是「还没有槽位」**。
    pub slots_error: Option<String>,
}

/// 列一次账户现状。
pub fn report(roots: &AccountRoots) -> AccountsReport {
    let (slots, slots_error) = match slots_checked(roots) {
        Ok(s) => (s, None),
        Err(e) => (Vec::new(), Some(e.to_string())),
    };
    AccountsReport {
        slots,
        caveat: EXPIRY_CAVEAT.into(),
        plan_caveat: PLAN_CAVEAT.into(),
        desktop: desktop_state(roots),
        bridge_present: roots.bridge.is_some(),
        slots_error,
    }
}

/// 列槽位，但**读不出面板目录时报错**（目录不存在不算错 —— 那是还没建过槽位）。
///
/// [`slots_in`] 读不出来就回空清单，账户页于是写「还没有账户槽位，点新建」—— 照做只会撞上
/// 同一个读不出来的目录。账户页走这一条，把原因显示出来（2026-09-25）。
pub fn slots_checked(r: &AccountRoots) -> Result<Vec<Slot>> {
    match std::fs::read_dir(&r.panel) {
        Ok(_) => Ok(slots_in(r)),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Vec::new()),
        Err(e) => Err(GateError::Other(format!(
            "读不出账户槽位所在的目录 {}：{e}",
            r.panel.display()
        ))),
    }
}
