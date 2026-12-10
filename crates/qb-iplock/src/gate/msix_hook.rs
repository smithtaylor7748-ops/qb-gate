//! MSIX 版 Claude 桌面端的「执行锁」：门关着时登记启动拦截，开门时撤掉（2026-12-10）。
//!
//! # 为什么不是 ACL
//!
//! Squirrel 装法的执行锁是给 `claude.exe` 加一条 Deny。MSIX 版的程序在 `WindowsApps` 下，
//! 归 TrustedInstaller，面板改不了它的 ACL，门关着时从开始菜单照样打得开。
//! 补位用的是 Windows 给打包应用留的激活拦截（`qb_platform::package_debug`，不要管理员）：
//!
//! * [`lock`]（跟着 `lock_all`）：给包登记「调试器」= 面板自己（`qb-gate.exe --msix-desktop-hook`）；
//! * [`unlock`]（跟着 `unlock_all`，即门验过 IP、开了）：撤掉；
//! * 门关着时有人从开始菜单 / 任务栏 / 快捷方式 / `claude://` 链接 / 开机自启打开桌面端，系统把挂起的
//!   新进程交给 [`on_activation`]：是 Claude 主程序就结束它，弹框问要不要打开 QB Gate（从面板起会先核 IP）。
//!
//! # 拦不住的
//!
//! * 经应用执行别名（终端里敲 `claude-desktop`）、直接起包里的 `app\Claude.exe`：不走系统激活，
//!   不被挂起（实测）。给别名加 Deny 试过，做不干净（见仓库 `CLAUDE.md`），这两条路照旧由看门狗巡检收。
//! * 官方更新换了包全名之后，下一次上锁之前新版本没登记（拦截按包全名登记）。
//!
//! # 被叫起时**不看磁盘上的租约**
//!
//! 面板退出时会重锁（登记拦截），而 `lease.json` 故意留着给下次启动恢复用 —— 按它放行，
//! 等于面板一退出门就敞开。被叫起来本身就说明门是关着的（开门时已经撤掉了）；
//! 开门那一瞬间撞上的一次被拦下，再点一次就好。

use std::path::Path;

/// 系统起「调试器」时给的第一个参数（后面追加 ` -p <pid> -tid <tid>`）。
pub const HOOK_ARG: &str = "--msix-desktop-hook";
/// 卸载 QB Gate 之前撤掉拦截（安装包的 `NSIS_HOOK_PREUNINSTALL` 调）。
pub const UNHOOK_ARG: &str = "--msix-desktop-unhook";

/// 上锁时登记。返回给人看（记日志）的一句；没装 MSIX 版、白名单为空、不是面板本体在调时是 `None`。
pub fn lock() -> Option<String> {
    let m = crate::install::claude_msix::cached()?;
    // 硬约束 4「白名单为空时不许上锁」：没配白名单的人从开始菜单也得打得开桌面端。
    if !super::allowlist::read().is_ok_and(|l| !l.is_empty()) {
        return None;
    }
    let cmd = debugger_command()?;
    if m.full_name.is_empty() {
        return Some(
            "MSIX 版桌面端读不到包全名，没登记启动拦截（门外起的桌面端只能靠看门狗巡检收）".into(),
        );
    }
    Some(match crate::package_debug::enable(&m.full_name, &cmd) {
        Ok(()) => format!("已登记 MSIX 版桌面端 {} 的启动拦截", m.version),
        Err(e) => format!("{e}（门外起的桌面端只能靠看门狗巡检收）"),
    })
}

/// 开门时撤掉。只在出错时返回一句。
pub fn unlock() -> Option<String> {
    let m = crate::install::claude_msix::cached()?;
    if m.full_name.is_empty() {
        return None;
    }
    crate::package_debug::disable(&m.full_name)
        .err()
        .map(|e| e.to_string())
}

/// 登记给系统的那条命令行：`"<面板>" --msix-desktop-hook`。
///
/// 单测（[`crate::repository::in_test_binary`]，新旧两种目录布局都认）/ 示例程序（`examples\`）里不登记 ——
/// 系统以后会把真实的桌面端启动交给它。
fn debugger_command() -> Option<String> {
    if crate::repository::in_test_binary() {
        return None;
    }
    let exe = std::env::current_exe().ok()?;
    let parent = exe
        .parent()?
        .file_name()?
        .to_string_lossy()
        .to_ascii_lowercase();
    if parent == "deps" || parent == "examples" {
        return None;
    }
    command_line(&exe)
}

/// 路径加引号（可能有空格）；Windows 路径里不会有双引号，真有就不登记。
pub fn command_line(exe: &Path) -> Option<String> {
    let s = exe.to_str()?;
    (!s.contains('"')).then(|| format!("\"{s}\" {HOOK_ARG}"))
}

