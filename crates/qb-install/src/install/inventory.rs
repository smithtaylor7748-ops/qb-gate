//! Claude 装在哪 —— 全项目**唯一**的一张位置表。
//!
//! # 为什么要有这个文件
//!
//! v0.7.x 之前，「Claude Code 装在哪」由四处各自维护，而且已经对不上：
//!
//! | 用途 | 原来查哪些位置 |
//! |---|---|
//! | 检测 `detect::claude_code` | 只查 `~\.local\bin` |
//! | 启动 `sillytavern::find_official_claude` | 记住的路径、`.local\bin`、桌面端带的副本、`Programs\Claude` |
//! | 上锁 `targets::lockable` | `.local\bin`、桌面端带的副本、桌面端存根、WinGet |
//! | 残留 `targets::stale_copies` | 两个目录 |
//!
//! 放到别人的机器上这会直接出事：只用 winget 装、没装桌面端的人，
//! 上锁表锁住了 WinGet 那份，启动表里却没有 WinGet —— 面板报
//! 「找不到官方 Claude Code 程序」，检测页报「未安装」，人被自己的工具关在门外。
//! 反过来，启动表里的 `Programs\Claude` 不在上锁表里：能启动、永远不上锁。
//!
//! 现在检测、启动、上锁、升级、残留清理都从这里拿。**加新位置只加在这里。**
//!
//! # 覆盖了哪些落点
//!
//! | 种类 | 位置 | 锁 | 启动 |
//! |---|---|:--:|:--:|
//! | `Native` | `~\.local\bin\claude.exe`（官方原生安装器） | ✅ | 1 |
//! | `NativeVersion` | `~\.local\share\claude\versions\<版本>` —— **是文件**，每个都是完整二进制 | ✅ | — |
//! | `Winget` | `%LOCALAPPDATA%` 与 `%ProgramFiles%` 下的 `WinGet\Packages\Anthropic.ClaudeCode*` 与 `WinGet\Links` | ✅ | 2 |
//! | `Scoop` | `~\scoop\apps\claude-code\<版本>\claude.exe` | ✅ | 3 |
//! | `Programs` | `%LOCALAPPDATA%\Programs\Claude\claude.exe`（旧脚本认的位置） | ✅ | 4 |
//! | `Path` | `PATH` 上找到的其它 `claude.exe`（旧脚本 `Get-Command claude.exe` 那一条） | ✅ | 5 |
//! | `DesktopManaged` | `%APPDATA%\Claude*\claude-code\<版本>\claude.exe` —— **每个桌面端资料目录都算** | ✅ | 6（只取当前那份） |
//! | `MsixManaged` | MSIX 版桌面端虚拟化目录里的同一种副本 | ✅ | — |
//! | `Npm` | `%APPDATA%\npm\claude.cmd` 与 `PATH` 上的 `claude.cmd` | ❌ | 7 |
//! | `NpmNative` | npm 包里自带的 `claude.exe`：`%APPDATA%\npm`、PATH 上自定义的全局前缀、`%ProgramFiles%\nodejs`、`NVM_SYMLINK` | ✅ | — |
//! | `ManagerNative` | 同一种 `claude.exe`，但在 pnpm 仓、Yarn / Bun / Volta 的全局目录、nvm-windows 没在用的那几个 Node 版本里（2026-10-27） | ✅ | — |
//! | `Editor` | VS Code / Cursor / Windsurf 等扩展自带的 `claude.exe` | ✅ | — |
//! | `DesktopStub` | `%LOCALAPPDATA%\AnthropicClaude\claude.exe`（桌面端存根） | ✅ | — |
//!
//! 永远不收：`AnthropicClaude\app-*` 下那份（加 Deny 桌面端开新窗口就崩，档案 §1 第 2 条）、
//! 任何 Electron 应用目录里的 `claude.exe`（同一个道理）、`claude-code-cli\` 下的 vendored 副本。
//!
//! ⚠ `Npm` 不能锁：它是批处理，真正跑的是 `node.exe`。给 `.cmd` 加 Deny ExecuteFile
//! 挡不住 `cmd.exe` 把它当文本读进去执行。界面上要如实说「执行锁管不到这一份」。
//!
//! ⚠ `MsixManaged` 与 `Editor` 两类的具体目录布局**没有在实机上见过**，
//! 是按各自的安装机制推出来的。本机没有这两类，所以它们只会多扫几个不存在的目录。
//!
//! # 只读文件系统
//!
//! [`scan`] 只做 `read_dir` / `metadata`，不跑任何程序、不联网。根目录全部来自
//! [`Roots`]，单测用临时目录搭一棵假树喂进来 —— 档案 §1 第 8 条：
//! 单测不许碰真实的运行期状态。

use serde::Serialize;
use std::path::{Path, PathBuf};
use ts_rs::TS;

/// 扫描的起点。平时用 [`Roots::current`]，单测自己搭。
#[derive(Debug, Clone, Default)]
pub struct Roots {
    pub home: Option<PathBuf>,
    /// `%APPDATA%`
    pub roaming: Option<PathBuf>,
    /// `%LOCALAPPDATA%`
    pub local: Option<PathBuf>,
    /// `%ProgramFiles%` 等（机器级 winget 装在这下面）。
    pub program_files: Vec<PathBuf>,
    /// `PATH` 里的目录。
    pub path_dirs: Vec<PathBuf>,
    /// Scoop 根目录：`$env:SCOOP`，没设就是 `~\scoop`。
    pub scoop: Option<PathBuf>,
    /// 面板托管的 Claude Code 目录（2026-11-05 起按软件：`managed::app_dir_of(ClaudeCode)`）。
    pub managed_claude: Option<PathBuf>,
    /// 面板托管的 Codex CLI 目录（同上，按软件）。
    pub managed_codex: Option<PathBuf>,
    /// `%ProgramData%`：全局 Scoop 默认装在它下面的 `scoop`（2026-10-27）。
    pub program_data: Option<PathBuf>,
    /// 几家 Node 管理器认的目录变量（2026-10-27，阶段 7 · X3）：`PNPM_HOME`、`NVM_HOME`、`NVM_SYMLINK`、
    /// `VOLTA_HOME`、`SCOOP_GLOBAL`。没设的不在里面。
    pub env: Vec<(String, PathBuf)>,
}

/// [`Roots::env`] 收哪几个。
const ENV_DIRS: [&str; 5] = [
    "PNPM_HOME",
    "NVM_HOME",
    "NVM_SYMLINK",
    "VOLTA_HOME",
    "SCOOP_GLOBAL",
];

impl Roots {
    pub fn current() -> Self {
        fn env_dir(k: &str) -> Option<PathBuf> {
            std::env::var_os(k)
                .map(PathBuf::from)
                .filter(|p| !p.as_os_str().is_empty())
        }
        let mut program_files: Vec<PathBuf> = Vec::new();
        for k in ["ProgramW6432", "ProgramFiles", "ProgramFiles(x86)"] {
            if let Some(p) = env_dir(k) {
                if !program_files.iter().any(|q| norm(q) == norm(&p)) {
                    program_files.push(p);
                }
            }
        }
        let home = dirs::home_dir();
        let scoop = env_dir("SCOOP").or_else(|| home.as_ref().map(|h| h.join("scoop")));
        #[cfg(not(target_os = "macos"))]
        let path_dirs = std::env::var_os("PATH")
            .map(|v| {
                std::env::split_paths(&v)
                    .filter(|p| !p.as_os_str().is_empty())
                    .collect()
            })
            .unwrap_or_default();
        #[cfg(target_os = "macos")]
        let path_dirs = super::macos_install::path_dirs();
        Self {
            home,
            roaming: dirs::config_dir(),
            local: dirs::data_local_dir(),
            program_files,
            path_dirs,
            scoop,
            managed_claude: Some(crate::settings::managed_app_dir("claude-code")),
            managed_codex: Some(crate::settings::managed_app_dir("codex")),
            program_data: env_dir("ProgramData"),
            env: ENV_DIRS
                .iter()
                .filter_map(|k| env_dir(k).map(|v| (k.to_string(), v)))
                .collect(),
        }
    }

    fn env(&self, key: &str) -> Option<&Path> {
        self.env
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case(key))
            .map(|(_, v)| v.as_path())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, TS)]
#[ts(export, rename = "InstallKind")]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    /// 面板自己装的那份：`<托管根目录>\claude-code\claude.exe`（v0.9.0）。启动优先级最高。
    Managed,
    /// 面板版本库里的旧版本（`<托管根>\claude-codeersions\<版本>\claude.exe`）。
    /// 只锁不启动 —— 它是留给回滚用的，不该被当成启动候选。
    ManagedVersion,
    Native,
    NativeVersion,
    Winget,
    Scoop,
    Programs,
    Path,
    DesktopManaged,
    MsixManaged,
    Npm,
    NpmNative,
    /// pnpm 仓、Yarn / Bun / Volta 的全局目录、nvm-windows 没在用的那几个 Node 版本里，npm 包自带的 `claude.exe`
    /// （2026-10-27，中转站重构阶段 7 · X3 的「重复安装诊断」，照 cc-switch `build_tool_search_paths` 认的那些地方）。
    ///
    /// 跟 [`Kind::NpmNative`] 一样**只锁不启动**：它是完整可执行的副本，漏锁就是绕过入口（`CLAUDE.md`「每一个完整可执行的
    /// claude.exe 副本都必须锁上」）。单独一类，是因为清外部副本时 `npm uninstall -g` 够不着它们 —— 得在装它的那个管理器里卸。
    ManagerNative,
    Editor,
    DesktopStub,
}

