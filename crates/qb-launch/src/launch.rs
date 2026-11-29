//! Executable inventory adapters and client defaults. Process launch is owned by sessions.

use crate::error::{GateError, Result};
use crate::gate::watchdog::WatchMode;
use serde::{Deserialize, Serialize};
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use ts_rs::TS;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
#[serde(rename_all = "kebab-case")]
pub enum LaunchTarget {
    ClaudeCode,
    ClaudeDesktop,
    Codex,
    /// 反重力 Hub（0.26.0）。Electron 单实例 + 托盘后台运行，档位同桌面端。
    Antigravity,
    /// 反重力 IDE（VS Code 分支）。跟 Hub 共用门禁开关。
    AntigravityIde,
}

impl LaunchTarget {
    /// 客户端 → 启动目标。**全项目只有这一张映射表。**
    ///
    /// 跟「Claude 装在哪只有一张 inventory」是同一个理由：可执行文件、
    /// 门禁开关、看门狗档位三样都从这里分叉。各映射各的，漏掉的那一处
    /// 就会悄悄接错档 —— `session_launch` 原来就硬写着 `WatchMode::Cli`，
    /// 经它启动的桌面端挂的是命令行那一档。
    ///
    /// 阶段 4 加的两档中转软件（Gemini CLI、Grok Build，[`Client::is_relay_only`]）**没有启动目标**（`None`）：
    /// 它们不归门禁管、不持租约，起的是一个带窗口的命令行（`usecase::relay_cli`），不走这一张表后面那一套。
    ///
    /// [`Client::is_relay_only`]: crate::domain::Client::is_relay_only
    pub fn of(client: crate::domain::Client) -> Option<Self> {
        match client {
            crate::domain::Client::ClaudeCode => Some(LaunchTarget::ClaudeCode),
            crate::domain::Client::ClaudeDesktop => Some(LaunchTarget::ClaudeDesktop),
            crate::domain::Client::Codex => Some(LaunchTarget::Codex),
            crate::domain::Client::Antigravity => Some(LaunchTarget::Antigravity),
            crate::domain::Client::AntigravityIde => Some(LaunchTarget::AntigravityIde),
            crate::domain::Client::GeminiCli | crate::domain::Client::GrokBuild => None,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            LaunchTarget::ClaudeCode => "Claude Code",
            LaunchTarget::ClaudeDesktop => "Claude 桌面端",
            LaunchTarget::Codex => "Codex 桌面端",
            LaunchTarget::Antigravity => "反重力",
            LaunchTarget::AntigravityIde => "反重力 IDE",
        }
    }

