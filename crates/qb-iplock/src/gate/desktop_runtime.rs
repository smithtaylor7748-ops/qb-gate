//! Squirrel 装法桌面端真正运行的程序 `AnthropicClaude\app-<版本>\claude.exe` 的执行锁（0.25.23）。
//!
//! 0.25.22 之前它永远不锁：桌面端开着时给它加 Deny，Electron 拿同一个 exe 起子进程（新窗口、渲染进程），
//! 一加就崩。门关着时翻进 `app-*` 直接双击、或者跑 `Update.exe --processStart claude.exe`，就绕开了
//! 启动门禁，只能等看门狗巡检收。现在：
//!
//! * **只在桌面端没开着时锁**：`lock_all` 里先看一眼（[`lock`]），开着就这一次先不锁；
//! * 看门狗每一轮补（[`follow_stub`]）：存根锁着（门关着）、桌面端没开着、还有没锁上的 → 锁上；
//! * 开门（`unlock_all`）一律解，所以面板起桌面端之前它已经解开了；中转起桌面端（不归 IP 锁）之前
//!   单独解它要起的那一份；
//! * 每次都按位置表重新扫（[`paths`]）：Squirrel 每次更新都新建 `app-<新版本>`，新文件不带 Deny。
//!
//! `Update.exe` 不锁：它是更新程序本身，官方安装包和面板接管的升级都要跑它。`app-*` 锁上之后
//! `Update.exe --processStart claude.exe` 照样起不来（2026-12-10 用替身实测：Squirrel 自己的日志里是
//! `Process.Start` 抛的异常，什么都没起来）。
//!
//! 「开着吗」认得宽（[`busy`]）：快照拿不到、有 `claude.exe` 读不出路径（以管理员身份跑的）都按开着算 ——
//! 锁错了，在跑的桌面端当场崩；不锁，只是多等一轮看门狗。
//!
//! 已知的口子：面板没开着时没有看门狗，桌面端关掉之后不会补锁，要等下一次 `lock_all`（面板启动时就有一次）。

// 锁 / 解只在 Windows 上有；别的系统上这几个帮手没人用。
#![cfg_attr(not(windows), allow(dead_code))]

use std::path::{Path, PathBuf};

/// 这一刻要锁的 `app-*\claude.exe`（新到旧）。没装 Squirrel 版（没装、或者是 MSIX 版）就是空的。
pub fn paths() -> Vec<PathBuf> {
    crate::install::inventory::Roots::current()
        .local
        .as_deref()
        .map(crate::install::inventory::desktop_runtime_exes)
        .unwrap_or_default()
}

/// 存根 `%LOCALAPPDATA%\AnthropicClaude\claude.exe`：它锁着就是门关着（[`follow_stub`] 跟着它走）。
fn stub() -> Option<PathBuf> {
    crate::install::inventory::Roots::current()
        .local
        .map(|l| l.join("AnthropicClaude").join("claude.exe"))
        .filter(|p| p.is_file())
}

/// 桌面端算不算开着。**纯函数**：读不出路径的 `claude.exe` 也算开着（见文件头）。
pub fn busy(procs: &[(u32, Option<String>)], local: Option<&Path>) -> bool {
    procs.iter().any(|(_, path)| match path {
        None => true,
        Some(p) => crate::install::inventory::is_desktop_process_path(Path::new(p), local),
    })
}

/// 桌面端没开着就是 `Ok`；开着、或者看不清，返回给人看的原因。
fn idle() -> std::result::Result<(), String> {
    let procs = qb_platform::process::images_named("claude.exe")
        .map_err(|e| format!("查桌面端开没开着失败（{e}），这次先不锁"))?;
    let local = crate::install::inventory::Roots::current().local;
    if busy(&procs, local.as_deref()) {
        Err("桌面端开着，等它关了再锁".into())
    } else {
        Ok(())
    }
}

/// [`lock`] 做了什么。
#[derive(Debug, Default)]
pub struct LockReport {
    pub locked: usize,
    /// 有要锁的、但这次没锁（桌面端开着 / 看不清）的原因。
    pub skipped: Option<String>,
    pub failed: Vec<(PathBuf, crate::error::GateError)>,
}

