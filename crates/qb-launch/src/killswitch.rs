//! 一键关闭所有 Claude。
//!
//! # 宁可错杀，不可放过（2026-11-13，使用者定的）
//!
//! 原来是「双重证据，宁可放过也不误杀」：签名读不出的 `claude.exe`、Claude 拉起的
//! MCP 服务器与命令行，统统写进「放过了 N 个」，关完还剩一地。使用者的原话是
//! 「一键关闭有摸不着的，我想调整为宁可错杀，不可放过」。现在一个进程满足下面之一就收：
//!
//!   ⓪ 可执行文件在反重力的安装目录底下（只在反重力归这一次关停时收，见 [`Scope`]）
//!   ① 可执行文件由 Anthropic 签名（Authenticode 主体含 Anthropic）
//!   ② 跑的是 `bridge.py`，并且命令行里有本项目的数据目录**或** `claude` —— Claude 酒馆桥接
//!   ③ `node.exe` / `bun.exe` 跑的是 `node_modules\@anthropic-ai\claude-code\` —— npm 装的 Claude Code
//!   ④ **名字就叫 `claude.exe`**（签名读不出、不是 Anthropic 也收），或文件在 Claude 桌面端的安装目录里
//!   ⑤ 上面任何一个**拉起的子孙进程**（MCP 服务器、命令行、它起的工具），见 [`descendants`]
//!
//! 仍然不收的只有两类：面板自己和它的祖先（收了面板跟着没，关到一半停在半路），
//! 以及跟 Claude 没有任何关系的进程（别人的 `node.exe` / `python.exe`，比如共用的酒馆）。
//! 范围（GPT / Gemini / 反重力 / 中转保不保留）照旧由 [`Scope`] 管，宁可错杀不跨范围。
//!
//! 收完之后要重新上锁——否则下一次双击 exe 就真的能起来了。
//!
//! **枚举失败必须报出去，不能退化成「0 个进程」。** 这一条是 2026-09-09 补的：
//! 原来的 `unwrap_or_default()` 把「PowerShell 报错」「JSON 没解出来」
//! 「真的一个都没有」三件事压成同一个结果，界面上一律显示「0 个进程」。
//! 实机表现是 14 个 claude.exe 正在跑、面板信誓旦旦说没有 —— 一个说谎的
//! 空结果比一个报错难查得多。见 §7 新增的那条。

use crate::domain::{Client, IdentityKind, Session};
use crate::error::{GateError, Result};
use serde::Serialize;
use ts_rs::TS;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, TS)]
#[ts(export)]
pub enum Evidence {
    /// 可执行文件由 Anthropic 签名。
    AnthropicSigned,
    /// Claude 酒馆桥接：跑的是 bridge.py，命令行里有本项目数据目录或 `claude`。
    /// （名字沿用 2026-11-13 之前「bridge.py + 数据目录」那一条，界面按新含义显示。）
    BridgeAndDataDir,
    /// node.exe 跑的是 `@anthropic-ai/claude-code` 包 —— npm 装的 Claude Code。
    NpmPackage,
    /// 可执行文件在反重力（Hub 或 IDE）的安装目录底下（0.26.0）。
    ///
    /// 这里**路径就是证据**，跟 Claude 那条「Anthropic 签名」不同：`claude.exe` 可能装在
    /// 任何地方，只能靠签名认；而反重力的两个安装目录是固定的
    /// （`install::antigravity`），目录底下的每一份 exe 都是它的进程 —— 主程序、
    /// 语言服务器、第三方汉化壳留下的 `*.original.exe`。别的 IDE 也有叫
    /// `language_server.exe` 的东西，所以**按目录认，不按名字认**。
    AntigravityInstall,
    /// 宁可错杀（2026-11-13）：名字就叫 `claude.exe`（签名读不出、不是 Anthropic 也算），
    /// 或者文件在 Claude 桌面端的安装目录里（`Update.exe` 之类）。
    NameOrLocation,
    /// 宁可错杀（2026-11-13）：由上面某个要收的进程拉起的子孙进程 ——
    /// MCP 服务器、命令行、它起的工具。只收父进程会留下一地孤儿。
    Descendant,
}

/// 这个进程属于哪一边。**只用于告诉用户「关掉了什么」，不参与判定。**
///
/// 切账户的确认框按它报数：「会关掉：桌面端 13 个、Claude Code 会话 2 个、酒馆桥接 1 个」。
/// （v0.8.0 还拿它决定切完「重新打开哪个」；v0.9.0 起切完不启动任何东西。）
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, TS)]
#[ts(export, rename = "KillRole")]
#[serde(rename_all = "lowercase")]
pub enum Role {
    /// 桌面端本身，以及它 Code 页拉起的会话（`%APPDATA%\Claude*\claude-code\…`）
    Desktop,
    /// 其它 Claude Code 会话（终端里的、面板起的、npm 的、编辑器扩展的）
    Code,
    /// 酒馆桥接
    Bridge,
    /// 反重力（Hub 与 IDE，含它们的语言服务器）
    Antigravity,
}

#[derive(Debug, Clone, Serialize, TS)]
#[ts(export)]
pub struct KillTarget {
    /// 进程创建时间（Windows FILETIME）。**过 IPC 时是字符串。**
    ///
    /// 跟 `domain::Session::process_created` 同一个理由：这个值超过
    /// JS 的安全整数上限，当数字传过去会被静默截断。而它正是
    /// `sessions::terminate_verified` 用来判断「PID 是不是被复用了」的依据 ——
    /// 抹掉几位之后那个判断会错，且完全没有症状。
    ///
    /// 手写的那份前端类型把它声明成 `number`，这个问题就一直藏着，
    /// 直到 B1 把类型换成 ts-rs 生成的才露出来（生成的是 `bigint`）。
    #[serde(with = "qb_contract::filetime")]
    #[ts(type = "string")]
    pub process_created: u64,
    pub pid: u32,
    pub name: String,
    pub path: Option<String>,
    pub evidence: Evidence,
    pub role: Role,
}

#[derive(Debug, Clone, Serialize, TS)]
#[ts(export)]
pub struct KillReport {
    pub targets: Vec<KillTarget>,
    pub killed: Vec<u32>,
    pub failed: Vec<(u32, String)>,
    pub relocked: usize,
    /// 枚举到但**故意没动**的进程，连同放过的理由。界面上要显示出来。
    pub spared: Vec<String>,
}

/// PowerShell 枚举出来的一行原始进程信息。
#[derive(Debug, Clone, serde::Deserialize, Default)]
pub struct RawProcess {
    #[serde(default, rename = "Created")]
    pub created: u64,
    #[serde(default, rename = "ProcessId")]
    pub pid: u32,
    /// 父进程 PID。只为了算「自己的祖先链」，见 `triage`。
    #[serde(default, rename = "ParentId")]
    pub ppid: u32,
    #[serde(default, rename = "Name")]
    pub name: String,
    #[serde(default, rename = "ExecutablePath")]
    pub path: Option<String>,
    #[serde(default, rename = "CommandLine")]
    pub cmdline: Option<String>,
    /// Authenticode 签名主体。取不到就是 None，**取不到不等于没签名**，
    /// 但我们宁可放过也不误杀。
    #[serde(default, rename = "Signer")]
    pub signer: Option<String>,
}

/// 判定单个进程是否该收。纯函数，全部分支可单测。
///
/// `data_dir` 是本项目的桥接数据目录，比对时统一转小写做包含匹配 ——
/// Windows 路径大小写不敏感，但 `Win32_Process` 报回来的大小写并不稳定。
pub fn classify(
    p: &RawProcess,
    data_dir: &str,
    local: Option<&std::path::Path>,
) -> Option<Evidence> {
    // ⓪ 反重力：可执行文件在它的安装目录底下。放在最前面 —— 这一条只看路径，
    //    不看签名，所以取不到签名的进程（语言服务器多半没签）也认得出来。
    if let (Some(path), Some(local)) = (p.path.as_deref(), local) {
        if crate::install::antigravity::product_of(std::path::Path::new(path), local).is_some() {
            return Some(Evidence::AntigravityInstall);
        }
    }

    // ① Anthropic 签名
    if let Some(signer) = &p.signer {
        if signer.to_lowercase().contains("anthropic") {
            return Some(Evidence::AnthropicSigned);
        }
    }

    // ② Claude 酒馆桥接：bridge.py，并且命令行里有本项目的数据目录或 `claude`。
    //    原来只认本项目数据目录（2026-11-13 前）：使用者自己的脚本起的 Claude 桥接因此一直「摸不着」。
    if let Some(cmd) = &p.cmdline {
        let c = cmd.to_lowercase();
        let d = data_dir.to_lowercase();
        if c.contains("bridge.py") && ((!d.is_empty() && c.contains(&d)) || c.contains("claude")) {
            return Some(Evidence::BridgeAndDataDir);
        }
    }

    // ③ npm 装的 Claude Code：node.exe / bun.exe **并且**命令行指进那个包。
    //    光是 node.exe 满地都是（共用的酒馆就是一个），这一条仍然要两样都有。
    //    macOS 上的可执行文件名不带 .exe（`node` / `bun`）。
    if p.name.eq_ignore_ascii_case("node.exe")
        || p.name.eq_ignore_ascii_case("bun.exe")
        || (cfg!(target_os = "macos") && (p.name == "node" || p.name == "bun"))
    {
        if let Some(cmd) = &p.cmdline {
            let c = cmd.to_lowercase().replace('/', "\\");
            if c.contains("\\node_modules\\@anthropic-ai\\claude-code\\") {
                return Some(Evidence::NpmPackage);
            }
        }
    }

    // ④ 宁可错杀（2026-11-13）：名字就叫 claude.exe —— 签名读不出（正在更新、被占着、
    //    以管理员身份跑所以路径都读不到）原来一律放过；或者文件在 Claude 桌面端的安装目录里。
    //    macOS 上叫 `claude`（CLI）或 `Claude`（桌面端主程序）。
    if p.name.eq_ignore_ascii_case("claude.exe")
        || (cfg!(target_os = "macos") && p.name.eq_ignore_ascii_case("claude"))
    {
        return Some(Evidence::NameOrLocation);
    }
    if let Some(path) = p.path.as_deref() {
        if crate::install::inventory::is_desktop_process_path(std::path::Path::new(path), local) {
            return Some(Evidence::NameOrLocation);
        }
    }

    None
}