    /// 租约持有者标识，会写进 ip-gate.log。
    pub fn holder(self) -> &'static str {
        match self {
            LaunchTarget::ClaudeCode => "claude-code",
            LaunchTarget::ClaudeDesktop => "claude-desktop",
            LaunchTarget::Codex => "codex",
            LaunchTarget::Antigravity => "antigravity",
            LaunchTarget::AntigravityIde => "antigravity-ide",
        }
    }

    /// 挂哪一档看门狗。
    ///
    /// 桌面端那档查不到 IP **立即关闭不给宽限** —— 它冻不住，
    /// 「等等看」的实际含义就是让它在无法核实的网络上继续跑。
    pub fn watch_mode(self) -> WatchMode {
        match self {
            LaunchTarget::ClaudeCode => WatchMode::Cli,
            LaunchTarget::ClaudeDesktop
            | LaunchTarget::Codex
            | LaunchTarget::Antigravity
            | LaunchTarget::AntigravityIde => WatchMode::Desktop,
        }
    }

    /// 这个可执行文件归门禁管吗 —— 起之前要验 IP 解锁，起来之后持租约。
    ///
    /// Codex 跟着设置走：0.25.0 起**默认归门禁管**（使用者定的），在「IP 锁」弹窗里
    /// 移出之后「启动 Codex」才是单纯起个进程 —— 不验 IP、不动任何 ACL、不持租约。
    ///
    /// ⚠ 这**不是**「判不过时收不收这个会话」—— 那是 [`Self::stops_with_gate`]。
    /// 两件事必须分开，理由见那个函数。
    pub fn gated(self) -> bool {
        match self {
            LaunchTarget::Codex => crate::settings::codex_under_gate(),
            // 反重力两档共用一个开关（0.26.0，默认归门禁）：同一个 Google 账户，只管一个就是给另一个留门。
            LaunchTarget::Antigravity | LaunchTarget::AntigravityIde => {
                crate::settings::antigravity_under_gate()
            }
            _ => true,
        }
    }

    /// 这一次启动归不归 IP 锁管：起之前验 IP、解锁，起来之后持租约、挂看门狗。
    ///
    /// # 中转一律不归（2026-11-13，使用者定的）
    ///
    /// 原来中转会话也要先验 IP 才起得来、起来之后持租约 —— 理由是 Deny ACE 按文件加，中转会话
    /// 跟官方共用同一个 claude.exe，不解锁就起不来。结果是官方账户的 IP 锁原样压在中转上：
    /// 不开代理（出口不在白名单里）就打不开中转；IP 一变看门狗把文件锁上，中转会话里 Claude Code
    /// 的搜索（拿自己的 exe 再起一个进程跑内置 ripgrep）跟着坏。使用者的原话：
    /// 「官方账户功能的 IP 锁错误地应用到了中转站功能，而中转站并不需要 IP 锁，请你删除这个联接」。
    ///
    /// 现在中转起的是**不上锁的文件**（[`resolve_relay`]）：不验 IP、不解锁、不持租约、不挂看门狗，
    /// 官方那份照旧锁着 —— 中转不会顺手把官方的门打开。
    pub fn gated_for(self, identity: crate::domain::IdentityKind) -> bool {
        self.gated() && identity != crate::domain::IdentityKind::Relay
    }

    /// 门禁判不过的时候，要不要收掉这个会话？跟 [`Self::gated_for`] 同一个答案：中转不收。
    ///
    /// 门禁存在的唯一目的是别让你的 Anthropic 官方账号在没核实过的出口上发请求。中转请求
    /// 打的是第三方端点、用的是你自己买的 API Key、不带官方 OAuth 身份 —— 收它保护收益是零，
    /// 代价是把正在写的对话弄丢，而中转站的典型使用者恰恰就是出口 IP 会变的那群人。
    ///
    /// 同理，会话内 hook 也不往中转环境目录里写（`gate::hook::set_hook`）。
    pub fn stops_with_gate(self, identity: crate::domain::IdentityKind) -> bool {
        self.gated_for(identity)
    }
}

/// 中转会话起哪个文件（2026-11-13）。**都是不上锁的那一份**，见 [`LaunchTarget::gated_for`]。
///
/// * Claude Code：面板数据目录里的中转专用副本（[`relay_cli`]）；
/// * 桌面端：直接起当前版本的 `app-<版本>\claude.exe` —— 它本来就不上锁（硬约束 2：一加桌面端开新窗口就崩），
///   上锁的只有根上的存根，而存根做的事就是挑最大的那个 `app-*` 起它（[`inventory::desktop_app_dir`] 同一套挑法）；
/// * Codex：Store 版不在锁的清单里，跟官方起的是同一个。
///
/// * macOS：没有执行锁，官方那份本来就能直接起，中转就起 [`resolve`] 给的同一份
///   （Windows 的 `AnthropicClaude\app-*` 在 Mac 上不存在，复制副本也没有意义）。
///   中转不验 IP、不持租约、hook 不写进中转目录，这几条在 Mac 上同样成立。
///
/// [`inventory::desktop_app_dir`]: crate::install::inventory::desktop_app_dir
pub fn resolve_relay(target: LaunchTarget) -> Result<PathBuf> {
    if cfg!(target_os = "macos") {
        return match target {
            LaunchTarget::Antigravity | LaunchTarget::AntigravityIde => {
                Err(GateError::Other("反重力没有中转路径".into()))
            }
            _ => resolve(target),
        };
    }
    match target {
        LaunchTarget::ClaudeCode => relay_cli(),
        LaunchTarget::ClaudeDesktop => {
            let local = dirs::data_local_dir().unwrap_or_default();
            crate::install::inventory::desktop_app_dir(&local)
                .map(|(_, dir)| dir.join("claude.exe"))
                .filter(|p| p.is_file())
                .ok_or_else(|| {
                    GateError::Other(
                        "找不到 Claude 桌面端（%LOCALAPPDATA%\\AnthropicClaude\\app-<版本>\\claude.exe）。\
                         没装的话先在「软件」页装好；MSIX 方式装的桌面端面板起不了。"
                            .into(),
                    )
                })
        }
        LaunchTarget::Codex => resolve(target),
        LaunchTarget::Antigravity | LaunchTarget::AntigravityIde => {
            Err(GateError::Other("反重力没有中转路径".into()))
        }
    }
}