impl Kind {
    /// 能不能加执行锁。只有批处理启动器不能 —— 见文件头。
    pub fn lockable(self) -> bool {
        !matches!(self, Kind::Npm)
    }

    /// 面板会不会拿它来启动 Claude Code。
    ///
    /// `NativeVersion` 是安装器的版本库，`Editor` / `NpmNative` 是别的程序的内部件，
    /// 存根是桌面端 —— 这些都只锁不启动。
    pub fn launchable(self) -> bool {
        self.launch_rank().is_some()
    }

    /// 启动优先级，小的先用。`None` = 不拿来启动。
    fn launch_rank(self) -> Option<u8> {
        Some(match self {
            Kind::Managed => 0,
            Kind::Native => 1,
            Kind::Winget => 2,
            Kind::Scoop => 3,
            Kind::Programs => 4,
            Kind::Path => 5,
            Kind::DesktopManaged => 6,
            Kind::Npm => 7,
            _ => return None,
        })
    }
}

#[derive(Debug, Clone, Serialize, TS)]
#[ts(export, rename = "ClaudeInstall")]
pub struct Install {
    pub kind: Kind,
    pub path: PathBuf,
    pub lockable: bool,
    pub launchable: bool,
    /// 这一份是不是「启动 Claude Code」此刻会用的那份。
    pub preferred: bool,
}

// ---------------------------------------------------------------- 路径判断

/// 统一成小写反斜杠，只用于比较。
pub fn norm(p: &Path) -> String {
    if cfg!(target_os = "macos") {
        return p.to_string_lossy().into_owned();
    }
    p.to_string_lossy().to_lowercase().replace('/', "\\")
}

/// 判断两条路径是不是同一个位置（大小写与斜杠不敏感，不跟联结点）。
pub fn same_path(a: &Path, b: &Path) -> bool {
    norm(a).trim_end_matches('\\') == norm(b).trim_end_matches('\\')
}

/// `AnthropicClaude\app-<版本>\` 下的桌面端运行时副本。
///
/// **给它加 Deny ACE，桌面端开新窗口就崩**（档案 §1 第 2 条）。这条判断是
/// 把它排除在上锁清单之外的那道闸，`gate::lock_all` 里还有一道同样的保险。
pub fn is_desktop_runtime_copy(p: &Path) -> bool {
    norm(p).contains("\\anthropicclaude\\app-")
}

/// Squirrel 装的桌面端**现在用的那一版**：`<local>\AnthropicClaude\app-<最大版本>`，返回（版本号, 目录）。
///
/// **按数字比**（[`version_key`]）：按字符串比 `1.9.0` 会排在 `1.49585.0` 前面。Squirrel 更新会
/// 并排留下几个旧的 `app-*`（本机实测三个），存根起的是最大那个。没有 `AnthropicClaude`
/// （没装、或者是 MSIX 装的）→ `None`。
///
/// 软件页的版本号从这里拿 —— 位置表只有一张。
pub fn desktop_app_dir(local: &Path) -> Option<(String, PathBuf)> {
    desktop_app_dirs(local).into_iter().next()
}

/// Squirrel 装法下并排留着的**所有** `app-<版本>` 目录，新到旧（第一项就是 [`desktop_app_dir`]）。
///
/// 清 Claude 汉化残留（2026-09-27）要看每一个：上游只改当时最新的那个，Claude 自己更新之后，
/// 改过的那一版会作为旧目录留下来，上游的备份也跟着留在里面。
pub fn desktop_app_dirs(local: &Path) -> Vec<(String, PathBuf)> {
    let Ok(rd) = std::fs::read_dir(local.join("AnthropicClaude")) else {
        return Vec::new();
    };
    let mut out: Vec<(String, PathBuf)> = rd
        .filter_map(|e| e.ok())
        .filter(|e| e.path().is_dir())
        .filter_map(|e| {
            let name = e.file_name().into_string().ok()?;
            Some((name.strip_prefix("app-")?.to_string(), e.path()))
        })
        .collect();
    out.sort_by_key(|(v, _)| std::cmp::Reverse(version_key(v)));
    out
}

/// 这个目录是不是一个 Electron 应用（桌面端就是）。
///
/// 它里面的 `claude.exe` 是桌面端的主程序，不是 CLI —— 当成 CLI 去锁，
/// 效果跟锁 `app-*` 一样：新窗口起不来。
fn is_electron_dir(dir: &Path) -> bool {
    dir.join("resources").join("app.asar").exists()
        || dir.join("chrome_100_percent.pak").exists()
        || dir.join("v8_context_snapshot.bin").exists()
}

/// 酒馆桥接项目自带的 vendored 副本，不是官方二进制，桥接明确拒绝它。
fn is_vendored(p: &Path) -> bool {
    norm(p).contains("\\claude-code-cli\\")
}

/// 这个 `claude.exe` 该不该进清单。三类永远不收，见文件头。
fn excluded(p: &Path) -> bool {
    is_desktop_runtime_copy(p) || is_vendored(p) || p.parent().is_some_and(is_electron_dir)
}

/// 已经算过的 `<local>\AnthropicClaude` → 真实目录（键是 `norm(local)`）。
static DESKTOP_REAL: std::sync::Mutex<Vec<(String, Option<PathBuf>)>> =
    std::sync::Mutex::new(Vec::new());