/// 一个该收的进程属于哪一边。见 [`Role`]。纯函数，根目录由调用方给。
pub fn role_of(
    p: &RawProcess,
    e: Evidence,
    local: Option<&std::path::Path>,
    roaming: Option<&std::path::Path>,
) -> Role {
    use crate::install::inventory::{is_desktop_managed_path, is_desktop_process_path};
    match e {
        Evidence::BridgeAndDataDir => Role::Bridge,
        // 子孙进程的角色跟着拉起它的那个走（见 `descendants`），这里只是让 match 完整。
        Evidence::NpmPackage | Evidence::Descendant => Role::Code,
        Evidence::AntigravityInstall => Role::Antigravity,
        Evidence::AnthropicSigned | Evidence::NameOrLocation => {
            let Some(path) = p.path.as_deref().map(std::path::Path::new) else {
                return Role::Code;
            };
            if is_desktop_process_path(path, local) || is_desktop_managed_path(path, roaming) {
                Role::Desktop
            } else {
                Role::Code
            }
        }
    }
}

fn data_dir() -> String {
    dirs::data_local_dir()
        .map(|p| p.join("ClaudeTavernBridge").display().to_string())
        .unwrap_or_default()
}

/// 一次枚举的结果。
///
/// 除了候选进程，还带上**面板自己的祖先链** —— `triage` 要用它把自己摘出去。
#[derive(Debug, Clone, Default, serde::Deserialize)]
pub struct Snapshot {
    #[serde(default, rename = "SelfChain")]
    pub self_chain: Vec<u32>,
    #[serde(default, rename = "Procs")]
    pub procs: Vec<RawProcess>,
    /// 整张进程树，给 [`descendants`] 用。
    #[serde(default, rename = "Tree")]
    pub tree: Vec<TreeRow>,
}

/// 一个进程的处置结论。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Triage {
    Kill(Evidence),
    /// 放过，附上理由 —— 界面上要原样显示。
    Spare(String),
}

/// 在 `classify` 之上再加一层「不许自杀」的否决。纯函数，可单测。
///
/// `taskkill /T` 收的是整棵子树。面板要是被人从某个 Claude 会话里拉起来
/// （开发时很常见），那个会话就是面板的祖先，收掉它会把面板一起带走 ——
/// 而账户切换正好会在「联结点已经摘掉、还没重建」的中间态上调这个函数，
/// 死在那一刻等于把用户的槽位留在半残状态。
///
/// 否决在 `classify` **之后**表达、之前生效：证据够不够是一回事，
/// 能不能动是另一回事，两件事分开才说得清放过的理由。
pub fn triage(
    p: &RawProcess,
    data_dir: &str,
    local: Option<&std::path::Path>,
    self_chain: &[u32],
) -> Triage {
    if self_chain.contains(&p.pid) {
        return Triage::Spare(format!(
            "PID {} {} —— 面板自己或它的祖先，收了会把面板一起带走，放过",
            p.pid, p.name
        ));
    }
    match classify(p, data_dir, local) {
        Some(e) => Triage::Kill(e),
        None => Triage::Spare(format!(
            "PID {} {} —— 跟 Claude 没有任何关系（不是 Claude 的文件、命令行，也不是 Claude 拉起的），放过",
            p.pid, p.name
        )),
    }
}

/// 进程树里的一行：只为算「谁是谁拉起的」。
#[derive(Debug, Clone, serde::Deserialize, Default)]
pub struct TreeRow {
    #[serde(default, rename = "ProcessId")]
    pub pid: u32,
    #[serde(default, rename = "ParentId")]
    pub ppid: u32,
    #[serde(default, rename = "Name")]
    pub name: String,
    #[serde(default, rename = "ExecutablePath")]
    pub path: Option<String>,
    /// `Win32_Process.CreationDate` 换成的 FILETIME（精确到微秒）。取不到是 0。
    #[serde(default, rename = "Created")]
    pub created: u64,
}

/// 宁可错杀（2026-11-13）：要收的进程**拉起的子孙**一起收。纯函数，可单测。
///
/// Claude Code 起的 MCP 服务器、命令行、它替你跑起来的工具，Claude 桌面端起的 MCP 服务器 ——
/// 原来只收 Claude 自己，这些都留在原地（名字是 `node.exe` / `python.exe` / `uvx.exe`，
/// 按证据认不出），使用者看到的就是「一键关闭有摸不着的」。
///
/// 两条护栏：
/// * **父子关系只信「孩子比父亲晚创建」的** —— 父进程退出后 PID 可以被复用，
///   光看 ParentId 会把复用了那个 PID 的无关进程的孩子也算进来；
/// * 面板自己和它的祖先（`self_chain`）既不收、也不往下走。
///
/// 子孙的角色跟着拉起它的那个走：范围（[`Scope`]）按角色筛，宁可错杀不跨范围。
pub fn descendants(
    targets: &[KillTarget],
    tree: &[TreeRow],
    self_chain: &[u32],
) -> Vec<KillTarget> {
    use std::collections::{HashMap, HashSet, VecDeque};
    let mut children: HashMap<u32, Vec<&TreeRow>> = HashMap::new();
    for row in tree {
        if row.pid != 0 && row.pid != row.ppid {
            children.entry(row.ppid).or_default().push(row);
        }
    }
    let mut seen: HashSet<u32> = targets.iter().map(|t| t.pid).collect();
    let mut queue: VecDeque<(u32, u64, Role)> = targets
        .iter()
        .map(|t| (t.pid, t.process_created, t.role))
        .collect();
    let mut out = Vec::new();
    while let Some((parent, parent_created, role)) = queue.pop_front() {
        for child in children.get(&parent).into_iter().flatten() {
            if seen.contains(&child.pid) || self_chain.contains(&child.pid) {
                continue;
            }
            // 比父亲还早创建的「孩子」只可能是 PID 复用造出来的假亲戚。
            if parent_created != 0 && child.created != 0 && child.created < parent_created {
                continue;
            }
            seen.insert(child.pid);
            out.push(KillTarget {
                process_created: child.created,
                pid: child.pid,
                name: child.name.clone(),
                path: child.path.clone(),
                evidence: Evidence::Descendant,
                role,
            });
            queue.push_back((child.pid, child.created, role));
        }
    }
    out
}

/// 枚举到动手之间隔着一两秒：按 PID 再看一眼，**已经退出的不列**（不在就不用收），
/// PID 换了个别的程序的也不列；还在的换上精确的创建时间（执行时拿它认身份）。
///
/// 只比文件名、不比创建时间：枚举那边的时间经过一次本地时区换算，夏令时回拨那一小时会差整一小时，
/// 比时间反而可能把还活着的 Claude 当成「已经换了主人」漏掉 —— 宁可错杀。
/// 看不了的（`identify` 报错，极少见）原样留着，按枚举时的创建时间（精确到微秒）去收。
fn refresh_identities(targets: Vec<KillTarget>) -> Vec<KillTarget> {
    targets
        .into_iter()
        .filter_map(|mut t| match crate::sessions::identify(t.pid) {
            Ok(None) => None,
            Ok(Some(id)) => {
                let same_file = id.image.as_deref().is_none_or(|image| {
                    std::path::Path::new(image)
                        .file_name()
                        .is_some_and(|n| n.to_string_lossy().eq_ignore_ascii_case(&t.name))
                });
                if !same_file {
                    return None;
                }
                t.process_created = id.created;
                if t.path.is_none() {
                    t.path = id.image;
                }
                Some(t)
            }
            Err(_) => Some(t),
        })
        .collect()
}

/// 枚举候选进程并附带签名信息。
///
/// 只枚举 `claude.exe` / `Update.exe` / `python.exe` / `pythonw.exe` / `node.exe`
/// 这几类，是为了少调几次 `Get-AuthenticodeSignature`（那个很慢）——
/// **缩小的是枚举范围，不是判定标准**。判定仍然只认那两条证据。
///
/// `node.exe` 是 2026-09-09 补的：npm 装的 Claude Code 跑起来就是 node.exe，
/// 原来的清单里没有它，注释里却写着有 —— 注释对了，代码漏了。
///
/// 反重力那五个名字是 0.26.0 补的（Hub 主程序、IDE 主程序与第三方壳留下的 original、
/// 两个语言服务器）。名字只用来缩小枚举范围，判定看的是路径（`install::antigravity::product_of`）。
#[cfg(any(windows, test))]
const SCRIPT: &str = r#"
$ErrorActionPreference = 'Stop'

$all = @(Get-CimInstance Win32_Process -ErrorAction Stop)

# 面板自己的祖先链，从本进程一路往上走到头。
$parent = @{}
foreach ($p in $all) { $parent[[int]$p.ProcessId] = [int]$p.ParentProcessId }
$chain = New-Object System.Collections.ArrayList
$cur = __SELF_PID__
$hops = 0
while ($cur -gt 0 -and $parent.ContainsKey($cur) -and $hops -lt 64) {
  [void]$chain.Add($cur)
  $cur = $parent[$cur]
  $hops++
}

$names = @('claude.exe','Update.exe','python.exe','pythonw.exe','node.exe','bun.exe','Antigravity.exe','Antigravity IDE.exe','Antigravity IDE.original.exe','language_server.exe','language_server_windows_x64.exe')