/// 中转专用的 Claude Code：从启动官方用的那份复制到 [`relay_cli_root`]，跟着它的版本走。
///
/// 官方那份可能正锁着 —— 锁只拒绝「执行」，读和复制不受影响；复制出来的文件也不带那条 Deny（实测）。
///
/// [`relay_cli_root`]: crate::install::inventory::relay_cli_root
pub fn relay_cli() -> Result<PathBuf> {
    let roots = crate::install::inventory::Roots::current();
    // 要 exe，不要 npm 的 claude.cmd：批处理背后跑的还是那份（会被锁的）原生文件。
    let source = crate::install::inventory::preferred_exe(&roots).ok_or_else(|| {
        GateError::Other("找不到 Claude Code 的可执行文件，请先在「软件」页装好。".into())
    })?;
    ensure_relay_copy(
        &source,
        &crate::install::inventory::relay_cli_root(&qb_foundation::paths::state_dir()),
    )
}

/// 在 `root` 底下备好 `source` 的一份副本：同一版（大小 + 修改时间）已经有了就直接用，
/// 否则先复制成 `.partial` 再改名（复制到一半断了不会留下一个起不来的 exe）。
/// 旧版本的副本顺手删掉；正在跑的删不掉，下次再删。只做文件操作，可以对临时目录单测。
pub fn ensure_relay_copy(source: &Path, root: &Path) -> Result<PathBuf> {
    let meta = std::fs::metadata(source).map_err(|e| {
        GateError::Other(format!("读不到 Claude Code（{}）：{e}", source.display()))
    })?;
    let stamp = meta
        .modified()
        .ok()
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let key = format!("{}-{stamp}", meta.len());
    let dir = root.join(&key);
    let name = source
        .file_name()
        .map(|n| n.to_os_string())
        .unwrap_or_else(|| "claude.exe".into());
    let dest = dir.join(&name);
    let ready = std::fs::metadata(&dest).is_ok_and(|m| m.len() == meta.len());
    if !ready {
        std::fs::create_dir_all(&dir)?;
        let partial = dir.join(format!("{}.partial", name.to_string_lossy()));
        std::fs::copy(source, &partial).map_err(|e| {
            GateError::Other(format!(
                "准备中转专用的 Claude Code 副本失败（{} → {}）：{e}",
                source.display(),
                partial.display()
            ))
        })?;
        std::fs::rename(&partial, &dest)?;
    }
    if let Ok(entries) = std::fs::read_dir(root) {
        for entry in entries.flatten() {
            if entry.file_name().to_string_lossy() != key && entry.path().is_dir() {
                let _ = std::fs::remove_dir_all(entry.path());
            }
        }
    }
    Ok(dest)
}

#[derive(Debug, Clone, Serialize, TS)]
#[ts(export)]
pub struct LaunchResult {
    pub target: LaunchTarget,
    pub path: String,
    pub pid: Option<u32>,
    pub watchdog: WatchMode,
    pub detail: String,
    /// Claude Code 用的是哪个账户槽位。`None` = 没有激活槽位，用的是默认目录。
    pub slot: Option<String>,
}