/// `<local>\AnthropicClaude` 解析联结点之后的真实目录（2026-11-05：桌面端可以被搬到别的盘、
/// 原位置留一个目录联结点）。跟原位置是同一个、或者解析不了，都是 `None`。
///
/// 第一次用到时规范化一次并缓存；迁移 / 迁回之后调 [`refresh_desktop_real_dir`]。
pub fn desktop_real_dir(local: &Path) -> Option<PathBuf> {
    let key = norm(local);
    if let Ok(cache) = DESKTOP_REAL.lock() {
        if let Some((_, v)) = cache.iter().find(|(k, _)| *k == key) {
            return v.clone();
        }
    }
    let link = local.join("AnthropicClaude");
    let real = std::fs::canonicalize(&link).ok().map(|r| {
        let s = r.to_string_lossy().to_string();
        PathBuf::from(match s.strip_prefix(r"\\?\UNC\") {
            Some(rest) => format!(r"\\{rest}"),
            None => s.strip_prefix(r"\\?\").map(str::to_string).unwrap_or(s),
        })
    });
    let v = real.filter(|r| !same_path(r, &link));
    if let Ok(mut cache) = DESKTOP_REAL.lock() {
        cache.push((key, v.clone()));
    }
    v
}

/// 清掉 [`desktop_real_dir`] 的缓存（桌面端迁移 / 迁回之后）。
pub fn refresh_desktop_real_dir() {
    if let Ok(mut cache) = DESKTOP_REAL.lock() {
        cache.clear();
    }
}

/// 桌面端**进程**的可执行文件路径吗。
///
/// 看门狗「查不到 IP 立即关闭桌面端」和切换账户前的「桌面端还开着吗」都靠它。
/// 两种落点：
///
/// * Squirrel：`%LOCALAPPDATA%\AnthropicClaude\` 下的一切（存根、`app-*`、`Update.exe`）；
/// * MSIX：`…\WindowsApps\<包全名>\…`，包全名以 `Claude` / `Anthropic` 开头、带下划线
///   （`名称_版本_架构__发布者`）。**必须带下划线** —— `%LOCALAPPDATA%\Microsoft\WindowsApps\claude.exe`
///   是应用执行别名，那一段就叫 `claude.exe`，不能误认成包目录。
///
/// **纯字符串判断，不拼进任何脚本。** 旧版把前缀拼进 PowerShell 的单引号串里
/// 再用 `-like` 比，用户名带 `'` 就是语法错误、带 `[` `]` 就被当成通配符，
/// 而错误全被丢掉 —— 日志写着「收摊」，桌面端其实还开着。
pub fn is_desktop_process_path(path: &Path, local: Option<&Path>) -> bool {
    if cfg!(target_os = "macos") {
        return super::macos_install::bundle("Claude")
            .is_some_and(|bundle| desktop_bundle_contains(path, &bundle));
    }
    let p = norm(path);
    if let Some(l) = local {
        // 原位置，和它解析联结点之后的真实位置（桌面端被面板搬走之后，两条都算桌面端）。
        let mut dirs = vec![l.join("AnthropicClaude")];
        dirs.extend(desktop_real_dir(l));
        for d in dirs {
            let prefix = format!("{}\\", norm(&d).trim_end_matches('\\'));
            if p.starts_with(&prefix) {
                return true;
            }
        }
    }
    const WA: &str = "\\windowsapps\\";
    if let Some(i) = p.find(WA) {
        let rest = &p[i + WA.len()..];
        if let Some((comp, tail)) = rest.split_once('\\') {
            return !tail.is_empty()
                && comp.contains('_')
                && (comp.starts_with("claude") || comp.starts_with("anthropic"));
        }
    }
    false
}

fn desktop_bundle_contains(path: &Path, bundle: &Path) -> bool {
    path.starts_with(bundle.join("Contents"))
}

/// 桌面端带的 CLI 副本（`%APPDATA%\Claude*\claude-code\…`）吗。
///
/// 它们是桌面端 Code 页拉起的会话，归桌面端所有：一键关闭与切账户报「关掉了什么」时
/// 算桌面端的；清外部副本时也不碰它们。
pub fn is_desktop_managed_path(path: &Path, roaming: Option<&Path>) -> bool {
    let Some(r) = roaming else {
        return false;
    };
    if cfg!(target_os = "macos") {
        let Ok(relative) = path.strip_prefix(r) else {
            return false;
        };
        let mut components = relative.components();
        let Some(profile) = components.next().and_then(|c| c.as_os_str().to_str()) else {
            return false;
        };
        return (profile == "Claude" || profile.starts_with("Claude-"))
            && components
                .next()
                .is_some_and(|c| c.as_os_str() == "claude-code");
    }
    let p = norm(path);
    let root = format!("{}\\", norm(r).trim_end_matches('\\'));
    let Some(rest) = p.strip_prefix(&root) else {
        return false;
    };
    let Some((profile, tail)) = rest.split_once('\\') else {
        return false;
    };
    (profile == "claude" || profile.starts_with("claude-")) && tail.starts_with("claude-code\\")
}

/// 版本号按数字比。`2.1.100` 必须排在 `2.1.99` 后面，`1.49585.0` 必须排在 `1.9.0` 后面 ——
/// 按字符串比这两条都是反的。
pub fn version_key(s: &str) -> Vec<u64> {
    s.split(|c: char| !c.is_ascii_digit())
        .filter(|x| !x.is_empty())
        .filter_map(|x| x.parse().ok())
        .collect()
}

/// `versions\` 下的文件名只收版本号形状的，免得把下载中的临时文件也算进来。
fn looks_like_version(name: &str) -> bool {
    name.contains('.') && name.chars().all(|c| c.is_ascii_digit() || c == '.')
}

// ---------------------------------------------------------------- 目录工具

fn entries(dir: &Path) -> Vec<std::fs::DirEntry> {
    std::fs::read_dir(dir)
        .map(|rd| rd.filter_map(|e| e.ok()).collect())
        .unwrap_or_default()
}

fn subdirs(dir: &Path) -> Vec<PathBuf> {
    let mut v: Vec<PathBuf> = entries(dir)
        .into_iter()
        .map(|e| e.path())
        .filter(|p| p.is_dir())
        .collect();
    v.sort();
    v
}

fn name_lower(p: &Path) -> String {
    p.file_name()
        .map(|n| n.to_string_lossy().to_lowercase())
        .unwrap_or_default()
}

#[cfg(windows)]
fn is_reparse_point(p: &Path) -> bool {
    use std::os::windows::fs::MetadataExt;
    const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x0000_0400;
    std::fs::symlink_metadata(p)
        .is_ok_and(|m| m.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0)
}

#[cfg(not(windows))]
fn is_reparse_point(p: &Path) -> bool {
    std::fs::symlink_metadata(p).is_ok_and(|m| m.file_type().is_symlink())
}

/// 在 `dir` 下往深处找名叫 `name` 的文件。限深度，扩展目录里可能有上千个文件。
fn find_named(dir: &Path, name: &str, depth: u32) -> Vec<PathBuf> {
    let mut out = Vec::new();
    for e in entries(dir) {
        let p = e.path();
        if p.is_dir() {
            if depth > 0 && !is_reparse_point(&p) {
                out.extend(find_named(&p, name, depth - 1));
            }
        } else if name_lower(&p) == name {
            out.push(p);
        }
    }
    out
}

/// `<parent>\<版本>\claude.exe` —— 桌面端带的副本就是这个形状。
fn versioned_exes(parent: &Path) -> Vec<PathBuf> {
    subdirs(parent)
        .into_iter()
        .map(|d| d.join("claude.exe"))
        .filter(|p| p.is_file())
        .collect()
}

/// 编辑器扩展目录。都在 `~\<这个>\extensions\` 下。
const EDITOR_DIRS: [&str; 7] = [
    ".vscode",
    ".vscode-insiders",
    ".vscode-oss",
    ".cursor",
    ".windsurf",
    ".trae",
    ".kiro",
];

// ------------------------------------------------- npm 包自带的那份（2026-10-27）

/// 「在用的那个 npm」的全局前缀下的 `node_modules`（`%APPDATA%\npm` 那一处另外扫）：PATH 上放着 `claude.cmd` 的目录
/// （自己 `npm config set prefix` 过的）、`%ProgramFiles%\nodejs`、`NVM_SYMLINK`（nvm-windows 让 npm 的全局前缀就是它）。
/// 这几处 `npm uninstall -g` 够得着，归 [`Kind::NpmNative`]。
fn npm_prefix_modules(r: &Roots) -> Vec<PathBuf> {
    let default = r.roaming.as_ref().map(|ro| ro.join("npm"));
    let mut out: Vec<PathBuf> = Vec::new();
    let mut push = |prefix: &Path| {
        if default.as_ref().is_some_and(|d| same_path(d, prefix)) {
            return;
        }
        let nm = prefix.join("node_modules");
        if nm.is_dir() && !out.iter().any(|x| same_path(x, &nm)) {
            out.push(nm);
        }
    };
    for d in &r.path_dirs {
        if !norm(d).contains("\\windowsapps") && d.join("claude.cmd").is_file() {
            push(d);
        }
    }
    for pf in &r.program_files {
        push(&pf.join("nodejs"));
    }
    if let Some(s) = r.env("NVM_SYMLINK") {
        push(s);
    }
    out
}

/// 各家 Node 管理器自己的全局 `node_modules`（[`Kind::ManagerNative`]）：pnpm（`PNPM_HOME` 或 `%LOCALAPPDATA%\pnpm` 下的
/// `global\<n>\node_modules`）、Yarn（`%LOCALAPPDATA%\Yarn\Data\global`）、Bun（`~\.bun\install\global`）、
/// nvm-windows 的每一个 Node 版本目录（正在用的那个经 `NVM_SYMLINK` 先扫到，去重时留 `NpmNative`）。
fn manager_modules(r: &Roots) -> Vec<PathBuf> {
    let mut out: Vec<PathBuf> = Vec::new();
    let mut push = |nm: PathBuf| {
        if nm.is_dir() && !out.iter().any(|x| same_path(x, &nm)) {
            out.push(nm);
        }
    };
    let mut pnpm_homes: Vec<PathBuf> = r
        .env("PNPM_HOME")
        .map(Path::to_path_buf)
        .into_iter()
        .collect();
    if let Some(l) = &r.local {
        pnpm_homes.push(l.join("pnpm"));
    }
    for h in pnpm_homes {
        for g in subdirs(&h.join("global")) {
            push(g.join("node_modules"));
        }
    }
    if let Some(l) = &r.local {
        push(
            l.join("Yarn")
                .join("Data")
                .join("global")
                .join("node_modules"),
        );
    }
    if let Some(h) = &r.home {
        push(
            h.join(".bun")
                .join("install")
                .join("global")
                .join("node_modules"),
        );
    }
    let mut nvm_homes: Vec<PathBuf> = r
        .env("NVM_HOME")
        .map(Path::to_path_buf)
        .into_iter()
        .collect();
    if let Some(ro) = &r.roaming {
        nvm_homes.push(ro.join("nvm"));
    }
    for h in nvm_homes {
        for v in subdirs(&h) {
            push(v.join("node_modules"));
        }
    }
    out
}

/// Volta 的根目录：`VOLTA_HOME`，没设就是 `%LOCALAPPDATA%\Volta`。
fn volta_roots(r: &Roots) -> Vec<PathBuf> {
    let mut out: Vec<PathBuf> = r
        .env("VOLTA_HOME")
        .map(Path::to_path_buf)
        .into_iter()
        .collect();
    if let Some(l) = &r.local {
        let d = l.join("Volta");
        if !out.iter().any(|x| same_path(x, &d)) {
            out.push(d);
        }
    }
    out
}

/// 全局 Scoop 的根：`SCOOP_GLOBAL`，没设就是 `%ProgramData%\scoop`。跟用户那份是同一个目录时（两个变量设成一样）不重复扫。
fn scoop_global_roots(r: &Roots) -> Vec<PathBuf> {
    let mut out: Vec<PathBuf> = r
        .env("SCOOP_GLOBAL")
        .map(Path::to_path_buf)
        .into_iter()
        .collect();
    if let Some(pd) = &r.program_data {
        let d = pd.join("scoop");
        if !out.iter().any(|x| same_path(x, &d)) {
            out.push(d);
        }
    }
    out.retain(|d| r.scoop.as_ref().is_none_or(|s| !same_path(s, d)));
    out
}

// ---------------------------------------------------------------- 扫描

/// 托管目录里 Codex 的旧版本与中断的暂存：`<托管根>\codex\versions\<版本>\codex.exe`、
/// `<托管根>\codex\.rollback-*\codex.exe(.before)`。每一份都是完整可执行的 codex.exe，
/// 跟 `claude-code\versions` 一样必须进上锁清单（硬约束 1）；软件页露出了 Codex 的版本库之后，
/// 漏掉它们就是现成的绕过入口。只读文件系统。
pub fn managed_codex_copies(r: &Roots) -> Vec<PathBuf> {
    let mut out = Vec::new();
    let Some(dir) = r.managed_codex.clone() else {
        return out;
    };
    let executable = crate::install::managed::App::Codex.exe_name();
    for e in entries(&dir.join("versions")) {
        let p = e.path().join(executable);
        if p.is_file() {
            out.push(p);
        }
    }
    for e in entries(&dir) {
        let stage = e.path();
        if name_lower(&stage).starts_with(".rollback-") && stage.is_dir() {
            for name in [executable.to_string(), format!("{executable}.before")] {
                let p = stage.join(name);
                if p.is_file() {
                    out.push(p);
                }
            }
        }
    }
    out.sort();
    out
}

/// 把这台机器上所有 Claude Code 可执行副本找出来。**只读文件系统。**
///
/// 同一个文件经不同路径（`%APPDATA%\Claude` 联结点与它指向的 `Claude-<标签>`）
/// 只算一次。
pub fn scan(r: &Roots) -> Vec<Install> {
    #[cfg(target_os = "macos")]
    if cfg!(target_os = "macos") {
        return scan_macos(r);
    }
    let mut found: Vec<(Kind, PathBuf)> = Vec::new();

    // 面板托管的那份放最前面：去重时先扫到的留下，它得保住 `Managed` 这个身份。
    if let Some(dir) = &r.managed_claude {
        let dir = dir.clone();
        let exe = dir.join("claude.exe");
        if exe.is_file() {
            found.push((Kind::Managed, exe));
        }
        // Interrupted staging directories can also contain complete runnable copies.
        for entry in entries(&dir) {
            let stage = entry.path();
            if name_lower(&stage).starts_with(".rollback-") && stage.is_dir() {
                for name in ["claude.exe", "claude.exe.before"] {
                    let p = stage.join(name);
                    if p.is_file() {
                        found.push((Kind::ManagedVersion, p));
                    }
                }
            }
        }
        // 版本库里每一份都是完整可执行的 claude.exe，一个都不能漏（硬约束 1）。
        // 这里是全项目唯一知道这个位置的地方（硬约束 10）。
        if let Ok(rd) = std::fs::read_dir(dir.join("versions")) {
            for e in rd.flatten() {
                let p = e.path().join("claude.exe");
                if p.is_file() {
                    found.push((Kind::ManagedVersion, p));
                }
            }
        }
    }

    if let Some(h) = &r.home {
        let bin = h.join(".local").join("bin").join("claude.exe");
        if bin.is_file() {
            found.push((Kind::Native, bin));
        }

        let vdir = h
            .join(".local")
            .join("share")
            .join("claude")
            .join("versions");
        let mut versions: Vec<PathBuf> = entries(&vdir)
            .into_iter()
            .map(|e| e.path())
            .filter(|p| p.is_file() && looks_like_version(&name_lower(p)))
            .collect();
        versions.sort_by_key(|p| std::cmp::Reverse(version_key(&name_lower(p))));
        found.extend(versions.into_iter().map(|p| (Kind::NativeVersion, p)));

        // 官方安装脚本的下载缓存 `~\.claude\downloads\claude-<版本>-win32-<架构>.exe`。
        // 脚本正常跑完会删掉它，被打断就留下一份完整的二进制（本机实测一份 218 MB，
        // 2.1.263）—— 没锁的完整副本，§1 第 1 条。只收这个文件名形状，目录里别的东西不碰。
        for e in entries(&native_downloads(r).expect("home is available")) {
            let p = e.path();
            let n = name_lower(&p);
            if p.is_file() && n.starts_with("claude-") && n.ends_with(".exe") {
                found.push((Kind::NativeVersion, p));
            }
        }

        for ed in EDITOR_DIRS {
            for ext in subdirs(&h.join(ed).join("extensions")) {
                if name_lower(&ext).starts_with("anthropic.claude-code") {
                    found.extend(
                        find_named(&ext, "claude.exe", 6)
                            .into_iter()
                            .map(|p| (Kind::Editor, p)),
                    );
                }
            }
        }
    }

    // winget：用户级在 %LOCALAPPDATA%，机器级在 %ProgramFiles%。两处的形状一样。
    let mut winget_roots: Vec<PathBuf> = Vec::new();
    if let Some(l) = &r.local {
        winget_roots.push(l.join("Microsoft").join("WinGet"));
    }
    winget_roots.extend(r.program_files.iter().map(|pf| pf.join("WinGet")));
    for w in winget_roots {
        for pkg in subdirs(&w.join("Packages")) {
            let n = name_lower(&pkg);
            if n.contains("claudecode") || n.contains("claude.code") {
                let exe = pkg.join("claude.exe");
                if exe.is_file() {
                    found.push((Kind::Winget, exe));
                }
            }
        }
        let link = w.join("Links").join("claude.exe");
        if link.is_file() {
            found.push((Kind::Winget, link));
        }
    }

    if let Some(s) = &r.scoop {
        let app = s.join("apps").join("claude-code");
        // `current` 是指向某个版本目录的联结点。启动优先用它，锁的时候
        // 它跟真目录是同一个文件，去重会收掉一份。
        let current = app.join("current").join("claude.exe");
        if current.is_file() {
            found.push((Kind::Scoop, current));
        }
        found.extend(versioned_exes(&app).into_iter().map(|p| (Kind::Scoop, p)));
    }

    if let Some(l) = &r.local {
        let programs = l.join("Programs").join("Claude").join("claude.exe");
        if programs.is_file() {
            found.push((Kind::Programs, programs));
        }
    }

    for d in &r.path_dirs {
        // 应用执行别名目录：那里的 exe 是重解析点，锁不上，也不是真身。
        if norm(d).contains("\\windowsapps") {
            continue;
        }
        let exe = d.join("claude.exe");
        if exe.is_file() {
            found.push((Kind::Path, exe));
        }
        let cmd = d.join("claude.cmd");
        if cmd.is_file() {
            found.push((Kind::Npm, cmd));
        }
    }

    if let Some(ro) = &r.roaming {
        // 每一个桌面端资料目录都要扫，不能只扫 `%APPDATA%\Claude` 指向的那个 ——
        // 否则切到 NEW1 之后，main 那边的副本就从上锁清单里掉出去了。
        for prof in subdirs(ro) {
            let n = name_lower(&prof);
            if n == "claude" || n.starts_with("claude-") {
                found.extend(
                    versioned_exes(&prof.join("claude-code"))
                        .into_iter()
                        .map(|p| (Kind::DesktopManaged, p)),
                );
            }
        }

        let npm = ro.join("npm");
        let cmd = npm.join("claude.cmd");
        if cmd.is_file() {
            found.push((Kind::Npm, cmd));
        }
        found.extend(
            find_named(
                &npm.join("node_modules").join("@anthropic-ai"),
                "claude.exe",
                6,
            )
            .into_iter()
            .map(|p| (Kind::NpmNative, p)),
        );
    }

    // 2026-10-27（中转站重构阶段 7 · X3，「重复安装诊断」）：npm 包自带的那份 `claude.exe` 不只在 `%APPDATA%\npm`。
    // 原来只扫那一处 —— 用 pnpm / Yarn / Bun / Volta / nvm-windows、或者自己设了全局前缀装的，`claude.cmd` 锁不住（批处理），
    // 包里那份能直接跑的 exe 又不在表里：一个现成的绕过入口。npm 那一档先扫（去重时先扫到的留下，保住 `NpmNative` 的身份）。
    for nm in npm_prefix_modules(r) {
        found.extend(
            find_named(&nm.join("@anthropic-ai"), "claude.exe", 6)
                .into_iter()
                .map(|p| (Kind::NpmNative, p)),
        );
    }
    for nm in manager_modules(r) {
        found.extend(
            find_named(&nm.join("@anthropic-ai"), "claude.exe", 6)
                .into_iter()
                .map(|p| (Kind::ManagerNative, p)),
        );
        // pnpm 的真文件在 `.pnpm` 仓里：`node_modules\@anthropic-ai\claude-code` 只是指过去的联结点，`find_named` 不穿联结点。
        for e in subdirs(&nm.join(".pnpm")) {
            if name_lower(&e).starts_with("@anthropic-ai+claude-code") {
                found.extend(
                    find_named(&e, "claude.exe", 8)
                        .into_iter()
                        .map(|p| (Kind::ManagerNative, p)),
                );
            }
        }
    }
    // Volta 把每个全局包放在 `tools\image\packages\<包>` 下。
    for v in volta_roots(r) {
        found.extend(
            find_named(
                &v.join("tools")
                    .join("image")
                    .join("packages")
                    .join("@anthropic-ai"),
                "claude.exe",
                8,
            )
            .into_iter()
            .map(|p| (Kind::ManagerNative, p)),
        );
    }
    // 全局 Scoop（`scoop install -g`，`%ProgramData%\scoop` 或 `$env:SCOOP_GLOBAL`）：形状跟用户那份一样。
    for s in scoop_global_roots(r) {
        let app = s.join("apps").join("claude-code");
        let current = app.join("current").join("claude.exe");
        if current.is_file() {
            found.push((Kind::Scoop, current));
        }
        found.extend(versioned_exes(&app).into_iter().map(|p| (Kind::Scoop, p)));
    }

    if let Some(l) = &r.local {
        // MSIX 版桌面端把 %APPDATA% 的写入重定向到自己包目录下的 LocalCache。
        for pkg in subdirs(&l.join("Packages")) {
            let n = name_lower(&pkg);
            if n.starts_with("claude") || n.starts_with("anthropic") {
                for prof in subdirs(&pkg.join("LocalCache").join("Roaming")) {
                    let pn = name_lower(&prof);
                    if pn == "claude" || pn.starts_with("claude-") {
                        found.extend(
                            versioned_exes(&prof.join("claude-code"))
                                .into_iter()
                                .map(|p| (Kind::MsixManaged, p)),
                        );
                    }
                }
            }
        }

        let stub = l.join("AnthropicClaude").join("claude.exe");
        if stub.is_file() {
            found.push((Kind::DesktopStub, stub));
        }
    }

    // 排除 + 去重。去重按真实文件（穿过联结点）比，先扫到的留下。
    let mut seen: Vec<String> = Vec::new();
    let mut out: Vec<Install> = Vec::new();
    for (kind, path) in found {
        if kind != Kind::DesktopStub && excluded(&path) {
            continue;
        }
        let key = std::fs::canonicalize(&path)
            .map(|c| norm(&c))
            .unwrap_or_else(|_| norm(&path));
        if seen.contains(&key) {
            continue;
        }
        seen.push(key);
        out.push(Install {
            kind,
            lockable: kind.lockable(),
            launchable: kind.launchable(),
            preferred: false,
            path,
        });
    }

    if let Some(i) = preferred_index(r, &out) {
        out[i].preferred = true;
    }
    out
}

#[cfg(target_os = "macos")]
fn scan_macos(r: &Roots) -> Vec<Install> {
    let mut found = Vec::new();
    if let Some(dir) = &r.managed_claude {
        found.push((Kind::Managed, dir.join("claude")));
        for entry in entries(&dir.join("versions")) {
            found.push((Kind::ManagedVersion, entry.path().join("claude")));
        }
    }
    if let Some(home) = &r.home {
        found.push((Kind::Native, home.join(".local/bin/claude")));
        for entry in entries(&home.join(".local/share/claude/versions")) {
            found.push((Kind::NativeVersion, entry.path()));
        }
    }
    for dir in &r.path_dirs {
        found.push((Kind::Path, dir.join("claude")));
    }
    if let Some(roaming) = &r.roaming {
        for profile in subdirs(roaming).into_iter().filter(|p| {
            let name = name_lower(p);
            name == "claude" || name.starts_with("claude-")
        }) {
            for version in subdirs(&profile.join("claude-code")) {
                found.push((Kind::DesktopManaged, version.join("claude")));
            }
        }
    }
    let mut seen = std::collections::BTreeSet::new();
    let mut out = Vec::new();
    for (kind, path) in found {
        if !path.is_file() {
            continue;
        }
        let key = std::fs::canonicalize(&path).unwrap_or_else(|_| path.clone());
        if !seen.insert(key) {
            continue;
        }
        out.push(Install {
            kind,
            path,
            lockable: false,
            launchable: kind.launchable(),
            preferred: false,
        });
    }
    if let Some(i) = preferred_index(r, &out) {
        out[i].preferred = true;
    }
    out
}

#[cfg(all(test, target_os = "macos"))]
mod macos_inventory_tests {
    use super::*;
    #[test]
    fn macos_desktop_bundle_and_profile_paths_use_component_boundaries() {
        let bundle = Path::new("/Applications/Claude.app");
        assert!(desktop_bundle_contains(
            &bundle.join("Contents/MacOS/Claude"),
            bundle
        ));
        assert!(!desktop_bundle_contains(
            Path::new("/Applications/Claude.app-copy/Contents/MacOS/Claude"),
            bundle
        ));
        assert!(!desktop_bundle_contains(
            Path::new("/Users/Test/.local/bin/claude"),
            bundle
        ));
        let roaming = Path::new("/Users/Test/Library/Application Support");
        for profile in ["Claude", "Claude-SLOT-A"] {
            assert!(is_desktop_managed_path(
                &roaming.join(profile).join("claude-code/2.1.322/claude"),
                Some(roaming)
            ));
        }
        assert!(!is_desktop_managed_path(
            &roaming.join("Claude Code/claude-code/2.1.322/claude"),
            Some(roaming)
        ));
        assert!(!is_desktop_managed_path(
            &roaming.join("Claude/other/claude"),
            Some(roaming)
        ));
    }
    #[test]
    fn macos_codex_archives_and_interrupted_deployments_use_native_names() {
        let root =
            std::env::temp_dir().join(format!("qb-codex-inventory-{}", crate::config_io::id()));
        let archived = root.join("versions/1.0.0/codex");
        let staged = root.join(".rollback-test/codex.before");
        for path in [&archived, &staged] {
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, "fixture").unwrap();
        }
        let roots = Roots {
            managed_codex: Some(root.clone()),
            ..Default::default()
        };
        let actual = managed_codex_copies(&roots);
        assert_eq!(actual.len(), 2);
        assert!(actual.contains(&archived));
        assert!(actual.contains(&staged));
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn macos_native_inventory_prefers_managed_and_deduplicates_links_without_claiming_locks() {
        let root = std::env::temp_dir().join(format!(
            "qb-inventory 用户 O'Brien {}",
            crate::config_io::id()
        ));
        let managed = root.join("managed");
        let native = root.join("home/.local/bin");
        let path = root.join("path");
        for dir in [&managed, &native, &path] {
            std::fs::create_dir_all(dir).unwrap();
        }
        std::fs::write(managed.join("claude"), "managed").unwrap();
        std::fs::write(native.join("claude"), "native").unwrap();
        std::os::unix::fs::symlink(native.join("claude"), path.join("claude")).unwrap();
        let roots = Roots {
            home: Some(root.join("home")),
            managed_claude: Some(managed.clone()),
            path_dirs: vec![path],
            ..Default::default()
        };
        let installs = scan(&roots);
        assert_eq!(installs.len(), 2);
        assert_eq!(preferred_exe(&roots), Some(managed.join("claude")));
        assert!(installs.iter().all(|i| !i.lockable));
        assert!(lockable_paths(&roots).is_empty());
        std::fs::remove_dir_all(root).unwrap();
    }
}

/// 启动 Claude Code 该用哪一份。
///
/// 按 [`Kind::launch_rank`] 挑；桌面端带的副本只从**当前**那个资料目录
/// （`%APPDATA%\Claude` 指向的）里挑，而且挑版本号最大的 —— 桌面端会自己清掉旧版本。
fn preferred_index(r: &Roots, all: &[Install]) -> Option<usize> {
    let active_desktop = r
        .roaming
        .as_ref()
        .map(|ro| ro.join("Claude").join("claude-code"))
        .and_then(|p| std::fs::canonicalize(p).ok())
        .map(|p| norm(&p));

    let is_active_desktop = |i: &Install| {
        let Some(root) = &active_desktop else {
            return false;
        };
        std::fs::canonicalize(&i.path).is_ok_and(|c| norm(&c).starts_with(root.as_str()))
    };

    // 同一档里挑版本号最大的；Scoop 的 `current` 永远算最新 —— 它就是 Scoop 认定的当前版本。
    let version_of = |i: &Install| -> Vec<u64> {
        let dir = i.path.parent().map(name_lower).unwrap_or_default();
        if dir == "current" {
            vec![u64::MAX]
        } else {
            version_key(&dir)
        }
    };

    all.iter()
        .enumerate()
        .filter(|(_, i)| i.launchable)
        .filter(|(_, i)| i.kind != Kind::DesktopManaged || is_active_desktop(i))
        .min_by(|(_, a), (_, b)| {
            let ra = a.kind.launch_rank().unwrap_or(u8::MAX);
            let rb = b.kind.launch_rank().unwrap_or(u8::MAX);
            ra.cmp(&rb).then(version_of(b).cmp(&version_of(a)))
        })
        .map(|(i, _)| i)
}

/// 「启动 Claude Code」会用的那一份。
pub fn preferred_cli(r: &Roots) -> Option<Install> {
    scan(r).into_iter().find(|i| i.preferred)
}

/// 同上，但只要 exe（给酒馆桥接的 `--claude` 用 —— 桥接要的是可执行文件，
/// 不是批处理）。
pub fn preferred_exe(r: &Roots) -> Option<PathBuf> {
    let all = scan(r);
    if let Some(p) = all.iter().find(|i| i.preferred && i.kind != Kind::Npm) {
        return Some(p.path.clone());
    }
    let mut exes: Vec<&Install> = all
        .iter()
        .filter(|i| i.launchable && i.kind != Kind::Npm)
        .collect();
    exes.sort_by_key(|i| i.kind.launch_rank());
    exes.first().map(|i| i.path.clone())
}

/// 要加执行锁的全部路径。**不含** `app-*`（`scan` 已经排除过，这里再滤一次当保险）。
pub fn lockable_paths(r: &Roots) -> Vec<(PathBuf, Kind)> {
    let mut v: Vec<(PathBuf, Kind)> = scan(r)
        .into_iter()
        .filter(|i| i.lockable && !is_desktop_runtime_copy(&i.path))
        .map(|i| (i.path, i.kind))
        .collect();
    v.sort_by(|a, b| a.0.cmp(&b.0));
    v
}

/// 官方安装引导程序的下载目录，也供面板的独立安装下载使用。
pub fn native_downloads(r: &Roots) -> Option<PathBuf> {
    Some(r.home.as_ref()?.join(".claude").join("downloads"))
}

/// 官方原生安装器的落点。升级走的就是这一份，**不管它现在在不在**。
pub fn native_bin(r: &Roots) -> Option<PathBuf> {
    r.home.as_ref().map(|h| {
        h.join(".local")
            .join("bin")
            .join(super::managed::App::ClaudeCode.exe_name())
    })
}

/// 中转专用的 Claude Code 副本放在哪（2026-11-13）：`<面板数据目录>\relay-runtime\claude-code\<版本戳>\claude.exe`。
///
/// ⛔ **这是硬约束 1「每一个完整可执行的 claude.exe 副本都必须锁上」唯一的例外**，使用者定的：
/// 「中转站并不需要 IP 锁，请你删除这个联接」。中转会话不验 IP、不持租约，就不能跟官方共用一个会被
/// 上锁的文件 —— Claude Code 的搜索（内置 ripgrep）是拿自己的 exe 再起一个进程，锁一上搜索就坏。
///
/// 所以这一份：**不进 [`scan`]**（不上锁、不当启动候选、不算外部副本、清副本也不碰它），
/// 只由面板带着中转环境变量起；不在 PATH 上。会被拿去当官方用的唯一途径是有人专门去双击它。
pub fn relay_cli_root(state_dir: &Path) -> PathBuf {
    state_dir.join("relay-runtime").join("claude-code")
}

/// 升级残留：`claude.exe.old.<时间戳>`。
///
/// 这些副本没有 Deny ACL，是能绕过门禁的执行副本。扫每一份副本所在的目录，
/// 外加原生安装器的 bin 目录与每个桌面端资料目录下的 `claude-code\` 本身。
pub fn stale_copies(r: &Roots) -> Vec<PathBuf> {
    let mut dirs: Vec<PathBuf> = Vec::new();
    let mut add = |d: PathBuf| {
        if !dirs.iter().any(|x| same_path(x, &d)) {
            dirs.push(d);
        }
    };
    for i in scan(r) {
        if i.kind == Kind::NativeVersion || i.kind == Kind::Npm {
            continue;
        }
        if let Some(parent) = i.path.parent() {
            add(parent.to_path_buf());
            if matches!(i.kind, Kind::DesktopManaged | Kind::MsixManaged) {
                if let Some(cc) = parent.parent() {
                    add(cc.to_path_buf());
                }
            }
        }
    }
    if let Some(bin) = native_bin(r).and_then(|b| b.parent().map(Path::to_path_buf)) {
        add(bin);
    }

    let mut out: Vec<PathBuf> = Vec::new();
    for d in dirs {
        for e in entries(&d) {
            let p = e.path();
            if p.is_file()
                && name_lower(&p).starts_with("claude.exe.old.")
                && !out.iter().any(|x| same_path(x, &p))
            {
                out.push(p);
            }
        }
    }
    out.sort();
    out
}

/// npm 装的那份是什么版本。读包里的 `package.json`，**不运行它**。
pub fn npm_version(r: &Roots) -> Option<String> {
    let pkg = r
        .roaming
        .as_ref()?
        .join("npm")
        .join("node_modules")
        .join("@anthropic-ai")
        .join("claude-code")
        .join("package.json");
    let v: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(pkg).ok()?).ok()?;
    v.get("version")?.as_str().map(String::from)
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;

    /// 一棵临时的假机器。结束时整棵删掉。
    struct Tree {
        base: PathBuf,
    }

    impl Tree {
        fn new(tag: &str) -> Self {
            let base = std::env::temp_dir().join(format!(
                "qbgate-inventory-{tag}-{}-{}",
                std::process::id(),
                chrono::Local::now().format("%H%M%S%f")
            ));
            let _ = std::fs::remove_dir_all(&base);
            std::fs::create_dir_all(&base).unwrap();
            Self { base }
        }

        fn roots(&self) -> Roots {
            Roots {
                home: Some(self.base.join("home")),
                roaming: Some(self.base.join("roaming")),
                local: Some(self.base.join("local")),
                program_files: vec![self.base.join("pf")],
                path_dirs: Vec::new(),
                scoop: Some(self.base.join("home").join("scoop")),
                managed_claude: Some(self.base.join("managed").join("claude-code")),
                managed_codex: Some(self.base.join("managed").join("codex")),
                program_data: Some(self.base.join("pd")),
                env: Vec::new(),
            }
        }

        fn file(&self, rel: &str) -> PathBuf {
            let p = self.base.join(rel);
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(&p, b"MZ").unwrap();
            p
        }
    }

    impl Drop for Tree {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.base);
        }
    }

    fn kinds(v: &[Install]) -> Vec<Kind> {
        v.iter().map(|i| i.kind).collect()
    }

    /// Squirrel 并排留着几个 `app-*`：取数字最大的那个，同名文件不算，没装就是 `None`。
    #[test]
    fn the_desktop_app_dir_is_the_numerically_largest_app_folder() {
        let t = Tree::new("desktop-app");
        let local = t.base.join("local");
        assert_eq!(desktop_app_dir(&local), None);
        for v in ["app-1.9.0", "app-1.49585.0", "app-2.9939.2", "app-2.7032.0"] {
            std::fs::create_dir_all(local.join("AnthropicClaude").join(v)).unwrap();
        }
        t.file(r"local\AnthropicClaude\app-9.9.9");
        t.file(r"local\AnthropicClaude\claude.exe");
        let (version, dir) = desktop_app_dir(&local).unwrap();
        assert_eq!(version, "2.9939.2");
        assert!(same_path(
            &dir,
            &local.join("AnthropicClaude").join("app-2.9939.2")
        ));
    }

    /// 清汉化残留要看并排留着的每一个 `app-*`：新到旧、按数字比，同名文件不算。
    #[test]
    fn every_side_by_side_app_folder_is_listed_newest_first() {
        let t = Tree::new("desktop-apps");
        let local = t.base.join("local");
        assert!(desktop_app_dirs(&local).is_empty());
        for v in ["app-1.9.0", "app-2.9939.1", "app-2.9939.2", "app-2.7032.0"] {
            std::fs::create_dir_all(local.join("AnthropicClaude").join(v)).unwrap();
        }
        t.file(r"local\AnthropicClaude\app-9.9.9");
        let versions: Vec<String> = desktop_app_dirs(&local)
            .into_iter()
            .map(|(v, _)| v)
            .collect();
        assert_eq!(versions, ["2.9939.2", "2.9939.1", "2.7032.0", "1.9.0"]);
    }

    #[test]
    fn a_fresh_machine_has_nothing_and_says_so() {
        let t = Tree::new("fresh");
        let r = t.roots();
        assert!(scan(&r).is_empty());
        assert!(preferred_cli(&r).is_none());
        assert!(lockable_paths(&r).is_empty());
        assert!(stale_copies(&r).is_empty());
    }

    #[test]
    fn relocated_unicode_roots_share_detection_launch_and_lock_inventory() {
        let t = Tree::new("用户 O'Brien [二号]");
        let managed = t.file(r"工具目录 [自选]\claude-code\claude.exe");
        let native = t.file(r"另一个用户\.local\bin\claude.exe");
        let scoop = t.file(r"外置 Scoop\apps\claude-code\current\claude.exe");
        let path_copy = t.file(r"自选 PATH\claude.exe");
        let roots = Roots {
            home: Some(t.base.join("另一个用户")),
            managed_claude: Some(t.base.join("工具目录 [自选]").join("claude-code")),
            managed_codex: None,
            scoop: Some(t.base.join("外置 Scoop")),
            path_dirs: vec![t.base.join("自选 PATH")],
            ..Roots::default()
        };
        let locked = lockable_paths(&roots);
        for expected in [&managed, &native, &scoop, &path_copy] {
            assert!(
                locked.iter().any(|(p, _)| same_path(p, expected)),
                "missing {}",
                expected.display()
            );
        }
        assert!(same_path(&preferred_exe(&roots).unwrap(), &managed));
        assert_eq!(locked.len(), 4);
        assert_eq!(scan(&roots).len(), 4);
    }

    #[test]
    fn a_winget_only_machine_launches_the_copy_it_locks() {
        // 回归：原来上锁表有 WinGet、启动表没有 —— 只用 winget 装的人被锁在门外。
        let t = Tree::new("winget");
        let exe = t.file(r"local\Microsoft\WinGet\Packages\Anthropic.ClaudeCode_Microsoft.Winget.Source_8wekyb3d8bbwe\claude.exe");
        let r = t.roots();

        let p = preferred_cli(&r).expect("winget 那份必须能启动");
        assert_eq!(p.kind, Kind::Winget);
        assert!(same_path(&p.path, &exe));
        assert!(lockable_paths(&r).iter().any(|(q, _)| same_path(q, &exe)));
        assert_eq!(
            preferred_exe(&r).as_deref().map(|q| same_path(q, &exe)),
            Some(true)
        );
    }

    #[test]
    fn machine_wide_winget_is_found_too() {
        let t = Tree::new("winget-machine");
        let exe = t.file(r"pf\WinGet\Packages\Anthropic.ClaudeCode_x\claude.exe");
        let r = t.roots();
        assert_eq!(preferred_cli(&r).map(|i| i.kind), Some(Kind::Winget));
        assert!(lockable_paths(&r).iter().any(|(q, _)| same_path(q, &exe)));
    }

    #[test]
    fn the_native_install_wins_when_there_are_several() {
        let t = Tree::new("native");
        let bin = t.file(r"home\.local\bin\claude.exe");
        t.file(r"local\Microsoft\WinGet\Packages\Anthropic.ClaudeCode_x\claude.exe");
        t.file(r"roaming\Claude\claude-code\2.1.260\claude.exe");
        let r = t.roots();
        let p = preferred_cli(&r).unwrap();
        assert_eq!(p.kind, Kind::Native);
        assert!(same_path(&p.path, &bin));
        // 三份全都要锁，不能只锁要启动的那份。
        assert_eq!(lockable_paths(&r).len(), 3);
    }

    #[test]
    fn the_managed_copy_wins_over_everything_and_is_locked() {
        // v0.9.0：面板自己装的那份，启动优先级最高 —— 面板再也不用猜用哪一份。
        let t = Tree::new("managed");
        let managed = t.file(r"managed\claude-code\claude.exe");
        t.file(r"home\.local\bin\claude.exe");
        t.file(r"local\Microsoft\WinGet\Packages\Anthropic.ClaudeCode_x\claude.exe");
        let r = t.roots();
        let p = preferred_cli(&r).unwrap();
        assert_eq!(p.kind, Kind::Managed);
        assert!(same_path(&p.path, &managed));
        assert_eq!(
            preferred_exe(&r).as_deref().map(|q| same_path(q, &managed)),
            Some(true)
        );
        assert!(lockable_paths(&r)
            .iter()
            .any(|(q, k)| same_path(q, &managed) && *k == Kind::Managed));
        assert_eq!(lockable_paths(&r).len(), 3, "另外两份照样锁");
    }

    #[test]
    fn managed_codex_versions_are_in_the_lock_list() {
        // 软件页露出 Codex 版本库之后，`codex\versions\<v>\codex.exe` 每一份都要锁。
        let t = Tree::new("codexver");
        let a = t.file(r"managed\codex\versions\0.150.0\codex.exe");
        let b = t.file(r"managed\codex\versions\0.151.0\codex.exe");
        let s = t.file(r"managed\codex\.rollback-1\codex.exe.before");
        t.file(r"managed\codex\versions\0.151.0\codex-command-runner.exe");
        t.file(r"managed\codex\versions\0.152.0\notes.txt");
        t.file(r"managed\claude-code\versions\2.1.0\claude.exe");
        let got = managed_codex_copies(&t.roots());
        assert_eq!(got.len(), 3, "{got:?}");
        for p in [&a, &b, &s] {
            assert!(got.iter().any(|q| same_path(q, p)), "漏了 {}", p.display());
        }
        let none = Roots {
            managed_codex: None,
            ..t.roots()
        };
        assert!(managed_codex_copies(&none).is_empty());
    }

    #[test]
    fn the_installer_download_cache_is_locked() {
        // 官方安装脚本被打断时留下的完整二进制。本机实测就有一份（2.1.263，218 MB），原来没锁。
        let t = Tree::new("dlcache");
        let cache = t.file(r"home\.claude\downloads\claude-2.1.263-win32-x64.exe");
        t.file(r"home\.claude\downloads\notes.txt");
        t.file(r"home\.claude\.credentials.json");
        let r = t.roots();
        let all = scan(&r);
        assert_eq!(kinds(&all), vec![Kind::NativeVersion]);
        assert!(same_path(&all[0].path, &cache));
        assert!(preferred_cli(&r).is_none(), "缓存只锁不启动");
    }

    #[test]
    fn native_versions_are_locked_but_never_launched() {
        // `versions\<版本>` 是文件，每个都是完整二进制（档案 §7.23）。
        // 本机实测三份都没有 Deny —— 违反 §1 第 1 条。
        let t = Tree::new("versions");
        t.file(r"home\.local\share\claude\versions\2.1.258");
        t.file(r"home\.local\share\claude\versions\2.1.267");
        t.file(r"home\.local\share\claude\versions\2.1.268.download");
        let r = t.roots();
        let all = scan(&r);
        assert_eq!(
            kinds(&all),
            vec![Kind::NativeVersion, Kind::NativeVersion],
            "临时文件不能算"
        );
        assert!(all.iter().all(|i| i.lockable && !i.launchable));
        assert!(preferred_cli(&r).is_none(), "版本库不拿来启动");
    }

    #[test]
    fn desktop_runtime_copies_never_appear() {
        let t = Tree::new("runtime");
        t.file(r"local\AnthropicClaude\app-1.49585.0\claude.exe");
        let stub = t.file(r"local\AnthropicClaude\claude.exe");
        let r = t.roots();
        let all = scan(&r);
        assert_eq!(kinds(&all), vec![Kind::DesktopStub]);
        assert!(same_path(&all[0].path, &stub));
        assert!(
            preferred_cli(&r).is_none(),
            "存根是桌面端，不能当 Claude Code 起"
        );
    }

    #[test]
    fn every_desktop_profile_is_locked_but_only_the_active_one_launches() {
        // 切到 NEW1 之后，main 资料目录下的副本不能从上锁清单里掉出去。
        let t = Tree::new("profiles");
        t.file(r"roaming\Claude\claude-code\2.1.99\claude.exe");
        let newest = t.file(r"roaming\Claude\claude-code\2.1.100\claude.exe");
        t.file(r"roaming\Claude-NEW1\claude-code\2.1.300\claude.exe");
        let r = t.roots();

        assert_eq!(lockable_paths(&r).len(), 3);
        let p = preferred_cli(&r).unwrap();
        assert_eq!(p.kind, Kind::DesktopManaged);
        // 按数字比：2.1.100 > 2.1.99；而且不去挑别的资料目录里更大的 2.1.300。
        assert!(same_path(&p.path, &newest), "挑错了：{}", p.path.display());
    }

    #[cfg(windows)]
    #[test]
    fn a_profile_reached_through_a_junction_is_counted_once() {
        let t = Tree::new("junction");
        t.file(r"roaming\Claude-main\claude-code\2.1.260\claude.exe");
        let link = t.base.join(r"roaming\Claude");
        let target = t.base.join(r"roaming\Claude-main");
        let ok = std::process::Command::new("cmd")
            .args(["/C", "mklink", "/J"])
            .arg(&link)
            .arg(&target)
            .output()
            .unwrap()
            .status
            .success();
        assert!(ok, "建联结点失败");
        let r = t.roots();
        assert_eq!(lockable_paths(&r).len(), 1, "同一个文件经联结点只能算一次");
        assert_eq!(
            preferred_cli(&r).map(|i| i.kind),
            Some(Kind::DesktopManaged)
        );
    }

    #[test]
    fn npm_launches_but_cannot_be_locked() {
        let t = Tree::new("npm");
        let cmd = t.file(r"roaming\npm\claude.cmd");
        let inner =
            t.file(r"roaming\npm\node_modules\@anthropic-ai\claude-code-win32-x64\claude.exe");
        let r = t.roots();
        let all = scan(&r);
        let npm = all
            .iter()
            .find(|i| i.kind == Kind::Npm)
            .expect("npm 那份要检测到");
        assert!(same_path(&npm.path, &cmd));
        assert!(!npm.lockable, "批处理挡不住，不能假装锁上了");
        assert!(npm.preferred);
        assert!(lockable_paths(&r)
            .iter()
            .any(|(q, k)| same_path(q, &inner) && *k == Kind::NpmNative));
        assert!(!lockable_paths(&r).iter().any(|(q, _)| same_path(q, &cmd)));
        // 桥接要 exe，不能拿批处理糊弄过去。
        assert_eq!(preferred_exe(&r), None);
    }

    /// 阶段 7 · X3（照 cc-switch 认的那些地方）：npm 包自带的那份 `claude.exe` 还可能在 pnpm 仓、Yarn / Bun / Volta 的全局目录、
    /// nvm-windows 的各个 Node 版本、自定义的 npm 前缀、`%ProgramFiles%\nodejs` 和全局 Scoop 里。原来只扫 `%APPDATA%\npm`，
    /// 这些全是没锁的完整副本。它们**只锁不启动**；能用 `npm uninstall -g` 卸的归 `NpmNative`，别的归 `ManagerNative`。
    #[test]
    fn copies_inside_other_node_managers_are_locked_but_never_launched() {
        let t = Tree::new("managers");
        let pnpm = t.file(r"local\pnpm\global\5\node_modules\.pnpm\@anthropic-ai+claude-code@2.1.300\node_modules\@anthropic-ai\claude-code\bin\claude.exe");
        let yarn =
            t.file(r"local\Yarn\Data\global\node_modules\@anthropic-ai\claude-code\bin\claude.exe");
        let bun = t.file(
            r"home\.bun\install\global\node_modules\@anthropic-ai\claude-code\bin\claude.exe",
        );
        let volta =
            t.file(r"local\Volta\tools\image\packages\@anthropic-ai\claude-code\bin\claude.exe");
        let nvm_old =
            t.file(r"roaming\nvm\v20.18.0\node_modules\@anthropic-ai\claude-code\bin\claude.exe");
        let nodejs = t.file(r"pf\nodejs\node_modules\@anthropic-ai\claude-code\bin\claude.exe");
        let custom = t.file(r"npm-global\node_modules\@anthropic-ai\claude-code\bin\claude.exe");
        t.file(r"npm-global\claude.cmd");
        let scoop_global = t.file(r"pd\scoop\apps\claude-code\current\claude.exe");
        // pnpm 里一个名字只是沾边的包不算。
        t.file(r"local\pnpm\global\5\node_modules\.pnpm\@anthropic-ai+sdk@1.0.0\node_modules\@anthropic-ai\sdk\claude.exe");
        let mut r = t.roots();
        r.path_dirs = vec![t.base.join("npm-global")];

        let all = scan(&r);
        let kind_of = |p: &Path| all.iter().find(|i| same_path(&i.path, p)).map(|i| i.kind);
        for p in [&pnpm, &yarn, &bun, &volta, &nvm_old] {
            assert_eq!(kind_of(p), Some(Kind::ManagerNative), "{}", p.display());
        }
        for p in [&nodejs, &custom] {
            assert_eq!(kind_of(p), Some(Kind::NpmNative), "{}", p.display());
        }
        assert_eq!(kind_of(&scoop_global), Some(Kind::Scoop));
        assert!(
            !all.iter()
                .any(|i| norm(&i.path).contains("@anthropic-ai+sdk")),
            "只认 claude-code 那几个包"
        );
        let locked = lockable_paths(&r);
        for p in [
            &pnpm,
            &yarn,
            &bun,
            &volta,
            &nvm_old,
            &nodejs,
            &custom,
            &scoop_global,
        ] {
            assert!(
                locked.iter().any(|(q, _)| same_path(q, p)),
                "{} 必须上锁",
                p.display()
            );
        }
        assert!(
            all.iter()
                .filter(|i| matches!(i.kind, Kind::ManagerNative | Kind::NpmNative))
                .all(|i| !i.launchable),
            "包里自带的那份只锁不启动"
        );
        // 能启动的只有 PATH 上那个 claude.cmd 与全局 Scoop 那份。
        assert_eq!(preferred_cli(&r).map(|i| i.kind), Some(Kind::Scoop));
    }

    /// 全局 Scoop 的根跟用户那份设成同一个目录时不重复扫；环境变量指的位置照认。
    #[test]
    fn manager_roots_follow_their_environment_variables() {
        let t = Tree::new("manager-env");
        let pnpm =
            t.file(r"custom-pnpm\global\5\node_modules\@anthropic-ai\claude-code\bin\claude.exe");
        let nvm =
            t.file(r"custom-nvm\v22.11.0\node_modules\@anthropic-ai\claude-code\bin\claude.exe");
        let volta =
            t.file(r"custom-volta\tools\image\packages\@anthropic-ai\claude-code\bin\claude.exe");
        let mut r = t.roots();
        r.env = vec![
            ("PNPM_HOME".into(), t.base.join("custom-pnpm")),
            ("NVM_HOME".into(), t.base.join("custom-nvm")),
            ("VOLTA_HOME".into(), t.base.join("custom-volta")),
            ("SCOOP_GLOBAL".into(), t.base.join("home").join("scoop")),
        ];
        let locked = lockable_paths(&r);
        for p in [&pnpm, &nvm, &volta] {
            assert!(
                locked.iter().any(|(q, _)| same_path(q, p)),
                "{}",
                p.display()
            );
        }
        assert!(scoop_global_roots(&r)
            .iter()
            .all(|d| !same_path(d, &t.base.join("home").join("scoop"))));
    }

    #[test]
    fn editor_extension_binaries_are_locked() {
        let t = Tree::new("editor");
        let exe = t.file(r"home\.vscode\extensions\anthropic.claude-code-2.1.267-win32-x64\resources\native-binary\claude.exe");
        let cursor =
            t.file(r"home\.cursor\extensions\anthropic.claude-code-2.1.260\bin\claude.exe");
        t.file(r"home\.vscode\extensions\someone.else-1.0.0\claude.exe");
        let r = t.roots();
        let locks = lockable_paths(&r);
        assert_eq!(locks.len(), 2, "别人的扩展不能收");
        assert!(locks
            .iter()
            .any(|(q, k)| same_path(q, &exe) && *k == Kind::Editor));
        assert!(locks.iter().any(|(q, _)| same_path(q, &cursor)));
        assert!(preferred_cli(&r).is_none(), "扩展的内部件不拿来启动");
    }

    #[test]
    fn electron_apps_are_never_treated_as_the_cli() {
        // 桌面端主程序也叫 claude.exe。当成 CLI 去锁，新窗口就起不来（§1 第 2 条）。
        let t = Tree::new("electron");
        t.file(r"local\Programs\Claude\claude.exe");
        t.file(r"local\Programs\Claude\resources\app.asar");
        let r = t.roots();
        assert!(scan(&r).is_empty());
    }

    #[test]
    fn path_hits_are_used_and_execution_aliases_are_skipped() {
        let t = Tree::new("path");
        let custom = t.file(r"tools\claude\claude.exe");
        t.file(r"local\Microsoft\WindowsApps\claude.exe");
        let mut r = t.roots();
        r.path_dirs = vec![
            t.base.join(r"tools\claude"),
            t.base.join(r"local\Microsoft\WindowsApps"),
        ];
        let all = scan(&r);
        assert_eq!(kinds(&all), vec![Kind::Path]);
        assert!(same_path(&all[0].path, &custom));
    }

    #[test]
    fn a_path_entry_pointing_at_a_known_copy_is_not_double_counted() {
        let t = Tree::new("path-dup");
        t.file(r"home\.local\bin\claude.exe");
        let mut r = t.roots();
        r.path_dirs = vec![t.base.join(r"home\.local\bin")];
        assert_eq!(kinds(&scan(&r)), vec![Kind::Native]);
    }

    #[test]
    fn vendored_copies_are_excluded() {
        let t = Tree::new("vendored");
        t.file(r"proj\claude-code-cli\claude.exe");
        let mut r = t.roots();
        r.path_dirs = vec![t.base.join(r"proj\claude-code-cli")];
        assert!(scan(&r).is_empty());
    }

    #[test]
    fn scoop_prefers_current() {
        let t = Tree::new("scoop");
        let current = t.file(r"home\scoop\apps\claude-code\current\claude.exe");
        t.file(r"home\scoop\apps\claude-code\2.1.267\claude.exe");
        let r = t.roots();
        let p = preferred_cli(&r).unwrap();
        assert_eq!(p.kind, Kind::Scoop);
        assert!(same_path(&p.path, &current));
    }

    #[test]
    fn stale_copies_are_found_next_to_every_copy() {
        let t = Tree::new("stale");
        t.file(r"home\.local\bin\claude.exe");
        let a = t.file(r"home\.local\bin\claude.exe.old.1757000000");
        t.file(r"roaming\Claude-NEW1\claude-code\2.1.258\claude.exe");
        let b = t.file(r"roaming\Claude-NEW1\claude-code\2.1.258\claude.exe.old.123");
        t.file(r"local\Microsoft\WinGet\Packages\Anthropic.ClaudeCode_x\claude.exe");
        let c = t.file(r"local\Microsoft\WinGet\Packages\Anthropic.ClaudeCode_x\claude.exe.old.9");
        let r = t.roots();
        let s = stale_copies(&r);
        assert_eq!(s.len(), 3, "{s:?}");
        for want in [a, b, c] {
            assert!(
                s.iter().any(|x| same_path(x, &want)),
                "漏了 {}",
                want.display()
            );
        }
    }

    #[test]
    fn version_keys_sort_numerically() {
        assert!(version_key("2.1.100") > version_key("2.1.99"));
        assert!(version_key("app-1.49585.0") > version_key("app-1.9.0"));
        assert_eq!(version_key("2.1.267"), vec![2, 1, 267]);
        assert!(version_key("").is_empty());
    }

    #[test]
    fn desktop_process_paths_are_recognised_without_string_splicing() {
        let local = Path::new(r"C:\Users\Demo'Quote [x]\AppData\Local");
        // 用户名带 ' 和 [ ]：旧版拼进 PowerShell 就坏在这里。
        assert!(is_desktop_process_path(
            Path::new(
                r"C:\Users\Demo'Quote [x]\AppData\Local\AnthropicClaude\app-1.2.3\claude.exe"
            ),
            Some(local)
        ));
        assert!(is_desktop_process_path(
            Path::new(r"c:/users/demo'quote [x]/appdata/local/anthropicclaude/Update.exe"),
            Some(local)
        ));
        // MSIX 包目录。
        assert!(is_desktop_process_path(
            Path::new(r"C:\Program Files\WindowsApps\Claude_1.0.0.0_x64__abcdefg\app\claude.exe"),
            Some(local)
        ));
        // 执行别名不是包目录。
        assert!(!is_desktop_process_path(
            Path::new(r"C:\Users\Demo'Quote [x]\AppData\Local\Microsoft\WindowsApps\claude.exe"),
            Some(local)
        ));
        // Claude Code 的副本一个都不能认成桌面端 —— 认错了看门狗会连它一起杀。
        for cli in [
            r"C:\Users\Demo'Quote [x]\.local\bin\claude.exe",
            r"C:\Users\Demo'Quote [x]\AppData\Roaming\Claude\claude-code\2.1.260\claude.exe",
            r"C:\Users\Demo'Quote [x]\AppData\Local\AnthropicClaudeX\claude.exe",
        ] {
            assert!(
                !is_desktop_process_path(Path::new(cli), Some(local)),
                "{cli}"
            );
        }
    }

    #[test]
    fn desktop_managed_paths_cover_every_profile() {
        let ro = Path::new(r"C:\Users\me\AppData\Roaming");
        assert!(is_desktop_managed_path(
            Path::new(r"C:\Users\me\AppData\Roaming\Claude\claude-code\2.1.260\claude.exe"),
            Some(ro)
        ));
        assert!(is_desktop_managed_path(
            Path::new(r"C:\Users\me\AppData\Roaming\Claude-NEW1\claude-code\2.1.258\claude.exe"),
            Some(ro)
        ));
        assert!(!is_desktop_managed_path(
            Path::new(r"C:\Users\me\AppData\Roaming\Claude Code\x\claude.exe"),
            Some(ro)
        ));
        assert!(!is_desktop_managed_path(
            Path::new(r"C:\Users\me\.local\bin\claude.exe"),
            Some(ro)
        ));
    }

    #[test]
    fn npm_version_is_read_from_package_json_without_running_anything() {
        let t = Tree::new("npmver");
        let p = t
            .base
            .join(r"roaming\npm\node_modules\@anthropic-ai\claude-code\package.json");
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(
            &p,
            r#"{"name":"@anthropic-ai/claude-code","version":"2.1.267"}"#,
        )
        .unwrap();
        assert_eq!(npm_version(&t.roots()).as_deref(), Some("2.1.267"));
    }
}