# 创建时间直接拿 CIM 自己的 CreationDate（精确到微秒，执行时 Rust 那边按微秒认身份）。
# 原来逐个 Get-Process 取 StartTime：进程正在退出、或读不到时拿到 0，
# 执行时就报「缺少进程创建时间，拒绝仅凭 PID 终止」（2026-11-13）。
function Born($p) { if ($p.CreationDate) { $p.CreationDate.ToFileTimeUtc() } else { 0 } }

# 按可执行文件路径缓存签名结果。本机十几个 claude.exe 共用同一个路径，
# 不缓存就是十几次 Get-AuthenticodeSignature，每次几百毫秒。
$cache = @{}
$rows = @(foreach ($p in $all) {
  if ($names -notcontains $p.Name) { continue }
  $signer = $null
  $exe = $p.ExecutablePath
  if ($exe) {
    if ($cache.ContainsKey($exe)) {
      $signer = $cache[$exe]
    } else {
      try {
        $sig = Get-AuthenticodeSignature -LiteralPath $exe -ErrorAction Stop
        if ($sig -and $sig.SignerCertificate) { $signer = $sig.SignerCertificate.Subject }
      } catch { }
      $cache[$exe] = $signer
    }
  }
  [pscustomobject]@{
    ProcessId      = [int]$p.ProcessId
    ParentId       = [int]$p.ParentProcessId
    Name           = [string]$p.Name
    ExecutablePath = $exe
    CommandLine    = $p.CommandLine
    Signer         = $signer
    Created        = Born $p
  }
})

# 整张进程树（只要 PID、父 PID、名字、路径、创建时间）：宁可错杀，Claude 拉起的子孙一起收。
$tree = @(foreach ($p in $all) {
  [pscustomobject]@{
    ProcessId      = [int]$p.ProcessId
    ParentId       = [int]$p.ParentProcessId
    Name           = [string]$p.Name
    ExecutablePath = $p.ExecutablePath
    Created        = Born $p
  }
})

# 这一行有两个坑，都实机踩过：
#   1. `-AsArray` 是 PowerShell 6.2+ 才有的参数。Windows PowerShell 5.1 上
#      直接抛「找不到匹配参数 AsArray」，整条管线报错、stdout 全空 ——
#      这就是「一键关闭一直显示 0 个进程」的根因。
#   2. 管道形式 `$rows | ConvertTo-Json` 在只有一个元素时会退化成裸对象，
#      Rust 侧按数组解就失败，又变回 0 个。
#   `-InputObject @(...)` 是 5.1 上唯一两头都对的写法：空数组出 `[]`，
#   单元素出 `[{...}]`，嵌在对象里的数组也保得住。
ConvertTo-Json -InputObject ([pscustomobject]@{ SelfChain = @($chain); Procs = $rows; Tree = $tree }) -Compress -Depth 5
"#;

#[cfg(windows)]
async fn enumerate() -> Result<Snapshot> {
    let script = SCRIPT.replace("__SELF_PID__", &std::process::id().to_string());
    let out = crate::process::powershell_tokio(&script)
        .output()
        .await
        .map_err(|e| GateError::Other(format!("启动 PowerShell 枚举进程失败：{e}")))?;

    let stdout = String::from_utf8_lossy(&out.stdout);
    let text = stdout.trim();

    // 一个进程都没匹配上也会输出 `[]`，所以空输出只可能是出错了。
    // 这里绝对不能吞 —— 吞掉就退回成「面板信誓旦旦说 0 个」的老毛病。
    if text.is_empty() {
        let stderr = String::from_utf8_lossy(&out.stderr);
        let err = stderr.trim();
        return Err(GateError::Other(format!(
            "枚举进程没拿到任何输出（PowerShell 退出码 {}）：{}",
            out.status.code().unwrap_or(-1),
            if err.is_empty() {
                "stderr 也是空的"
            } else {
                err
            }
        )));
    }

    serde_json::from_str::<Snapshot>(text).map_err(|e| {
        GateError::Other(format!(
            "解析进程清单失败：{e}；PowerShell 原样输出前 300 字：{}",
            text.chars().take(300).collect::<String>()
        ))
    })
}

#[cfg(any(target_os = "macos", test))]
fn macos_claude_candidate(
    path: &std::path::Path,
    installed: &std::collections::BTreeSet<std::path::PathBuf>,
) -> bool {
    matches!(
        path.file_name().and_then(|name| name.to_str()),
        Some("claude" | "Claude")
    ) || installed.contains(path)
}

#[cfg(target_os = "macos")]
async fn enumerate() -> Result<Snapshot> {
    let processes = qb_platform::macos::processes()?;
    // proc_pidpath resolves ~/.local/bin/claude to a version-named native binary.
    // Inventory membership only selects candidates; the signature remains the evidence.
    let installed = crate::install::inventory::scan(&crate::install::inventory::Roots::current())
        .into_iter()
        .filter_map(|item| std::fs::canonicalize(item.path).ok())
        .collect();
    let mut self_chain = Vec::new();
    let mut next = std::process::id();
    while next != 0 && !self_chain.contains(&next) {
        self_chain.push(next);
        next = processes
            .iter()
            .find(|p| p.pid == next)
            .map(|p| p.ppid)
            .unwrap_or(0);
    }
    // 整张进程树：宁可错杀，Claude 拉起的子孙一起收（见 `descendants`）。
    // 创建时间与 `ProcessInfo.created` 同一个时钟，「孩子比父亲晚」的比较照样成立。
    let tree = processes
        .iter()
        .map(|p| TreeRow {
            pid: p.pid,
            ppid: p.ppid,
            name: p
                .path
                .file_name()
                .unwrap_or_default()
                .to_string_lossy()
                .to_string(),
            path: Some(p.path.display().to_string()),
            created: p.created,
        })
        .collect();
    let mut procs = Vec::new();
    for p in processes {
        let name = p
            .path
            .file_name()
            .unwrap_or_default()
            .to_string_lossy()
            .to_string();
        let claude_candidate = macos_claude_candidate(&p.path, &installed);
        let relevant = claude_candidate
            || name == "node"
            || name == "bun"
            || p.cmdline.contains("bridge.py")
            || p.path.to_string_lossy().contains("Antigravity");
        if !relevant {
            continue;
        }
        let signer = if claude_candidate {
            qb_platform::signature::signer_of(&p.path).await
        } else {
            None
        };
        procs.push(RawProcess {
            created: p.created,
            pid: p.pid,
            ppid: p.ppid,
            name,
            path: Some(p.path.display().to_string()),
            cmdline: Some(p.cmdline),
            signer,
        });
    }
    Ok(Snapshot {
        self_chain,
        procs,
        tree,
    })
}

#[cfg(not(any(windows, target_os = "macos")))]
async fn enumerate() -> Result<Snapshot> {
    Ok(Snapshot::default())
}

/// 只看不动：列出会被收的进程，交给界面让用户确认。
///
/// **返回 `Result`。** 枚举失败要能一路冒到界面上 —— 老版本这里吞成空清单，
/// 结果是十几个 claude.exe 正在跑、面板显示「0 个进程」，而且没有任何线索。
pub async fn preview() -> Result<KillReport> {
    let dd = data_dir();
    let snap = enumerate().await?;
    let local = dirs::data_local_dir();
    let roaming = dirs::config_dir();
    let mut targets = Vec::new();
    // 放过的理由分两桶。界面上只显示前几条，而「面板自己被放过了」是用户
    // 唯一会追问的那一条 —— 它必须排在十几个「不满足证据」前面，
    // 否则正好被截断在看不见的地方。
    let mut spared_self = Vec::new();
    let mut spared_other = Vec::new();

    for p in snap.procs {
        let on_self_chain = snap.self_chain.contains(&p.pid);
        match triage(&p, &dd, local.as_deref(), &snap.self_chain) {
            Triage::Kill(evidence) => {
                let role = role_of(&p, evidence, local.as_deref(), roaming.as_deref());
                targets.push(KillTarget {
                    process_created: p.created,
                    pid: p.pid,
                    name: p.name,
                    path: p.path,
                    evidence,
                    role,
                })
            }
            Triage::Spare(why) => {
                if on_self_chain {
                    spared_self.push(why);
                } else {
                    spared_other.push(why);
                }
            }
        }
    }

    // 宁可错杀：要收的进程拉起的子孙一起收。被它们认领的那些从「放过」里拿掉。
    let extra = descendants(&targets, &snap.tree, &snap.self_chain);
    spared_other.retain(|why| {
        !extra
            .iter()
            .any(|t| why.starts_with(&format!("PID {} ", t.pid)))
    });
    targets.extend(extra);
    let targets = refresh_identities(targets);

    let mut spared = spared_self;
    spared.extend(spared_other);

    Ok(KillReport {
        targets,
        killed: Vec::new(),
        failed: Vec::new(),
        relocked: 0,
        spared,
    })
}

/// 收掉报告里的全部目标：一批下结束指令、一起等退出（`sessions::terminate_verified_many`）。
///
/// 原来逐个 `terminate_verified`、每个最多等 3 秒，而且把「正在退出」「已经不在」记成失败。
/// 等待是阻塞的，挪到阻塞线程池里做，不占着异步运行时。
pub async fn kill_targets(report: &mut KillReport) {
    let batch: Vec<(u32, u64)> = report
        .targets
        .iter()
        .map(|t| (t.pid, t.process_created))
        .collect();
    if batch.is_empty() {
        return;
    }
    let results =
        match tokio::task::spawn_blocking(move || crate::sessions::terminate_verified_many(&batch))
            .await
        {
            Ok(results) => results,
            Err(e) => report
                .targets
                .iter()
                .map(|t| {
                    (
                        t.pid,
                        Err(GateError::Other(format!("结束进程的线程异常退出：{e}"))),
                    )
                })
                .collect(),
        };
    for (pid, result) in results {
        match result {
            Ok(()) => report.killed.push(pid),
            Err(e) => report.failed.push((pid, e.to_string())),
        }
    }
}