/// 关掉非必要遥测的那几个变量。
///
/// **只列 Claude Code 自己文档里有的，外加一个通用标准 `DO_NOT_TRACK`。**
/// 不照着别的项目抄一长串：设一个不存在的变量等于什么都没关，
/// 而界面上却写着「已关闭」—— 那是在说谎。界面上会把这几个原样列出来，
/// 使用者自己就能核。
///
/// ⚠ **这跟封号风险无关。** 你的 API 请求照样带着账号凭证发给 Anthropic，
/// 出口 IP 照样是那个 IP。它关掉的只是崩溃报告与使用统计这类非必要流量，
/// 跟在编辑器里关遥测是同一件事。
pub const TELEMETRY_OFF: &[(&str, &str)] = &[
    ("CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC", "1"),
    ("DISABLE_TELEMETRY", "1"),
    ("DISABLE_ERROR_REPORTING", "1"),
    ("DISABLE_BUG_COMMAND", "1"),
    ("DO_NOT_TRACK", "1"),
];

/// Claude Code 的启动环境。纯函数，可单测 —— 两个变量为什么必须有，见文件头。
pub fn claude_code_env(slot_dir: Option<&Path>) -> Vec<(&'static str, OsString)> {
    claude_code_env_with(slot_dir, crate::settings::load().disable_telemetry)
}

