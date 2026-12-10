//! 系统级执行锁：门关着时用 Windows「应用控制」在内核里拒绝 Anthropic 签名的程序（2026-12-10）。
//!
//! 设置里的开关 `system_exec_lock`（默认关）。规则、提权、改服务这些系统调用在 `qb_platform::app_control`。
//!
//! * [`lock`]（跟着 `lock_all`）：开关开着、白名单不空、系统支持时，规则还没生效就提权跑一趟
//!   `qb-gate.exe --system-lock on`：部署规则、把 MSIX 版随包装的那个 SYSTEM 服务改成手动启动、停掉它。
//!   规则已经生效就只停服务（停服务不要管理员）。
//! * [`unlock`]（跟着 `unlock_all`，即门验过 IP、开了）：规则在生效就提权跑一趟 `--system-lock off` 撤掉 ——
//!   **不看开关**：开关关掉之后留下的规则也得撤，不然 Claude 永远起不来。
//! * 卸载 QB Gate 之前（安装包的 `NSIS_HOOK_PREUNINSTALL`）也跑 `--system-lock off`。
//!
//! 提权在使用者的电脑上会弹 UAC。拒了、失败只记一笔，不算上锁失败：文件级锁、MSIX 启动拦截、
//! 看门狗照旧都在 —— 算失败的话关门流程会反复重试、反复弹框。
//!
//! # 规则生效时
//!
//! Anthropic 签名的程序一律起不来，面板自己想起的也一样（比如软件页查 `claude --version`）——
//! 门关着时它们本来就不该起。**已经在跑的不受影响**（内核只在加载映像时查），所以关门时照旧
//! 由看门狗把跑着的收掉；那个服务在 [`lock`] 里停。

use crate::error::{GateError, Result};
use std::path::PathBuf;
use std::time::Duration;

/// `qb-gate.exe --system-lock on|off`。
pub const ARG: &str = "--system-lock";
/// 已经是提权后的那一趟，不再自己提权（防止提权没拿到管理员令牌时无限套娃）。
const NO_ELEVATE: &str = "--no-elevate";
/// UAC 框等人点的时间也算在里面。
const ELEVATED_TIMEOUT: Duration = Duration::from_secs(180);

#[derive(Debug, PartialEq, Eq)]
pub enum LockPlan {
    Skip,
    /// 规则已经生效：只停那个服务（不要管理员）。
    StopServiceOnly,
    Deploy,
}

/// 上锁时做什么。**纯函数**。
pub fn plan_lock(
    enabled: bool,
    allowlist_nonempty: bool,
    supported: bool,
    active: bool,
) -> LockPlan {
    // 硬约束 4「白名单为空时不许上锁」：空名单下门永远开不了，内核级的锁更撤不掉。
    if !enabled || !allowlist_nonempty || !supported {
        return LockPlan::Skip;
    }
    if active {
        LockPlan::StopServiceOnly
    } else {
        LockPlan::Deploy
    }
}

/// 上锁时调。返回给人看（记日志）的一句；没开、不支持、规则已生效时是 `None`。
pub fn lock() -> Option<String> {
    let allow = super::allowlist::read().is_ok_and(|l| !l.is_empty());
    match plan_lock(
        crate::settings::system_exec_lock(),
        allow,
        crate::app_control::supported(),
        crate::app_control::is_active(),
    ) {
        LockPlan::Skip => None,
        LockPlan::StopServiceOnly => {
            crate::app_control::stop_service();
            None
        }
        LockPlan::Deploy => Some(match elevate("on") {
            Ok(()) if crate::app_control::is_active() => {
                "系统级执行锁已上锁：Anthropic 签名的程序在内核里被拒".into()
            }
            Ok(()) => {
                "系统级执行锁没上：提权那一趟结束了，可规则没生效（文件级锁和看门狗照旧）".into()
            }
            Err(e) => format!("系统级执行锁没上：{e}（文件级锁和看门狗照旧）"),
        }),
    }
}

/// 开门时调。规则没生效时是 `None`。
pub fn unlock() -> Option<String> {
    if !crate::app_control::is_active() {
        return None;
    }
    Some(match elevate("off") {
        Ok(()) if !crate::app_control::is_active() => "系统级执行锁已撤".into(),
        Ok(()) => "系统级执行锁没撤掉：提权那一趟结束了，可规则还在生效".into(),
        Err(e) => format!("系统级执行锁没撤掉：{e}"),
    })
}