/// 失败清单给人看的那一句。`PID 0` 记的是不对应某个进程的步骤（停桥接、交回租约），不写 PID。
pub fn describe_failures(failed: &[(u32, String)]) -> String {
    failed
        .iter()
        .map(|(pid, reason)| {
            if *pid == 0 {
                reason.clone()
            } else {
                format!("PID {pid}: {reason}")
            }
        })
        .collect::<Vec<_>>()
        .join("；")
}

// ------------------------------------------------------------ 桌面端进程

/// 列 `claude.exe` / `Update.exe` 的 PID 与路径。**脚本里不拼任何路径** ——
/// 过滤在 Rust 里做（`inventory::is_desktop_process_path`）。
///
/// 旧版 `detect::kill_desktop_processes` 把前缀拼进 PowerShell 的单引号串再
/// `-like`，用户名带 `'` 就是语法错误、带 `[` `]` 就成了通配符，而输出和错误
/// 全被丢掉。现在枚举失败会返回 `Err`，调用方必须写进日志。
///
/// 脚本里**一个双引号都没有**：它整段作为 `-Command` 的参数传过去，双引号要经过
/// 一轮命令行转义，Windows PowerShell 5.1 在这一步上有过把引号吃掉的前科。
/// 所以不用 `-Filter "Name='…'"`，改成在管道里按名字筛。
#[cfg(any(windows, test))]
const DESKTOP_SCRIPT: &str = r#"
$ErrorActionPreference = 'Stop'
$names = @('claude.exe', 'Update.exe')
$rows = @(Get-CimInstance Win32_Process -ErrorAction Stop | Where-Object { $names -contains $_.Name } | ForEach-Object {
  [pscustomobject]@{ ProcessId = [int]$_.ProcessId; ExecutablePath = $_.ExecutablePath }
})
ConvertTo-Json -InputObject $rows -Compress
"#;

#[derive(Debug, serde::Deserialize)]
struct DesktopRow {
    #[serde(rename = "ProcessId")]
    pid: u32,
    #[serde(default, rename = "ExecutablePath")]
    path: Option<String>,
}

/// 从 PowerShell 的输出里挑出桌面端进程。纯函数，可单测。
pub fn parse_desktop_rows(
    text: &str,
    local: Option<&std::path::Path>,
) -> Result<Vec<(u32, String)>> {
    let text = text.trim();
    // 空数组也会输出 `[]`，所以空串只可能是出错了 —— 同 §7.17。
    if text.is_empty() {
        return Err(GateError::Other("枚举桌面端进程没拿到任何输出".into()));
    }
    let rows: Vec<DesktopRow> = serde_json::from_str(text).map_err(|e| {
        GateError::Other(format!(
            "解析桌面端进程清单失败：{e}；原样输出前 200 字：{}",
            text.chars().take(200).collect::<String>()
        ))
    })?;
    Ok(rows
        .into_iter()
        .filter_map(|r| {
            let p = r.path?;
            crate::install::inventory::is_desktop_process_path(std::path::Path::new(&p), local)
                .then_some((r.pid, p))
        })
        .collect())
}

/// 正在跑的桌面端进程。**枚举失败返回 `Err`，不许退化成「没有」。**
#[cfg(windows)]
pub fn desktop_processes() -> Result<Vec<(u32, String)>> {
    let out = crate::process::powershell_std(DESKTOP_SCRIPT)
        .output()
        .map_err(|e| GateError::Other(format!("启动 PowerShell 枚举桌面端进程失败：{e}")))?;
    let stdout = String::from_utf8_lossy(&out.stdout);
    if stdout.trim().is_empty() {
        let err = String::from_utf8_lossy(&out.stderr).trim().to_string();
        return Err(GateError::Other(format!(
            "枚举桌面端进程没拿到任何输出（PowerShell 退出码 {}）：{}",
            out.status.code().unwrap_or(-1),
            if err.is_empty() {
                "stderr 也是空的".into()
            } else {
                err
            }
        )));
    }
    parse_desktop_rows(&stdout, dirs::data_local_dir().as_deref())
}

#[cfg(target_os = "macos")]
pub fn desktop_processes() -> Result<Vec<(u32, String)>> {
    let local = dirs::data_local_dir();
    Ok(qb_platform::macos::processes()?
        .into_iter()
        .filter(|p| crate::install::inventory::is_desktop_process_path(&p.path, local.as_deref()))
        .map(|p| (p.pid, p.path.display().to_string()))
        .collect())
}

#[cfg(not(any(windows, target_os = "macos")))]
pub fn desktop_processes() -> Result<Vec<(u32, String)>> {
    Ok(Vec::new())
}

/// 关掉桌面端。看门狗「查不到 IP 立即关闭桌面端」走的就是这条。
///
/// 返回关掉了几个。**枚举失败或一个都没关掉（而明明有）时返回 `Err`** ——
/// 调用方要写进日志，不能再出现「日志说收摊了、桌面端还开着」。
#[cfg(windows)]
pub fn close_desktop() -> Result<usize> {
    let procs = desktop_processes()?;
    let mut closed = 0usize;
    let mut last_err = None;
    for (pid, _) in &procs {
        // /T：存根会拉起 app-* 下的真身，只收父进程会留下一堆孤儿。
        let out = crate::process::hidden_std(std::process::Command::new("taskkill"))
            .args(["/PID", &pid.to_string(), "/T", "/F"])
            .output();
        match out {
            Ok(o) if o.status.success() => closed += 1,
            Ok(o) => {
                let err = String::from_utf8_lossy(&o.stderr).trim().to_string();
                // 被前一个 /T 当子进程一起收走了 —— 这不是失败。
                if err.contains("找不到") || err.to_lowercase().contains("not found") {
                    closed += 1;
                } else {
                    last_err = Some(format!("PID {pid}：{err}"));
                }
            }
            Err(e) => last_err = Some(format!("PID {pid}：{e}")),
        }
    }
    // 有一个没关掉，桌面端就可能还开着 —— 必须报出去，不能拿「关掉了 N 个」盖过去。
    match last_err {
        Some(e) => Err(GateError::Other(format!(
            "关掉了 {closed} 个桌面端进程，但还有没关掉的：{e}"
        ))),
        None => Ok(closed),
    }
}

#[cfg(target_os = "macos")]
pub fn close_desktop() -> Result<usize> {
    let local = dirs::data_local_dir();
    let processes: Vec<_> = qb_platform::macos::processes()?
        .into_iter()
        .filter(|p| crate::install::inventory::is_desktop_process_path(&p.path, local.as_deref()))
        .collect();
    // 一批下结束指令、一起等退出（跟 `kill_targets` 同一条路）：原来逐个等，
    // 一个没关掉就提前返回，后面的桌面端进程连信号都收不到。
    let batch: Vec<(u32, u64)> = processes.iter().map(|p| (p.pid, p.created)).collect();
    let mut closed = 0usize;
    let mut last_err = None;
    for (pid, result) in crate::sessions::terminate_verified_many(&batch) {
        match result {
            Ok(()) => closed += 1,
            Err(e) => last_err = Some(format!("PID {pid}：{e}")),
        }
    }
    // 有一个没关掉，桌面端就可能还开着 —— 必须报出去，不能拿「关掉了 N 个」盖过去。
    match last_err {
        Some(e) => Err(GateError::Other(format!(
            "关掉了 {closed} 个桌面端进程，但还有没关掉的：{e}"
        ))),
        None => Ok(closed),
    }
}

#[cfg(not(any(windows, target_os = "macos")))]
pub fn close_desktop() -> Result<usize> {
    Ok(0)
}

/// 一次关停收哪些进程。三个调用方要的是三件不同的事，**别合并**（2026-09-25）。
///
/// 原来只有「全收」与「官方」两档，而「官方」同时给了门禁关停和切 Claude 账户：
/// 切账户于是把反重力（按安装目录认出来的 [`Role::Antigravity`]）也一起关了 —— 确认框只数
/// 桌面端 / Claude Code / 桥接三类，只有反重力开着时写「会关掉：。」然后把 IDE 连同没保存的东西收掉。
/// 门禁那一档又不看使用者有没有把反重力移出门禁。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Scope {
    /// 使用者手点「一键关闭」：满足证据的全收（含中转、含反重力）。收完重新上锁。
    Everything,
    /// 门禁驱动的关停：官方那一边。中转不归门禁的关停策略管（`LaunchTarget::stops_with_gate`）；
    /// 反重力只在它**归门禁**时收（`settings::antigravity_under_gate`，使用者可以把它移出）。
    Gate { antigravity: bool },
    /// 切 Claude 账户之前的清场：只收 Claude 的（桌面端、Claude Code、酒馆桥接）。
    /// 反重力是 Google 账户，跟 Claude 槽位无关 —— 跟 [`needs_clearing`] 同一条。
    AccountSwitch,
    /// Claude 页的关闭按钮：Claude 桌面端、CLI、桥接（包括 Claude 中转会话）。
    Claude,
}

/// 按范围筛目标。**纯函数**。`relay_owned` 回答「这个 PID 是不是中转会话的」，
/// 真实环境里是 `sessions::owns_pid(pid, Relay)`。
pub fn in_scope(
    targets: Vec<KillTarget>,
    scope: Scope,
    relay_owned: impl Fn(u32) -> bool,
) -> Vec<KillTarget> {
    targets
        .into_iter()
        .filter(|t| match scope {
            Scope::Everything => true,
            Scope::Gate { antigravity } => {
                !relay_owned(t.pid) && (antigravity || t.role != Role::Antigravity)
            }
            Scope::AccountSwitch => !relay_owned(t.pid) && t.role != Role::Antigravity,
            Scope::Claude => matches!(t.role, Role::Desktop | Role::Code | Role::Bridge),
        })
        .collect()
}