/// 上锁（`lock_all` 调）：桌面端没开着才锁。
#[cfg(windows)]
pub fn lock(sid: &crate::acl::SidBuf) -> LockReport {
    let targets = paths();
    if targets.is_empty() {
        return LockReport::default();
    }
    if let Err(why) = idle() {
        return LockReport {
            skipped: Some(why),
            ..Default::default()
        };
    }
    let mut report = LockReport::default();
    for p in targets {
        match crate::acl::lock(&p, sid) {
            Ok(()) => report.locked += 1,
            Err(e) => report.failed.push((p, e)),
        }
    }
    report
}

/// 解锁（`unlock_all` 调）：一律解，不看桌面端开没开着。返回（解了几个, 失败的）。
#[cfg(windows)]
pub fn unlock(sid: &crate::acl::SidBuf) -> (usize, Vec<String>) {
    let mut n = 0;
    let mut errors = Vec::new();
    for p in paths() {
        match crate::acl::unlock(&p, sid) {
            Ok(()) => n += 1,
            Err(e) => errors.push(format!("{}：{e}", p.display())),
        }
    }
    (n, errors)
}

/// 看门狗每一轮调：存根锁着（门关着）、桌面端没开着、还有没锁上的 → 锁上。
///
/// 返回给人看的一句，真锁上了才有。调用方要拿着 `operations::exclusive()` 调 —— 不然可能跟「开门、起桌面端」
/// 撞在一起：这边刚看完存根锁着，那边开了门、起了桌面端，这边再锁上，桌面端就崩了。
#[cfg(windows)]
pub fn follow_stub() -> Option<String> {
    let stub = stub()?;
    if !crate::acl::locked(&stub).unwrap_or(false) {
        return None;
    }
    let open: Vec<PathBuf> = paths()
        .into_iter()
        .filter(|p| !crate::acl::locked(p).unwrap_or(true))
        .collect();
    if open.is_empty() || idle().is_err() {
        return None;
    }
    let sid = crate::acl::current_user_sid().ok()?;
    let mut done = Vec::new();
    let mut failed = Vec::new();
    for p in open {
        match crate::acl::lock(&p, &sid) {
            Ok(()) => done.push(short(&p)),
            Err(e) => failed.push(format!("{}：{e}", short(&p))),
        }
    }
    let mut note = String::new();
    if !done.is_empty() {
        note = format!("门关着、桌面端也关了：锁上 {}", done.join("、"));
    }
    if !failed.is_empty() {
        if !note.is_empty() {
            note.push('；');
        }
        note.push_str(&format!("桌面端程序没锁上：{}", failed.join("；")));
    }
    Some(note)
}

/// `app-<版本>\claude.exe`（日志里不写整条路径）。
fn short(p: &Path) -> String {
    let dir = p
        .parent()
        .and_then(Path::file_name)
        .map(|n| n.to_string_lossy().to_string())
        .unwrap_or_default();
    format!(r"{dir}\claude.exe")
}

#[cfg(not(windows))]
pub fn follow_stub() -> Option<String> {
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_claude_exe_whose_path_cannot_be_read_counts_as_the_desktop() {
        let local = Path::new(r"C:\Users\test\AppData\Local");
        assert!(!busy(&[], Some(local)));
        // Claude Code 的 claude.exe 不是桌面端
        let cli = (1, Some(r"C:\Users\test\.local\bin\claude.exe".to_string()));
        assert!(!busy(std::slice::from_ref(&cli), Some(local)));
        // 存根起的 app-* 是
        let app = (
            2,
            Some(r"C:\Users\test\AppData\Local\AnthropicClaude\app-1.2.3\claude.exe".to_string()),
        );
        assert!(busy(&[cli.clone(), app], Some(local)));
        // 读不出路径（以管理员身份跑的）：宁可当它开着，也不在它脚下加锁
        assert!(busy(&[cli, (3, None)], Some(local)));
    }

    #[test]
    fn the_log_names_only_the_version_folder() {
        assert_eq!(
            short(Path::new(
                r"C:\Users\test\AppData\Local\AnthropicClaude\app-18.57950.2\claude.exe"
            )),
            r"app-18.57950.2\claude.exe"
        );
    }
}