/// 系统追加的参数：` -p <进程号> -tid <线程号>`。
pub fn parse_activation(args: &[String]) -> Option<(u32, u32)> {
    let (mut pid, mut tid) = (None, None);
    let mut it = args.iter();
    while let Some(a) = it.next() {
        match a.to_ascii_lowercase().as_str() {
            "-p" => pid = it.next().and_then(|v| v.trim().parse().ok()),
            "-tid" => tid = it.next().and_then(|v| v.trim().parse().ok()),
            _ => {}
        }
    }
    Some((pid?, tid?))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Verdict {
    /// 结束它。
    Block,
    /// 恢复线程，照常跑。
    Allow,
}

/// 拦不拦。只有这个包的激活才会走到这里：主程序 `claude.exe` 拦；包里别的小工具
/// （ssh 助手、建数据目录的那几个）放行；读不出是谁按主程序算 —— 宁可拦错一次。
pub fn verdict(image: Option<&Path>) -> Verdict {
    match image.and_then(|p| p.file_name()).and_then(|n| n.to_str()) {
        Some(n) if !n.eq_ignore_ascii_case("claude.exe") => Verdict::Allow,
        _ => Verdict::Block,
    }
}

/// 被系统叫起来时（`qb-gate.exe --msix-desktop-hook -p … -tid …`）。返回进程退出码。
pub fn on_activation(args: &[String]) -> i32 {
    let Some((pid, tid)) = parse_activation(args) else {
        return 2;
    };
    let image = crate::package_debug::image_path(pid);
    match verdict(image.as_deref()) {
        Verdict::Allow => {
            let _ = crate::package_debug::resume_thread(tid);
            0
        }
        Verdict::Block => {
            match crate::package_debug::terminate(pid) {
                Ok(()) => crate::audit::write(&format!(
                    "门关着：拦下了一次从开始菜单 / 快捷方式打开的 Claude 桌面端（进程 {pid}）"
                )),
                // 结束不掉的话它仍是挂起的，一行代码都没跑；照实记下。
                Err(e) => crate::audit::write(&format!(
                    "门关着：从开始菜单打开的 Claude 桌面端没能结束（仍挂起）：{e}"
                )),
            }
            notify();
            0
        }
    }
}

/// 卸载 QB Gate 之前（`--msix-desktop-unhook`）：撤掉拦截，不然面板没了、开始菜单再也打不开桌面端。
pub fn unhook_for_uninstall() -> i32 {
    if let Ok(Some(m)) = crate::install::claude_msix::find() {
        if !m.full_name.is_empty() {
            let _ = crate::package_debug::disable(&m.full_name);
        }
    }
    0
}

#[cfg(windows)]
fn notify() {
    use windows::core::HSTRING;
    use windows::Win32::UI::WindowsAndMessaging::{
        MessageBoxW, IDYES, MB_ICONINFORMATION, MB_SETFOREGROUND, MB_TOPMOST, MB_YESNO,
    };
    let text = HSTRING::from(
        "QB Gate 的 IP 锁关着门，Claude 桌面端没有打开。\n\n要用请在 QB Gate 里点「启动」，会先核对出口 IP。\n\n现在打开 QB Gate 吗？",
    );
    let answer = unsafe {
        MessageBoxW(
            None,
            &text,
            &HSTRING::from("QB Gate"),
            MB_YESNO | MB_ICONINFORMATION | MB_TOPMOST | MB_SETFOREGROUND,
        )
    };
    if answer == IDYES {
        // 不带参数再起一次面板：开着就由单实例插件把窗口叫出来，没开就正常启动。
        if let Ok(exe) = std::env::current_exe() {
            let _ = std::process::Command::new(exe).spawn();
        }
    }
}

#[cfg(not(windows))]
fn notify() {}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn args(s: &str) -> Vec<String> {
        s.split_whitespace().map(String::from).collect()
    }

    /// 系统追加的就是这个形状（本机实测：`-p 31772 -tid 19324`）。
    #[test]
    fn the_appended_pid_and_tid_are_read() {
        assert_eq!(
            parse_activation(&args("-p 31772 -tid 19324")),
            Some((31772, 19324))
        );
        assert_eq!(parse_activation(&args("-tid 7 -p 9")), Some((9, 7)));
        assert_eq!(parse_activation(&args("-p 9")), None);
        assert_eq!(parse_activation(&args("-p x -tid 7")), None);
        assert_eq!(parse_activation(&[]), None);
    }

    /// 主程序拦，包里别的小工具放行，读不出是谁按主程序算。
    #[test]
    fn only_the_main_app_is_blocked() {
        let main = PathBuf::from(
            r"C:\Program Files\WindowsApps\Claude_18.57950.2.0_x64__pzs8sxrjxfjjc\app\Claude.exe",
        );
        let helper = PathBuf::from(
            r"D:\WindowsApps\Claude_18.57950.2.0_x64__pzs8sxrjxfjjc\app\resources\claude-ssh-askpass.exe",
        );
        assert_eq!(verdict(Some(&main)), Verdict::Block);
        assert_eq!(verdict(Some(&helper)), Verdict::Allow);
        assert_eq!(verdict(None), Verdict::Block);
    }

    /// 带空格的路径加引号；路径里有双引号（不可能，但别拼坏命令行）就不登记。
    #[test]
    fn the_debugger_command_quotes_the_panel_path() {
        assert_eq!(
            command_line(Path::new(r"C:\Program Files\QB Gate\qb-gate.exe")).as_deref(),
            Some(r#""C:\Program Files\QB Gate\qb-gate.exe" --msix-desktop-hook"#)
        );
        assert_eq!(command_line(Path::new("C:\\a\"b\\qb-gate.exe")), None);
    }

    /// 单测进程（新旧两种目录布局）不许给包登记调试器 —— 登记了，系统会把真实的桌面端启动交给测试程序。
    #[test]
    fn tests_never_register_the_hook() {
        assert!(debugger_command().is_none());
    }
}