pub fn claude_code_env_with(
    slot_dir: Option<&Path>,
    disable_telemetry: bool,
) -> Vec<(&'static str, OsString)> {
    let mut v: Vec<(&'static str, OsString)> = vec![("DISABLE_AUTOUPDATER", "1".into())];
    if let Some(d) = slot_dir {
        v.push(("CLAUDE_CONFIG_DIR", d.as_os_str().to_owned()));
    }
    if disable_telemetry {
        for (k, val) in TELEMETRY_OFF {
            v.push((k, (*val).into()));
        }
    }
    v
}

/// 桌面端存根路径。
///
/// **必须是 `AnthropicClaude\claude.exe` 这个根下的存根**，不能是 `app-*` 下那份：
/// 后者是运行时副本，我们既不给它上锁，也不该绕过存根直接拉它 ——
/// 存根负责挑当前版本，跳过去会在升级后指向旧版。
#[cfg(target_os = "macos")]
pub fn desktop_stub() -> Option<PathBuf> {
    crate::install::macos_install::executable("Claude")
}

#[cfg(not(target_os = "macos"))]
pub fn desktop_stub() -> Option<PathBuf> {
    let p = dirs::data_local_dir()?
        .join("AnthropicClaude")
        .join("claude.exe");
    p.is_file().then_some(p)
}

/// 决定要起哪个文件。
pub fn resolve(target: LaunchTarget) -> Result<PathBuf> {
    match target {
        // 与检测、上锁共用同一张位置表（install::inventory），
        // 免得「检测到的那份」「锁住的那份」「启动的那份」各是各的。
        // npm 装的 claude.cmd 也在候选里（排最后）—— 它锁不上，但照样要先验 IP 再起。
        LaunchTarget::ClaudeCode => {
            crate::install::inventory::preferred_cli(&crate::install::inventory::Roots::current())
                .map(|i| i.path)
                .ok_or_else(|| {
                    GateError::Other("找不到 Claude Code，请先在「环境与安装」里装好。".into())
                })
        }
        LaunchTarget::ClaudeDesktop => desktop_stub().ok_or_else(|| {
            if cfg!(target_os = "macos") {
                return GateError::Other(
                    "找不到 Claude.app，请将官方 Mac 应用放进「应用程序」目录。".into(),
                );
            }
            GateError::Other(
                "找不到 Claude 桌面端的启动存根（%LOCALAPPDATA%\\AnthropicClaude\\claude.exe）。\
                 没装的话先在「环境与安装」里装好；如果是 MSIX 方式装的，请从开始菜单打开 ——\
                 面板没法替 MSIX 版上锁或启动。"
                    .into(),
            )
        }),
        // 与检测共用同一份候选路径表，免得「检测到的那份」和「启动的那份」
        // 不是同一个。
        LaunchTarget::Codex => crate::install::codex_desktop::detect()?
            .executable
            .map(PathBuf::from)
            .ok_or_else(|| {
                GateError::Other(if cfg!(target_os = "macos") {
                    "未找到 Codex.app，请将官方 Mac 应用放进「应用程序」目录。".into()
                } else {
                    "未找到 Codex 桌面端，请先安装 Microsoft Store 桌面应用。".into()
                })
            }),
        // 跟检测、上锁共用 `install::antigravity` 那一张表。
        LaunchTarget::Antigravity | LaunchTarget::AntigravityIde => {
            let product = if self_is_hub(target) {
                crate::install::antigravity::Product::Hub
            } else {
                crate::install::antigravity::Product::Ide
            };
            let local = dirs::data_local_dir().unwrap_or_default();
            let exe = product.launcher(&local);
            if exe.is_file() {
                Ok(exe)
            } else {
                Err(GateError::Other(format!(
                    "找不到{}（{}）。没装的话到「软件」页按官网链接装好；面板不分发 Google 的安装包。",
                    product.label(),
                    exe.display()
                )))
            }
        }
    }
}

fn self_is_hub(target: LaunchTarget) -> bool {
    matches!(target, LaunchTarget::Antigravity)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 遥测开关**默认不设任何变量** —— 关掉的开关就该什么都不做。
    #[test]
    fn telemetry_vars_are_absent_by_default() {
        let env = claude_code_env_with(None, false);
        for (k, _) in TELEMETRY_OFF {
            assert!(!env.iter().any(|(n, _)| n == k), "{k} 不该在默认环境里");
        }
    }

    /// 打开之后这几个必须都在，而且值要对得上界面上列的那份。
    ///
    /// 界面上把变量名原样印出来供使用者核对 —— 两边对不上就是在骗他。
    #[test]
    fn telemetry_vars_match_what_the_ui_lists() {
        let env = claude_code_env_with(None, true);
        for (k, want) in TELEMETRY_OFF {
            let got = env.iter().find(|(n, _)| n == k).map(|(_, v)| v.clone());
            assert_eq!(
                got.as_deref().and_then(|o| o.to_str()),
                Some(*want),
                "{k} 没设或者值不对"
            );
        }
        // 原有的两个变量不能因为加了遥测就丢了。
        assert!(env.iter().any(|(n, _)| *n == "DISABLE_AUTOUPDATER"));
    }

    #[test]
    fn desktop_gets_the_no_grace_watchdog() {
        // 这两档不能弄反。两个档位查不到 IP 都立即关闭；
        // 反了的话要么会误杀正在工作的 Claude Code，要么会让桌面端
        // 在无法核实的网络上多跑三分钟。
        assert_eq!(LaunchTarget::ClaudeDesktop.watch_mode(), WatchMode::Desktop);
        assert_eq!(LaunchTarget::ClaudeCode.watch_mode(), WatchMode::Cli);
    }

    /// 中转不归 IP 锁管（2026-11-13，使用者定的）：不验 IP、不持租约、IP 变了也不收。
    ///
    /// 官方那一侧一点没松：同一个可执行文件，官方身份照旧要先验 IP 才解锁。
    /// 中转之所以能不解锁就起来，是因为它起的是另一份不上锁的文件（`resolve_relay`），
    /// 而不是把官方那份的锁打开。
    #[test]
    fn relay_sessions_never_touch_the_gate() {
        use crate::domain::IdentityKind;
        for target in [LaunchTarget::ClaudeCode, LaunchTarget::ClaudeDesktop] {
            assert!(target.gated(), "{target:?} 的官方可执行文件仍归门禁管");
            assert!(target.gated_for(IdentityKind::Official));
            assert!(target.stops_with_gate(IdentityKind::Official));
            assert!(
                !target.gated_for(IdentityKind::Relay),
                "{target:?} 的中转会话不该验 IP、不该持租约"
            );
            assert!(
                !target.stops_with_gate(IdentityKind::Relay),
                "{target:?} 的中转会话不该被门禁收掉"
            );
        }
        // Codex 归不归门禁跟着设置走，但中转那一档无论如何都不归。
        assert!(!LaunchTarget::Codex.gated_for(IdentityKind::Relay));
    }

    /// 中转专用副本：同一版只复制一次，换版本换一份并删掉旧的；源文件找不到要报错，不能回一个不存在的路径。
    #[test]
    fn relay_copy_is_reused_per_version_and_old_ones_are_dropped() {
        let base = std::env::temp_dir().join(format!("qb-relay-copy-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let src_dir = base.join("src");
        let root = base.join("relay");
        std::fs::create_dir_all(&src_dir).unwrap();
        let source = src_dir.join("claude.exe");
        std::fs::write(&source, b"v1").unwrap();

        let first = ensure_relay_copy(&source, &root).unwrap();
        assert_eq!(std::fs::read(&first).unwrap(), b"v1");
        assert_eq!(first.file_name().unwrap(), "claude.exe");
        assert!(
            first.starts_with(&root),
            "副本只能在给定的根底下：{first:?}"
        );
        let again = ensure_relay_copy(&source, &root).unwrap();
        assert_eq!(first, again, "同一版不该再复制一份");

        // 换一版（大小不同）：新目录，旧目录删掉，没有残留的 .partial。
        std::fs::write(&source, b"version-2").unwrap();
        let second = ensure_relay_copy(&source, &root).unwrap();
        assert_ne!(first, second);
        assert_eq!(std::fs::read(&second).unwrap(), b"version-2");
        assert!(!first.exists(), "旧版本的副本要删掉");
        let leftovers: Vec<_> = std::fs::read_dir(second.parent().unwrap())
            .unwrap()
            .flatten()
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .collect();
        assert_eq!(leftovers, vec!["claude.exe".to_string()]);

        assert!(ensure_relay_copy(&src_dir.join("missing.exe"), &root).is_err());
        let _ = std::fs::remove_dir_all(&base);
    }

    /// GPT（Codex）默认归门禁管（0.25.0，使用者定的；设置里存的是反义的
    /// `codex_outside_gate`）。⛔ 单测不许写运行期状态文件，所以这里只看默认值那条路：
    /// 没有 settings.json 时 `codex_under_gate()` 读到的就是 `Settings::default()`。
    /// 真机上的开关行为由 `settings.rs` 的测试钉。
    #[test]
    fn codex_is_gated_by_default() {
        use crate::domain::IdentityKind;
        assert!(!crate::settings::Settings::default().codex_outside_gate);
        // gated() 直接跟着设置走，别的目标恒为 true。
        assert_eq!(
            LaunchTarget::Codex.gated(),
            crate::settings::codex_under_gate()
        );
        // 归门禁时官方身份要收、中转身份不收 —— 跟 Claude 两个目标同一条规矩。
        if LaunchTarget::Codex.gated() {
            assert!(LaunchTarget::Codex.stops_with_gate(IdentityKind::Official));
            assert!(!LaunchTarget::Codex.stops_with_gate(IdentityKind::Relay));
        }
        assert_eq!(LaunchTarget::Codex.watch_mode(), WatchMode::Desktop);
    }

    /// 反重力两档默认归门禁（使用者 2026-09-20 定的），档位是桌面档（零宽限），
    /// 两档共用一个开关 —— 同一个 Google 账户只管一半就是留门。
    #[test]
    fn antigravity_is_gated_by_default_on_the_desktop_tier() {
        use crate::domain::IdentityKind;
        assert!(!crate::settings::Settings::default().antigravity_outside_gate);
        for t in [LaunchTarget::Antigravity, LaunchTarget::AntigravityIde] {
            assert_eq!(t.gated(), crate::settings::antigravity_under_gate());
            assert_eq!(t.watch_mode(), WatchMode::Desktop);
            if t.gated() {
                assert!(t.stops_with_gate(IdentityKind::Official));
            }
        }
        assert_eq!(
            LaunchTarget::Antigravity.gated(),
            LaunchTarget::AntigravityIde.gated(),
            "两档必须共用一个开关"
        );
        assert_eq!(
            LaunchTarget::of(crate::domain::Client::Antigravity),
            Some(LaunchTarget::Antigravity)
        );
        assert_eq!(
            LaunchTarget::of(crate::domain::Client::AntigravityIde),
            Some(LaunchTarget::AntigravityIde)
        );
        // 阶段 4 的两档中转软件没有启动目标：不归门禁、不持租约。
        assert_eq!(LaunchTarget::of(crate::domain::Client::GeminiCli), None);
        assert_eq!(LaunchTarget::of(crate::domain::Client::GrokBuild), None);
        assert_ne!(
            LaunchTarget::Antigravity.holder(),
            LaunchTarget::AntigravityIde.holder()
        );
    }

    #[test]
    fn holders_are_distinct_and_stable() {
        // holder 会写进 ip-gate.log，也显示在界面上的「已租给 …」。
        assert_ne!(
            LaunchTarget::ClaudeCode.holder(),
            LaunchTarget::ClaudeDesktop.holder()
        );
        assert_eq!(LaunchTarget::ClaudeCode.holder(), "claude-code");
        assert_eq!(LaunchTarget::ClaudeDesktop.holder(), "claude-desktop");
    }

    #[test]
    fn targets_round_trip_as_kebab_case() {
        // 前端 `LaunchTarget` 是 'claude-code' | 'claude-desktop'。
        assert_eq!(
            serde_json::to_string(&LaunchTarget::ClaudeCode).unwrap(),
            "\"claude-code\""
        );
        let back: LaunchTarget = serde_json::from_str("\"claude-desktop\"").unwrap();
        assert_eq!(back, LaunchTarget::ClaudeDesktop);
    }

    #[test]
    fn claude_code_gets_the_slot_dir_and_no_autoupdate() {
        // 回归：移植时这两个变量都丢了。丢了 CLAUDE_CONFIG_DIR，切到哪个槽位
        // Claude Code 都读默认目录、弹登录界面；丢了 DISABLE_AUTOUPDATER，
        // 自动更新写的新 exe 没有 Deny，门禁跟着旧文件没了。
        let dir =
            std::path::Path::new(r"C:\Users\me\AppData\Local\ClaudeIpGate\claude-profile-main");
        let env = claude_code_env(Some(dir));
        let get = |k: &str| env.iter().find(|(n, _)| *n == k).map(|(_, v)| v.clone());
        assert_eq!(get("CLAUDE_CONFIG_DIR"), Some(dir.as_os_str().to_owned()));
        assert_eq!(get("DISABLE_AUTOUPDATER"), Some("1".into()));
        // 必须是具体槽位目录，不能是 claude-profile 联结点本身 ——
        // 联结点换指向之后旧会话会穿过它把 token 写进别的槽位。
        assert!(!get("CLAUDE_CONFIG_DIR")
            .unwrap()
            .to_string_lossy()
            .ends_with(r"\claude-profile"));
    }

    #[test]
    fn without_a_slot_claude_code_keeps_its_own_default_dir() {
        let env = claude_code_env(None);
        assert!(env.iter().all(|(k, _)| *k != "CLAUDE_CONFIG_DIR"));
        assert!(env
            .iter()
            .any(|(k, v)| *k == "DISABLE_AUTOUPDATER" && v == "1"));
    }

    #[test]
    fn desktop_stub_is_never_the_runtime_copy() {
        // 存根在 AnthropicClaude 根下；app-* 那份是运行时副本，
        // 既不上锁也不该直接拉起。这条判断与 targets.rs 的排除逻辑一致。
        if let Some(p) = desktop_stub() {
            assert!(!crate::gate::targets::is_desktop_runtime_copy(&p));
        }
    }
}