/// `qb-gate.exe --system-lock on|off [--no-elevate]` 的入口，返回进程退出码。
///
/// 没提权就把自己提权再跑一遍（卸载钩子走这条）；`off` 且规则本来就没生效时直接成功，不白弹 UAC。
pub fn run_cli(rest: &[String]) -> i32 {
    let mode = rest.first().map(String::as_str).unwrap_or("");
    if mode == "off" && !crate::app_control::is_active() {
        return 0;
    }
    if !crate::app_control::is_elevated() && !rest.iter().any(|a| a == NO_ELEVATE) {
        let relaunch = std::env::current_exe()
            .map_err(|e| GateError::Other(format!("找不到自己的路径：{e}")))
            .and_then(|exe| {
                crate::app_control::run_elevated(
                    &exe,
                    &format!("{ARG} {mode} {NO_ELEVATE}"),
                    ELEVATED_TIMEOUT,
                )
            });
        return match relaunch {
            Ok(code) => code as i32,
            Err(e) => {
                crate::audit::write(&format!("系统级执行锁（{mode}）：{e}"));
                1
            }
        };
    }
    match apply(mode) {
        Ok(note) => {
            crate::audit::write(&format!("系统级执行锁（管理员）：{note}"));
            0
        }
        Err(e) => {
            crate::audit::write(&format!("系统级执行锁（管理员）失败：{e}"));
            1
        }
    }
}

/// 提权后真正做事的那一趟。
fn apply(mode: &str) -> Result<String> {
    match mode {
        "on" => {
            crate::app_control::deploy()?;
            let mut notes = vec!["规则已部署".to_string()];
            match crate::app_control::service_off_boot() {
                Ok(Some(n)) => notes.push(n),
                Ok(None) => {}
                Err(e) => notes.push(format!("改桌面端服务的启动方式失败：{e}")),
            }
            crate::app_control::stop_service();
            Ok(notes.join("；"))
        }
        "off" => {
            crate::app_control::remove()?;
            Ok("规则已撤".into())
        }
        other => Err(GateError::Other(format!("不认识的 {ARG} 参数：{other:?}"))),
    }
}

/// 让面板自己提权跑一趟。已经是管理员就直接做。
fn elevate(mode: &str) -> Result<()> {
    if crate::app_control::is_elevated() {
        return apply(mode).map(|note| crate::audit::write(&format!("系统级执行锁：{note}")));
    }
    let exe = panel_exe().ok_or_else(|| GateError::Other("单测 / 示例程序里不提权".into()))?;
    let code = crate::app_control::run_elevated(
        &exe,
        &format!("{ARG} {mode} {NO_ELEVATE}"),
        ELEVATED_TIMEOUT,
    )?;
    if code == 0 {
        Ok(())
    } else {
        Err(GateError::Other(format!(
            "提权那一趟退出码 {code}（原因见日志里「系统级执行锁（管理员）」那一行）"
        )))
    }
}

/// 面板本体的路径。单测（[`crate::repository::in_test_binary`]，新旧两种目录布局都认）/ 示例程序
/// （`examples\`）里是 `None` —— 它们不该提权动整机策略。
fn panel_exe() -> Option<PathBuf> {
    if crate::repository::in_test_binary() {
        return None;
    }
    let exe = std::env::current_exe().ok()?;
    let parent = exe
        .parent()?
        .file_name()?
        .to_string_lossy()
        .to_ascii_lowercase();
    (parent != "deps" && parent != "examples").then_some(exe)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lock_plan_follows_the_switch_the_allowlist_and_the_system() {
        assert_eq!(plan_lock(false, true, true, false), LockPlan::Skip);
        assert_eq!(
            plan_lock(true, false, true, false),
            LockPlan::Skip,
            "白名单为空不许上锁"
        );
        assert_eq!(
            plan_lock(true, true, false, false),
            LockPlan::Skip,
            "没有 CiTool"
        );
        assert_eq!(plan_lock(true, true, true, false), LockPlan::Deploy);
        assert_eq!(plan_lock(true, true, true, true), LockPlan::StopServiceOnly);
    }

    #[test]
    fn unknown_modes_are_refused_without_touching_anything() {
        assert!(apply("").is_err());
        assert!(apply("ON ").is_err());
    }

    #[test]
    fn tests_never_elevate() {
        // 单测进程（旧布局 target\…\deps\，Rust 1.100 起 target\…\build\<包>\<哈希>\out\）：不许提权、不许动整机策略
        assert!(panel_exe().is_none());
    }
}