fn relay_owned(pid: u32) -> bool {
    crate::sessions::owns_pid(pid, crate::domain::IdentityKind::Relay)
}

/// 只看不动，但按范围筛过 —— 确认框报的数要跟真去关的是同一批。
pub async fn preview_in(scope: Scope) -> Result<KillReport> {
    let mut report = preview().await?;
    report.targets = in_scope(report.targets, scope, relay_owned);
    Ok(report)
}

/// 真正执行：收掉全部满足证据的进程，收完重新上锁。
pub async fn execute() -> Result<KillReport> {
    execute_scoped(Scope::Everything).await
}

/// 门禁驱动的关停：官方那一边；反重力归不归门禁看设置。不重锁（调用方开头已经锁过）。
pub async fn execute_official() -> Result<KillReport> {
    execute_scoped(Scope::Gate {
        antigravity: crate::settings::antigravity_under_gate(),
    })
    .await
}

/// 切 Claude 账户之前看一眼会关掉哪些（确认框报数用）。
pub async fn preview_for_switch() -> Result<KillReport> {
    preview_in(Scope::AccountSwitch).await
}

/// 切 Claude 账户之前的清场：只收 Claude 的。不重锁。
pub async fn execute_for_switch() -> Result<KillReport> {
    execute_scoped(Scope::AccountSwitch).await
}

/// 只收桌面端：桌面端本身，连同它 Code 页拉起的会话（[`Role::Desktop`]）。
///
/// 中转站以桌面端启动之前用。桌面端是 Electron 单实例，不退干净的话新给的
/// 配置目录一个都不生效；原来是报错让使用者自己去托盘退出，使用者的原话是
/// 「图片内的动作自己不能做吗，非要用户手动」。
///
/// **判定、祖先链否决、PID + 创建时间核验跟 [`execute`] 是同一套**，只是把目标
/// 收窄到桌面端 —— 终端里的 Claude Code、酒馆桥接一个都不碰。不重锁：
/// 调用方接着就要验 IP 起进程，锁不锁由那一步的租约决定。
pub async fn execute_desktop() -> Result<KillReport> {
    let mut report = preview().await?;
    report.targets = only_desktop(report.targets);
    kill_targets(&mut report).await;
    Ok(report)
}

/// 正在跑的反重力进程（某一个产品，或两个都要）。**枚举失败返回 `Err`，不许退化成「没有」。**
///
/// 走的是跟一键关闭同一套枚举 + 证据（[`preview`]），只是把目标收窄到
/// [`Role::Antigravity`]、再按安装目录分产品 —— 不另起一份按名字筛的脚本，
/// 那会是第二张位置表。
pub async fn antigravity_processes(
    product: Option<crate::install::antigravity::Product>,
) -> Result<Vec<KillTarget>> {
    let local = dirs::data_local_dir();
    Ok(only_antigravity(
        preview().await?.targets,
        product,
        local.as_deref(),
    ))
}

/// 关掉正在跑的反重力（起之前用：它是 Electron 单实例 + 托盘后台运行，
/// 不退干净的话新起的那一个只会把旧窗口拉到前面，进程不归面板托管、租约也挂不上）。
///
/// 判定、祖先链否决、PID + 创建时间核验跟 [`execute`] 是同一套；不重锁 ——
/// 调用方接着就要验 IP 起进程。
pub async fn execute_antigravity(
    product: Option<crate::install::antigravity::Product>,
) -> Result<KillReport> {
    let local = dirs::data_local_dir();
    let mut report = preview().await?;
    report.targets = only_antigravity(report.targets, product, local.as_deref());
    kill_targets(&mut report).await;
    Ok(report)
}

/// 一批该收的进程里只留反重力那一边，可再按产品收窄。纯函数，可单测。
pub fn only_antigravity(
    targets: Vec<KillTarget>,
    product: Option<crate::install::antigravity::Product>,
    local: Option<&std::path::Path>,
) -> Vec<KillTarget> {
    targets
        .into_iter()
        .filter(|t| t.role == Role::Antigravity)
        .filter(|t| match (product, local, t.path.as_deref()) {
            (None, _, _) => true,
            (Some(want), Some(local), Some(path)) => {
                crate::install::antigravity::product_of(std::path::Path::new(path), local)
                    == Some(want)
            }
            // 要分产品却没有根目录或路径可比：宁可放过，不误杀。
            _ => false,
        })
        .collect()
}

/// 一批该收的进程里只留桌面端那一边。纯函数，可单测。
///
/// 按 [`Role`] 筛，**不按进程名筛**：Claude Code 和桌面端跑的都叫 `claude.exe`，
/// 按名字筛会把终端里正在写的会话一起收掉。
pub fn only_desktop(targets: Vec<KillTarget>) -> Vec<KillTarget> {
    targets
        .into_iter()
        .filter(|t| t.role == Role::Desktop)
        .collect()
}
/// Claude 页「一键关闭所有 Claude」按证据补收的那一步（会话与桥接由 `gate_ops::stop_claude` 先停）。不重锁。
pub async fn execute_claude() -> Result<KillReport> {
    execute_scoped(Scope::Claude).await
}

async fn execute_scoped(scope: Scope) -> Result<KillReport> {
    let mut report = preview_in(scope).await?;
    kill_targets(&mut report).await;
    if scope == Scope::Everything {
        report.relocked = crate::gate::lock_for_managed()?;
    }
    Ok(report)
}

// ------------------------------------------------------- 切账户之前的清场

/// 这个会话归「切账户之前必须先收掉」的范畴吗。
///
/// **官方身份，而且不是 Codex。** 两个条件都有理由：
///
/// * 中转会话不算 —— 它用的是你自己买的 Key、打第三方端点，跟切哪个官方
///   账户毫无关系，收它只会把正在写的对话弄丢（`stops_with_gate()` 那条
///   不变量的同一条推论）。
/// * Codex 不算 —— 它有自己的登录目录，官方槽位换不到它头上。
///
/// # 为什么要提成一个函数
///
/// `clear_for_switch` 里原来把这个条件**内联写了两遍**：一遍给
/// `sessions::ensure_verified` 的过滤器，一遍给「要停掉哪些」的清单。
/// 两份就会分叉，而分叉的症状是「校验时算的是一批、真去停的是另一批」——
/// 没有任何报错，只是某个会话没被收掉，然后在它脚下换了资料目录。
pub fn needs_clearing(s: &Session) -> bool {
    s.context.identity_kind == IdentityKind::Official && is_claude_session(s)
}

/// 按客户端正向识别，新增别家的客户端也不会被 Claude 的关闭动作收进去。
pub fn is_claude_session(s: &Session) -> bool {
    matches!(s.context.client, Client::ClaudeCode | Client::ClaudeDesktop)
}

/// 清场没清干净时给使用者看的那句话。
///
/// **必须带上「账户未切换」四个字。** 调用方确实会停下（返回 Err），
/// 但使用者看到的如果只是「PID 1234: 拒绝访问」，他没法判断自己现在
/// 到底在哪个账户上 —— 而这正是他点那一下想知道的事。
pub fn unfinished_detail(failed: &[(u32, String)]) -> String {
    format!("清场未完成，账户未切换：{}", describe_failures(failed))
}

#[cfg(test)]
mod tests {
    use crate::domain::LaunchContext;

    fn session(kind: IdentityKind, client: Client, state: &str) -> Session {
        Session {
            id: "s1".into(),
            context: LaunchContext {
                client,
                identity_kind: kind,
                identity_id: "slot".into(),
                config_dir: String::new(),
                working_dir: String::new(),
            },
            pid: 1234,
            process_created: 0,
            started_at: String::new(),
            state: state.into(),
            gated: true,
            detail: String::new(),
            config_revision: 0,
        }
    }

    #[test]
    fn only_official_non_codex_sessions_are_cleared_before_a_switch() {
        assert!(needs_clearing(&session(
            IdentityKind::Official,
            Client::ClaudeCode,
            "running"
        )));
        assert!(needs_clearing(&session(
            IdentityKind::Official,
            Client::ClaudeDesktop,
            "running"
        )));
    }

    #[test]
    fn a_relay_session_is_never_cleared_for_an_account_switch() {
        // 中转会话用的是你自己买的 Key、打第三方端点，跟切哪个官方账户
        // 毫无关系。收它换不到任何保护，却会把正在写的对话弄丢。
        assert!(!needs_clearing(&session(
            IdentityKind::Relay,
            Client::ClaudeCode,
            "running"
        )));
    }

    #[test]
    fn codex_is_not_cleared_either() {
        // Codex 有自己的登录目录，官方槽位换不到它头上。
        assert!(!needs_clearing(&session(
            IdentityKind::Official,
            Client::Codex,
            "running"
        )));
    }

    fn target(pid: u32, role: Role) -> KillTarget {
        KillTarget {
            process_created: 1,
            pid,
            name: "claude.exe".into(),
            path: None,
            evidence: Evidence::AnthropicSigned,
            role,
        }
    }

    #[test]
    fn closing_the_desktop_leaves_terminal_sessions_and_the_bridge_alone() {
        // 三边跑的都可能叫 claude.exe / 都是 Anthropic 签名 —— 分得开它们的只有 role。
        // 为了以中转打开桌面端而把终端里正在写的 Claude Code 一起收掉，是这个按钮
        // 最不能犯的错。
        let kept = only_desktop(vec![
            target(1, Role::Desktop),
            target(2, Role::Code),
            target(3, Role::Bridge),
            target(4, Role::Desktop),
        ]);
        assert_eq!(kept.iter().map(|t| t.pid).collect::<Vec<_>>(), vec![1, 4]);
    }

    fn pids(v: &[KillTarget]) -> Vec<u32> {
        v.iter().map(|t| t.pid).collect()
    }

    #[test]
    fn the_four_scopes_take_different_processes() {
        // 2026-09-25：切 Claude 账户原来用的是门禁那一档，把反重力 IDE 一起关了，
        // 确认框却只数 Claude 的三类。三件事三个范围，钉在这里。
        let all = || {
            vec![
                target(1, Role::Desktop),
                target(2, Role::Code),
                target(3, Role::Bridge),
                target(4, Role::Antigravity),
                target(5, Role::Code), // 中转会话的
            ]
        };
        let relay = |pid: u32| pid == 5;

        assert_eq!(
            pids(&in_scope(all(), Scope::Everything, relay)),
            vec![1, 2, 3, 4, 5],
            "使用者手点一键关闭：全收"
        );
        assert_eq!(
            pids(&in_scope(all(), Scope::Claude, relay)),
            vec![1, 2, 3, 5],
            "Claude 页关闭：只收 Claude 桌面端、CLI 与桥接，保留反重力"
        );
        assert_eq!(
            pids(&in_scope(all(), Scope::AccountSwitch, relay)),
            vec![1, 2, 3],
            "切 Claude 账户：只收 Claude 的，中转与反重力都不碰"
        );
        assert_eq!(
            pids(&in_scope(all(), Scope::Gate { antigravity: true }, relay)),
            vec![1, 2, 3, 4],
            "门禁关停：中转不收，反重力归门禁时收"
        );
        assert_eq!(
            pids(&in_scope(all(), Scope::Gate { antigravity: false }, relay)),
            vec![1, 2, 3],
            "反重力移出了门禁：门禁关停不许再按目录收它"
        );
    }

    #[test]
    fn the_unfinished_message_says_the_account_was_not_switched() {
        // 只报「PID 1234: 拒绝访问」的话，使用者没法判断自己现在在哪个账户上 ——
        // 而那正是他点那一下想知道的事。
        let text = unfinished_detail(&[(1234, "拒绝访问".into()), (5678, "超时".into())]);
        assert!(text.contains("账户未切换"), "{text}");
        assert!(text.contains("1234") && text.contains("拒绝访问"), "{text}");
        assert!(text.contains("5678"), "失败的每一个都要列出来：{text}");
        assert!(!text.contains("**"), "传给界面的是纯文本");
    }
    use super::*;

    const DD: &str = r"C:\Users\me\AppData\Local\ClaudeTavernBridge";

    fn proc(name: &str, cmd: Option<&str>, signer: Option<&str>) -> RawProcess {
        RawProcess {
            created: 1,
            pid: 1234,
            ppid: 1,
            name: name.into(),
            path: Some(format!(r"C:\x\{name}")),
            cmdline: cmd.map(String::from),
            signer: signer.map(String::from),
        }
    }

    #[test]
    fn anthropic_signature_is_enough() {
        let p = proc(
            "claude.exe",
            None,
            Some("CN=Anthropic PBC, O=Anthropic PBC"),
        );
        assert_eq!(classify(&p, DD, None), Some(Evidence::AnthropicSigned));
    }

    #[test]
    fn bridge_plus_data_dir_is_enough() {
        let cmd = format!(r"python.exe -u C:\proj\bridge.py --data-dir {DD} --port 5001");
        let p = proc("python.exe", Some(&cmd), None);
        assert_eq!(classify(&p, DD, None), Some(Evidence::BridgeAndDataDir));
    }

    #[test]
    fn bridge_without_data_dir_is_spared() {
        // 别人的 bridge.py —— 只有一条证据，不能动。
        let p = proc(
            "python.exe",
            Some(r"python.exe -u D:\other\bridge.py"),
            None,
        );
        assert_eq!(classify(&p, DD, None), None);
    }

    #[test]
    fn data_dir_without_bridge_is_spared() {
        let cmd = format!(r"python.exe -u other.py --data-dir {DD}");
        let p = proc("python.exe", Some(&cmd), None);
        assert_eq!(classify(&p, DD, None), None);
    }

    #[test]
    fn claude_exe_is_taken_even_when_its_signature_cannot_be_read() {
        // 宁可错杀（2026-11-13，使用者定的）：签名读不出（正在更新、被占着、以管理员身份跑
        // 所以连路径都读不到）原来一律放过，界面上写进「放过了 N 个」，关完还剩着。
        let p = proc("claude.exe", Some("claude.exe --help"), None);
        assert_eq!(classify(&p, DD, None), Some(Evidence::NameOrLocation));
        let unreadable = RawProcess {
            path: None,
            ..proc("Claude.EXE", None, None)
        };
        assert_eq!(
            classify(&unreadable, DD, None),
            Some(Evidence::NameOrLocation)
        );
    }

    #[test]
    fn files_in_the_desktop_install_dir_are_taken_but_other_updaters_are_not() {
        let local = std::path::Path::new(r"C:\Users\me\AppData\Local");
        let at = |path: &str| RawProcess {
            path: Some(path.into()),
            ..proc("Update.exe", None, None)
        };
        assert_eq!(
            classify(
                &at(r"C:\Users\me\AppData\Local\AnthropicClaude\Update.exe"),
                DD,
                Some(local)
            ),
            Some(Evidence::NameOrLocation)
        );
        // 别家 Squirrel 应用（Discord、Slack……）的 Update.exe 跟 Claude 没关系：宁可错杀不跨到别人家。
        assert_eq!(
            classify(
                &at(r"C:\Users\me\AppData\Local\Discord\Update.exe"),
                DD,
                Some(local)
            ),
            None
        );
    }

    #[test]
    fn a_claude_bridge_outside_our_data_dir_is_taken() {
        // 使用者自己的脚本起的 Claude 桥接：数据目录不是本项目的，原来「摸不着」。
        let p = proc(
            "python.exe",
            Some(r"python.exe -u I:\tavern\claude-pro-rp\bridge.py --port 5001"),
            None,
        );
        assert_eq!(classify(&p, DD, None), Some(Evidence::BridgeAndDataDir));
    }

    #[test]
    fn bun_running_claude_code_is_taken() {
        let p = proc(
            "bun.exe",
            Some(
                r"bun C:\Users\me\.bun\install\global\node_modules\@anthropic-ai\claude-code\cli.js",
            ),
            None,
        );
        assert_eq!(classify(&p, DD, None), Some(Evidence::NpmPackage));
    }

    #[test]
    fn unrelated_signer_is_spared() {
        let p = proc("python.exe", None, Some("CN=Python Software Foundation"));
        assert_eq!(classify(&p, DD, None), None);
    }

    #[test]
    fn path_case_differences_still_match() {
        let cmd =
            r"python.exe -u bridge.py --data-dir c:\users\me\appdata\local\claudetavernbridge";
        let p = proc("python.exe", Some(cmd), None);
        assert_eq!(classify(&p, DD, None), Some(Evidence::BridgeAndDataDir));
    }

    // ---------------------------------------------------------- triage

    #[test]
    fn self_and_ancestors_are_never_killed() {
        // 证据是够的 —— 但它是面板自己的祖先，收了会把面板一起带走。
        let p = proc("claude.exe", None, Some("CN=Anthropic PBC"));
        match triage(&p, DD, None, &[9999, 1234, 7]) {
            Triage::Spare(why) => assert!(why.contains("祖先"), "理由要说清为什么放过：{why}"),
            other => panic!("祖先链上的进程不能被收：{other:?}"),
        }
    }

    #[test]
    fn evidence_still_kills_when_not_an_ancestor() {
        let p = proc("claude.exe", None, Some("CN=Anthropic PBC"));
        assert_eq!(
            triage(&p, DD, None, &[9999, 7]),
            Triage::Kill(Evidence::AnthropicSigned)
        );
    }

    #[test]
    fn spare_reason_survives_for_unrelated_processes() {
        // 宁可错杀也只在 Claude 里错杀：别人的 python.exe 照旧放过，并说清为什么。
        let p = proc("python.exe", Some("python.exe server.py"), None);
        match triage(&p, DD, None, &[]) {
            Triage::Spare(why) => assert!(why.contains("没有任何关系"), "{why}"),
            other => panic!("跟 Claude 无关就必须放过：{other:?}"),
        }
    }

    // ------------------------------------------------- 子孙进程（宁可错杀）

    fn row(pid: u32, ppid: u32, created: u64, name: &str) -> TreeRow {
        TreeRow {
            pid,
            ppid,
            name: name.into(),
            path: Some(format!(r"C:\x\{name}")),
            created,
        }
    }

    fn born(pid: u32, role: Role, created: u64) -> KillTarget {
        KillTarget {
            process_created: created,
            ..target(pid, role)
        }
    }

    #[test]
    fn children_and_grandchildren_of_a_target_are_taken_with_its_role() {
        // Claude Code 起的 MCP 服务器（node.exe）和它再起的命令行：原来按证据认不出，留在原地。
        let targets = vec![born(10, Role::Code, 100)];
        let tree = vec![
            row(10, 1, 100, "claude.exe"),
            row(11, 10, 110, "node.exe"),
            row(12, 11, 120, "cmd.exe"),
            row(13, 99, 130, "node.exe"),  // 别人的孩子
            row(14, 10, 50, "python.exe"), // 比「父亲」还早：PID 复用造出来的假亲戚
        ];
        let got = descendants(&targets, &tree, &[]);
        assert_eq!(pids(&got), vec![11, 12]);
        assert!(got
            .iter()
            .all(|t| t.role == Role::Code && t.evidence == Evidence::Descendant));
        assert_eq!(got[0].process_created, 110, "带上它自己的创建时间去核身份");
    }

    #[test]
    fn the_panel_and_its_ancestors_are_never_swept_up() {
        // 面板被某个 Claude 拉起时，面板就是那个 Claude 的孩子：不收、也不往下走。
        let targets = vec![born(10, Role::Code, 100)];
        let tree = vec![
            row(10, 1, 100, "claude.exe"),
            row(11, 10, 110, "qb-gate.exe"),
            row(12, 11, 120, "powershell.exe"),
        ];
        assert!(descendants(&targets, &tree, &[11, 10, 1]).is_empty());
    }

    #[test]
    fn descendants_stay_inside_the_scope_of_their_root() {
        // 宁可错杀不跨范围：反重力拉起的子进程不会因为「是谁的孩子」被 Claude 页的关闭收走。
        let targets = vec![born(1, Role::Desktop, 10), born(2, Role::Antigravity, 10)];
        let tree = vec![row(3, 1, 20, "node.exe"), row(4, 2, 20, "node.exe")];
        let mut all = targets.clone();
        all.extend(descendants(&targets, &tree, &[]));
        assert_eq!(pids(&in_scope(all, Scope::Claude, |_| false)), vec![1, 3]);
    }

    #[test]
    fn failures_without_a_pid_read_as_plain_sentences() {
        let text = describe_failures(&[
            (1234, "拒绝访问".into()),
            (0, "停 Claude 酒馆桥接：端口被占".into()),
        ]);
        assert_eq!(text, "PID 1234: 拒绝访问；停 Claude 酒馆桥接：端口被占");
    }

    // ------------------------------------------------- PowerShell 输出形状
    //
    // 这三条守的是「一键关闭一直显示 0 个进程」那个坑：Windows PowerShell 5.1
    // 的 ConvertTo-Json 输出形状很挑，解不出来就静默变成 0 个。

    #[test]
    fn snapshot_parses_multi_element_output() {
        let raw = r#"{"SelfChain":[10,4],"Procs":[
            {"ProcessId":1,"ParentId":10,"Name":"claude.exe","ExecutablePath":"C:\\a.exe","CommandLine":null,"Signer":"CN=Anthropic PBC"},
            {"ProcessId":2,"ParentId":1,"Name":"node.exe","ExecutablePath":null,"CommandLine":"node x","Signer":null}]}"#;
        let snap: Snapshot = serde_json::from_str(raw).expect("多元素必须解得开");
        assert_eq!(snap.self_chain, vec![10, 4]);
        assert_eq!(snap.procs.len(), 2);
        assert_eq!(snap.procs[1].name, "node.exe");
        // 转义反斜杠要还原成真路径，不能停在字面量上。
        assert_eq!(snap.procs[0].path.as_deref(), Some(r"C:\a.exe"));
    }

    #[test]
    fn snapshot_parses_single_element_output() {
        // 5.1 上单元素最容易退化成裸对象。真退化了这条会先红。
        let raw =
            r#"{"SelfChain":[10],"Procs":[{"ProcessId":1,"ParentId":10,"Name":"claude.exe"}]}"#;
        let snap: Snapshot = serde_json::from_str(raw).expect("单元素必须解得开");
        assert_eq!(snap.procs.len(), 1);
        assert_eq!(snap.self_chain, vec![10]);
    }

    #[test]
    fn snapshot_parses_empty_output() {
        let snap: Snapshot = serde_json::from_str(r#"{"SelfChain":[],"Procs":[]}"#).unwrap();
        assert!(snap.procs.is_empty());
        assert!(snap.self_chain.is_empty());
    }

    #[test]
    fn script_does_not_use_powershell_7_only_switches() {
        // -AsArray 要到 PowerShell 6.2 才有。5.1 上它让整条管线报错、
        // stdout 全空，而调用方看到的只是「0 个进程」。
        // 注释里提到 -AsArray 是在解释为什么不能用它，所以只能断言
        // **真正那一行调用**没用上，不能断言全文没出现过。
        let call = SCRIPT
            .lines()
            .find(|l| l.trim_start().starts_with("ConvertTo-Json"))
            .expect("脚本里得有一行 ConvertTo-Json");
        assert!(!call.contains("-AsArray"), "5.1 上没有 -AsArray：{call}");
        assert!(
            call.contains("-InputObject"),
            "必须用 -InputObject，管道形式单元素会退化成裸对象：{call}"
        );
    }

    #[test]
    fn script_covers_node_exe() {
        // npm 装的 Claude Code 跑起来是 node.exe，漏了它就漏掉一整类会话。
        assert!(SCRIPT.contains("node.exe"));
        assert!(SCRIPT.contains("bun.exe"));
    }

    #[test]
    fn script_takes_creation_time_from_cim_and_ships_the_whole_tree() {
        // 逐个 Get-Process 取 StartTime：进程正在退出或读不到时拿到 0，
        // 执行时报「缺少进程创建时间，拒绝仅凭 PID 终止」（2026-11-13 前的高频报错之一）。
        // 注释里提到 Get-Process 是在解释为什么不用它，只看真正执行的行。
        assert!(
            !SCRIPT
                .lines()
                .filter(|l| !l.trim_start().starts_with('#'))
                .any(|l| l.contains("Get-Process")),
            "创建时间只从 CIM 拿"
        );
        assert!(SCRIPT.contains("CreationDate"));
        assert!(SCRIPT.contains("Tree = $tree"), "要带整张进程树去找子孙");
        assert!(
            !SCRIPT.contains('"'),
            "整段走 -Command 传参，脚本里不许有双引号"
        );
    }

    #[test]
    fn snapshot_parses_the_process_tree() {
        let raw = r#"{"SelfChain":[10],"Procs":[],"Tree":[
            {"ProcessId":11,"ParentId":10,"Name":"node.exe","ExecutablePath":null,"Created":134390631015106830},
            {"ProcessId":12,"ParentId":11,"Name":"cmd.exe","ExecutablePath":"C:\\Windows\\System32\\cmd.exe","Created":0}]}"#;
        let snap: Snapshot = serde_json::from_str(raw).unwrap();
        assert_eq!(snap.tree.len(), 2);
        // FILETIME 超过 JS 安全整数，但 Rust 这边按 u64 原样解，一位都不能丢。
        assert_eq!(snap.tree[0].created, 134390631015106830);
        assert_eq!(snap.tree[1].ppid, 11);
        // 老形状（没有 Tree）照样解得开。
        let old: Snapshot = serde_json::from_str(r#"{"SelfChain":[],"Procs":[]}"#).unwrap();
        assert!(old.tree.is_empty());
    }

    #[test]
    fn script_has_a_self_pid_placeholder_to_fill() {
        // 忘了替换的话 PowerShell 会在 $cur = __SELF_PID__ 上语法报错，
        // 那时候祖先链是空的，面板就可能把自己收掉。
        assert!(SCRIPT.contains("__SELF_PID__"));
        let filled = SCRIPT.replace("__SELF_PID__", "4242");
        assert!(!filled.contains("__SELF_PID__"));
    }

    #[test]
    fn empty_data_dir_does_not_match_everything() {
        // data_dir 取不到时不能退化成「命令行里有 bridge.py 就杀」。
        let p = proc("python.exe", Some("python.exe -u bridge.py"), None);
        assert_eq!(classify(&p, "", None), None);
    }

    // ---------------------------------------------------------- ③ npm

    #[test]
    fn npm_claude_code_is_recognised_by_runtime_plus_package_path() {
        // node.exe 是 OpenJS 签名的，① 永远认不出 npm 装的 Claude Code。
        let cmd = r#""C:\Program Files\nodejs\node.exe" C:\Users\me\AppData\Roaming\npm\node_modules\@anthropic-ai\claude-code\cli.js"#;
        let p = proc("node.exe", Some(cmd), Some("CN=OpenJS Foundation"));
        assert_eq!(classify(&p, DD, None), Some(Evidence::NpmPackage));
        // 正斜杠写法也要认。
        let p = proc(
            "node.exe",
            Some("node C:/x/node_modules/@anthropic-ai/claude-code/cli.js"),
            None,
        );
        assert_eq!(classify(&p, DD, None), Some(Evidence::NpmPackage));
    }

    #[test]
    fn node_alone_or_package_path_alone_is_not_enough() {
        // 只有 node.exe：满地都是。
        let p = proc("node.exe", Some(r"node C:\work\server.js"), None);
        assert_eq!(classify(&p, DD, None), None);
        // 只有那串路径、但进程不是 node：可能只是别的程序把它当参数传了一下。
        let p = proc(
            "code.exe",
            Some(
                r"code.exe C:\Users\me\AppData\Roaming\npm\node_modules\@anthropic-ai\claude-code\README.md",
            ),
            None,
        );
        assert_eq!(classify(&p, DD, None), None);
        // 名字相近的别的包不算。
        let p = proc(
            "node.exe",
            Some(r"node C:\x\node_modules\@anthropic-ai\sdk\index.js"),
            None,
        );
        assert_eq!(classify(&p, DD, None), None);
    }

    // ---------------------------------------------------------- 角色

    #[test]
    fn roles_tell_desktop_from_code() {
        let local = std::path::Path::new(r"C:\Users\me\AppData\Local");
        let roaming = if cfg!(windows) {
            std::path::Path::new(r"C:\Users\me\AppData\Roaming")
        } else {
            std::path::Path::new("/Users/me/Library/Application Support")
        };
        let at = |path: &str| RawProcess {
            created: 1,
            pid: 1,
            ppid: 0,
            name: "claude.exe".into(),
            path: Some(path.into()),
            cmdline: None,
            signer: Some("CN=Anthropic PBC".into()),
        };
        let role = |path: &str| {
            role_of(
                &at(path),
                Evidence::AnthropicSigned,
                Some(local),
                Some(roaming),
            )
        };

        #[cfg(windows)]
        assert_eq!(
            role(r"C:\Users\me\AppData\Local\AnthropicClaude\app-1.49585.0\claude.exe"),
            Role::Desktop
        );
        // 桌面端 Code 页拉起的会话归桌面端。
        let desktop_cli = if cfg!(windows) {
            r"C:\Users\me\AppData\Roaming\Claude\claude-code\2.1.266\claude.exe".to_string()
        } else {
            roaming
                .join("Claude")
                .join("claude-code")
                .join("2.1.266")
                .join(crate::install::managed::App::ClaudeCode.exe_name())
                .display()
                .to_string()
        };
        assert_eq!(role(&desktop_cli), Role::Desktop);
        assert_eq!(
            role(if cfg!(windows) {
                r"C:\Users\me\.local\bin\claude.exe"
            } else {
                "/Users/me/.local/bin/claude"
            }),
            Role::Code
        );

        let bridge = proc("python.exe", Some("x"), None);
        assert_eq!(
            role_of(
                &bridge,
                Evidence::BridgeAndDataDir,
                Some(local),
                Some(roaming)
            ),
            Role::Bridge
        );
        assert_eq!(
            role_of(&bridge, Evidence::NpmPackage, Some(local), Some(roaming)),
            Role::Code
        );
    }

    // ------------------------------------------------------- 桌面端进程

    #[cfg(windows)]
    #[test]
    fn desktop_rows_are_filtered_in_rust_not_in_the_script() {
        let local = std::path::Path::new(r"C:\Users\Demo'Quote\AppData\Local");
        let raw = r#"[
            {"ProcessId":10,"ExecutablePath":"C:\\Users\\Demo'Quote\\AppData\\Local\\AnthropicClaude\\app-1.2.3\\claude.exe"},
            {"ProcessId":11,"ExecutablePath":"C:\\Users\\Demo'Quote\\.local\\bin\\claude.exe"},
            {"ProcessId":12,"ExecutablePath":null},
            {"ProcessId":13,"ExecutablePath":"C:\\Users\\Demo'Quote\\AppData\\Local\\AnthropicClaude\\Update.exe"}
        ]"#;
        let got = parse_desktop_rows(raw, Some(local)).unwrap();
        assert_eq!(
            got.iter().map(|(p, _)| *p).collect::<Vec<_>>(),
            vec![10, 13]
        );
        // 用户名里的单引号不能再让任何东西坏掉 —— 脚本里压根没有路径。
        assert!(!DESKTOP_SCRIPT.contains("-like"));
    }

    #[test]
    fn desktop_rows_distinguish_none_from_error() {
        assert!(parse_desktop_rows("[]", None).unwrap().is_empty());
        assert!(
            parse_desktop_rows("", None).is_err(),
            "空输出只可能是出错了"
        );
        assert!(parse_desktop_rows("not json", None).is_err());
    }

    #[test]
    fn version_named_native_cli_is_inspected_but_inventory_alone_never_authorizes_killing() {
        use std::{collections::BTreeSet, path::PathBuf};
        let path = PathBuf::from("/Users/fixture/.local/share/claude/versions/2.1.322");
        let installed = BTreeSet::from([path.clone()]);
        assert!(macos_claude_candidate(&path, &installed));
        assert!(!macos_claude_candidate(
            &PathBuf::from("/tmp/2.1.322"),
            &installed
        ));
        let mut process = RawProcess {
            path: Some(path.to_string_lossy().into_owned()),
            name: "2.1.322".into(),
            ..Default::default()
        };
        assert_eq!(classify(&process, DD, None), None);
        process.signer = Some("Anthropic".into());
        assert_eq!(
            classify(&process, DD, None),
            Some(Evidence::AnthropicSigned)
        );
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn macos_desktop_profile_lookalikes_remain_independent_cli_processes() {
        let roaming = std::path::Path::new("/Users/Test/Library/Application Support");
        for relative in [
            "Claude Code/claude-code/2.1.322/claude",
            "Claude/other/claude",
            "Claude-other/other/claude",
        ] {
            let process = RawProcess {
                path: Some(roaming.join(relative).display().to_string()),
                ..Default::default()
            };
            assert_eq!(
                role_of(&process, Evidence::AnthropicSigned, None, Some(roaming)),
                Role::Code
            );
        }
    }

    #[test]
    fn desktop_script_uses_the_51_safe_json_form() {
        let call = DESKTOP_SCRIPT
            .lines()
            .find(|l| l.trim_start().starts_with("ConvertTo-Json"))
            .unwrap();
        assert!(
            call.contains("-InputObject") && !call.contains("-AsArray"),
            "{call}"
        );
        // 整段脚本走 -Command 传参，双引号要过一轮命令行转义 —— 干脆一个都不要。
        assert!(!DESKTOP_SCRIPT.contains('"'), "脚本里不许有双引号");
    }

    /// 反重力按**安装目录**认，不按签名、不按名字：语言服务器多半没签名，
    /// 而别的 IDE 也有叫 `language_server.exe` 的东西。
    #[test]
    fn antigravity_is_recognised_by_install_directory_only() {
        use crate::install::antigravity::Product;
        let local = std::path::Path::new(r"C:\Users\me\AppData\Local");
        let hub_dir = Product::Hub.dir(local);
        let ide_dir = Product::Ide.dir(local);
        // Windows 上照旧用 0.25.17 的原样路径；macOS 用 .app 包里的对应位置。
        let pick = |win: &str, mac: std::path::PathBuf| {
            if cfg!(windows) {
                win.to_string()
            } else {
                mac.display().to_string()
            }
        };
        let mk = |path: &str, name: &str, signer: Option<&str>| RawProcess {
            pid: 42,
            name: name.into(),
            path: Some(path.into()),
            signer: signer.map(String::from),
            created: 1,
            ..Default::default()
        };
        let hub = mk(
            &pick(
                r"C:\Users\me\AppData\Local\Programs\antigravity\Antigravity.exe",
                Product::Hub.launcher(local),
            ),
            "Antigravity.exe",
            Some("CN=Google LLC"),
        );
        assert_eq!(
            classify(&hub, DD, Some(local)),
            Some(Evidence::AntigravityInstall)
        );
        assert_eq!(
            role_of(&hub, Evidence::AntigravityInstall, Some(local), None),
            Role::Antigravity
        );
        // 语言服务器没签名也算。
        let ls = mk(
            &pick(
                r"C:\Users\me\AppData\Local\Programs\antigravity\resources\bin\language_server.exe",
                hub_dir.join("Contents/Resources/bin/language_server_macos_arm"),
            ),
            "language_server.exe",
            None,
        );
        assert_eq!(
            classify(&ls, DD, Some(local)),
            Some(Evidence::AntigravityInstall)
        );
        // IDE 目录下第三方壳留下的 original 也算。
        let orig = mk(
            &pick(
                r"C:\Users\me\AppData\Local\Programs\Antigravity IDE\Antigravity IDE.original.exe",
                ide_dir.join("Contents/MacOS/Antigravity IDE"),
            ),
            "Antigravity IDE.original.exe",
            Some("CN=Google LLC"),
        );
        assert_eq!(
            classify(&orig, DD, Some(local)),
            Some(Evidence::AntigravityInstall)
        );
        // 别处的同名文件不算 —— 不按名字认。
        let other = mk(
            &pick(
                r"C:\Users\me\AppData\Local\Programs\Windsurf\language_server.exe",
                hub_dir
                    .with_file_name("Windsurf.app")
                    .join("language_server.exe"),
            ),
            "language_server.exe",
            None,
        );
        assert_eq!(classify(&other, DD, Some(local)), None);
        let sibling = hub_dir.with_file_name(format!(
            "{}-copy",
            hub_dir.file_name().unwrap().to_string_lossy()
        ));
        let lookalike = mk(
            &sibling.join("language_server.exe").display().to_string(),
            "language_server.exe",
            None,
        );
        assert_eq!(classify(&lookalike, DD, Some(local)), None);
        // 不知道根目录就认不出（宁可放过）。
        assert_eq!(classify(&hub, DD, None), None);
    }

    /// 起 Hub 之前只关 Hub、起 IDE 之前只关 IDE：两个产品各自单实例，互不牵连。
    #[test]
    fn only_antigravity_can_be_narrowed_to_one_product() {
        use crate::install::antigravity::Product;
        let local = std::path::Path::new(r"C:\Users\me\AppData\Local");
        let t = |pid: u32, role: Role, path: &str| KillTarget {
            process_created: 1,
            pid,
            name: String::new(),
            path: Some(path.into()),
            evidence: Evidence::AntigravityInstall,
            role,
        };
        let all = vec![
            t(
                1,
                Role::Antigravity,
                &if cfg!(windows) {
                    r"C:\Users\me\AppData\Local\Programs\antigravity\Antigravity.exe".to_string()
                } else {
                    Product::Hub.launcher(local).display().to_string()
                },
            ),
            t(
                2,
                Role::Antigravity,
                &if cfg!(windows) {
                    r"C:\Users\me\AppData\Local\Programs\Antigravity IDE\Antigravity IDE.exe"
                        .to_string()
                } else {
                    Product::Ide.launcher(local).display().to_string()
                },
            ),
            t(
                3,
                Role::Desktop,
                r"C:\Users\me\AppData\Local\AnthropicClaude\claude.exe",
            ),
        ];
        let pids = |v: Vec<KillTarget>| v.into_iter().map(|t| t.pid).collect::<Vec<_>>();
        assert_eq!(
            pids(only_antigravity(all.clone(), None, Some(local))),
            vec![1, 2]
        );
        assert_eq!(
            pids(only_antigravity(
                all.clone(),
                Some(Product::Hub),
                Some(local)
            )),
            vec![1]
        );
        assert_eq!(
            pids(only_antigravity(
                all.clone(),
                Some(Product::Ide),
                Some(local)
            )),
            vec![2]
        );
        // 要分产品却没有根目录：一个都不收。
        assert!(only_antigravity(all, Some(Product::Hub), None).is_empty());
    }
}
