//! 系统级执行锁：用 Windows「应用控制」（App Control for Business，内核代码完整性）拒绝一切
//! Anthropic 签名的程序（2026-12-10）。
//!
//! # 为什么有这个文件
//!
//! 文件级执行锁（[`crate::acl`] 给 exe 加 Deny）有三处够不着：
//! * MSIX 版桌面端的程序在 `WindowsApps` 下、归 TrustedInstaller，改不了 ACL；
//! * MSIX 包带一个开机自启、以 SYSTEM 运行的服务（`CoworkVMService` / `cowork-svc.exe`）；
//! * Squirrel 版真正的程序 `app-<版本>\claude.exe` 一加 Deny，桌面端开新窗口就崩。
//!
//! 应用控制在内核里按签名拦，三处一起覆盖：本机实测（Windows 11，MSIX 版 18.57950.2）规则生效时
//! `~\.local\bin\claude.exe` 被拒（「An Application Control policy has blocked this file」），
//! services.exe 以 SYSTEM 身份起那个服务也被拒（`StartService FAILED 4551`），撤掉后两者当场恢复。
//!
//! # 规则（`assets/app-control/anthropic-deny.xml`）
//!
//! Windows 自带的示例策略 `AllowAll.xml`（内核、用户态都放行一切）加**一条用户态的拒绝**：
//! 根证书 DigiCert Trusted Root G4 之下、发布者「Anthropic, PBC」。桌面端两种装法、那个服务、
//! Claude Code 原生 exe、官方安装包都是这一条证书链（本机逐个核过）。驱动一个不碰。
//! 选项沿用模板：不签名策略、免重启更新、**关闭脚本强制**（不关的话 PowerShell 会进受限语言模式，
//! 面板自己大量用 PowerShell）。`.cip` 是它编出来的二进制，重编见 `scripts/app-control/build-policy.ps1`。
//!
//! # 免重启
//!
//! 部署 `CiTool --update-policy`、撤掉 `CiTool --remove-policy`，本机实测都当场生效。
//! 没有 `CiTool.exe` 的系统（Windows 10、Windows 11 22H2 之前）不支持，如实报，不退回别的做法。
//!
//! # 要管理员
//!
//! 部署、撤掉、改服务的启动方式都要。这一层只回答「怎么做」；面板平时普通权限运行，
//! 什么时候提权跑一趟由 `qb-iplock` 的 `gate::system_lock` 决定。

use crate::error::{GateError, Result};
use std::path::{Path, PathBuf};

/// 规则的 PolicyID（跟 `anthropic-deny.xml` 里的一致）。生效时它在
/// `%SystemRoot%\System32\CodeIntegrity\CiPolicies\Active\<这个>.cip`。
pub const POLICY_ID: &str = "{BD361580-D072-418E-BB8E-43224CED1140}";

/// MSIX 版桌面端随包装的那个服务。
pub const SERVICE: &str = "CoworkVMService";

const SERVICE_KEY: &str = r"SYSTEM\CurrentControlSet\Services\CoworkVMService";

/// 服务启动方式：自动 / 手动。
const START_AUTO: u32 = 2;
const START_MANUAL: u32 = 3;

#[cfg(windows)]
static POLICY: &[u8] = include_bytes!("../assets/app-control/anthropic-deny.cip");

fn system32() -> Option<PathBuf> {
    std::env::var_os("SystemRoot").map(|r| PathBuf::from(r).join("System32"))
}

/// `CiTool.exe`（Windows 11 22H2 起自带）。没有就是不支持。
pub fn citool() -> Option<PathBuf> {
    system32()
        .map(|s| s.join("CiTool.exe"))
        .filter(|p| p.is_file())
}

/// 这台系统能不能用系统级执行锁。
pub fn supported() -> bool {
    cfg!(windows) && citool().is_some()
}

/// 规则生效时它在哪（看它在不在不要管理员 —— `CiTool -lp` 要）。
pub fn active_policy_file() -> Option<PathBuf> {
    system32().map(|s| {
        s.join(r"CodeIntegrity\CiPolicies\Active")
            .join(format!("{POLICY_ID}.cip"))
    })
}

/// 规则现在生不生效。
pub fn is_active() -> bool {
    active_policy_file().is_some_and(|p| p.is_file())
}

fn unsupported() -> GateError {
    GateError::Other(
        "这台 Windows 没有 CiTool.exe（需要 Windows 11 22H2 及以上），用不了系统级执行锁".into(),
    )
}

/// 部署规则（要管理员）。已经生效时再部署一次也是成功（覆盖成同一份）。
#[cfg(windows)]
pub fn deploy() -> Result<()> {
    let tool = citool().ok_or_else(unsupported)?;
    let tmp = std::env::temp_dir().join(format!(
        "qb-gate-app-control-{}-{}.cip",
        std::process::id(),
        crate::config_io::id()
    ));
    std::fs::write(&tmp, POLICY)?;
    let out = run_citool(&tool, &["--update-policy", &tmp.to_string_lossy(), "-json"]);
    let _ = std::fs::remove_file(&tmp);
    parse_result(&out?, "上锁")?;
    if !is_active() {
        return Err(GateError::Other(
            "系统级执行锁上锁：CiTool 回了成功，可规则没出现在生效目录里".into(),
        ));
    }
    Ok(())
}

/// 撤掉规则（要管理员）。本来就没生效算成功。
#[cfg(windows)]
pub fn remove() -> Result<()> {
    if !is_active() {
        return Ok(());
    }
    let tool = citool().ok_or_else(unsupported)?;
    parse_result(
        &run_citool(&tool, &["--remove-policy", POLICY_ID, "-json"])?,
        "撤锁",
    )?;
    if is_active() {
        return Err(GateError::Other(
            "系统级执行锁撤锁：CiTool 回了成功，可规则还在生效目录里".into(),
        ));
    }
    Ok(())
}

#[cfg(windows)]
fn run_citool(tool: &Path, args: &[&str]) -> Result<String> {
    let out = crate::process::hidden_std(std::process::Command::new(tool))
        .args(args)
        .output()
        .map_err(|e| GateError::Other(format!("起 CiTool 失败：{e}")))?;
    let mut text = String::from_utf8_lossy(&out.stdout).into_owned();
    if !out.status.success() {
        text.push_str(&String::from_utf8_lossy(&out.stderr));
    }
    Ok(text)
}

/// 读 `CiTool … -json` 的输出：`{"OperationResult":0}`，0 是成功，别的数是 HRESULT。**纯函数**。
///
/// 前后可能夹着别的字（报错时），取第一个 `{` 到最后一个 `}`。
pub fn parse_result(stdout: &str, what: &str) -> Result<()> {
    let body = match (stdout.find('{'), stdout.rfind('}')) {
        (Some(a), Some(b)) if a < b => &stdout[a..=b],
        _ => {
            return Err(GateError::Other(format!(
                "系统级执行锁{what}：CiTool 没回 JSON：{}",
                stdout.trim()
            )))
        }
    };
    let v: serde_json::Value = serde_json::from_str(body).map_err(|_| {
        GateError::Other(format!(
            "系统级执行锁{what}：CiTool 回的不是 JSON：{}",
            stdout.trim()
        ))
    })?;
    match v.get("OperationResult").and_then(|r| r.as_i64()) {
        Some(0) => Ok(()),
        Some(code) => Err(GateError::Other(format!(
            "系统级执行锁{what}失败：CiTool 返回 0x{:08X}",
            code as u32
        ))),
        None => Err(GateError::Other(format!(
            "系统级执行锁{what}：CiTool 的回复里没有 OperationResult：{}",
            stdout.trim()
        ))),
    }
}

/// 取消那个服务的开机自启：自动 → 手动（要管理员）。手动时桌面端开着要用它照样能自己起
/// （服务 ACL 允许任何登录用户启动），只是不再开机就以 SYSTEM 跑起来。
///
/// 返回给人看的一句；本来就不是自动、没装这个服务时是 `None`。
#[cfg(windows)]
pub fn service_off_boot() -> Result<Option<String>> {
    match reg::read_dword(SERVICE_KEY, "Start")? {
        Some(START_AUTO) => {
            reg::write_dword(SERVICE_KEY, "Start", START_MANUAL)?;
            Ok(Some(format!(
                "已取消桌面端服务 {SERVICE} 的开机自启（改成手动，下次开机起效）"
            )))
        }
        _ => Ok(None),
    }
}

/// 停掉那个服务。服务 ACL 允许任何登录用户停，不要管理员。没装、本来就停着都算成功。
#[cfg(windows)]
pub fn stop_service() {
    let _ = crate::process::hidden_std(std::process::Command::new(
        system32()
            .map(|s| s.join("sc.exe"))
            .unwrap_or_else(|| PathBuf::from("sc.exe")),
    ))
    .args(["stop", SERVICE])
    .output();
}

/// 当前进程是不是带着管理员令牌（已提权）。
#[cfg(windows)]
pub fn is_elevated() -> bool {
    use windows::Win32::Foundation::{CloseHandle, HANDLE};
    use windows::Win32::Security::{
        GetTokenInformation, TokenElevation, TOKEN_ELEVATION, TOKEN_QUERY,
    };
    use windows::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};
    let mut token = HANDLE::default();
    // SAFETY: 伪句柄 GetCurrentProcess 不用关；token 只在成功时写入，用完关掉。
    if unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) }.is_err() {
        return false;
    }
    let mut e = TOKEN_ELEVATION::default();
    let mut len = 0u32;
    // SAFETY: 缓冲区是一个 TOKEN_ELEVATION，大小如实给出。
    let ok = unsafe {
        GetTokenInformation(
            token,
            TokenElevation,
            Some(&mut e as *mut TOKEN_ELEVATION as *mut _),
            std::mem::size_of::<TOKEN_ELEVATION>() as u32,
            &mut len,
        )
    }
    .is_ok();
    unsafe {
        let _ = CloseHandle(token);
    }
    ok && e.TokenIsElevated != 0
}

/// 以管理员身份起 `exe params`（不显示窗口），等它结束，返回退出码。
///
/// 使用者的电脑会弹 UAC（系统设置成管理员不提示的除外）；拒了、超时都是 `Err`。
#[cfg(windows)]
pub fn run_elevated(exe: &Path, params: &str, timeout: std::time::Duration) -> Result<u32> {
    use windows::core::PCWSTR;
    use windows::Win32::Foundation::{CloseHandle, WAIT_OBJECT_0};
    use windows::Win32::System::Threading::{GetExitCodeProcess, WaitForSingleObject};
    use windows::Win32::UI::Shell::{
        ShellExecuteExW, SEE_MASK_NOCLOSEPROCESS, SEE_MASK_NO_CONSOLE, SHELLEXECUTEINFOW,
    };
    use windows::Win32::UI::WindowsAndMessaging::SW_HIDE;
    let verb = wide("runas");
    let file = wide(&exe.to_string_lossy());
    let args = wide(params);
    let mut info = SHELLEXECUTEINFOW {
        cbSize: std::mem::size_of::<SHELLEXECUTEINFOW>() as u32,
        fMask: SEE_MASK_NOCLOSEPROCESS | SEE_MASK_NO_CONSOLE,
        lpVerb: PCWSTR(verb.as_ptr()),
        lpFile: PCWSTR(file.as_ptr()),
        lpParameters: PCWSTR(args.as_ptr()),
        nShow: SW_HIDE.0,
        ..Default::default()
    };
    // SAFETY: 结构体里的字符串都以 NUL 结尾、活到调用结束；hProcess 成功时由我们关。
    unsafe { ShellExecuteExW(&mut info) }
        .map_err(|e| GateError::Other(format!("提权运行没成（管理员授权被取消或被拦）：{e}")))?;
    let process = info.hProcess;
    if process.is_invalid() {
        return Err(GateError::Other("提权运行没拿到进程句柄".into()));
    }
    let ms = timeout.as_millis().min(u32::MAX as u128) as u32;
    // SAFETY: process 是上面拿到的有效句柄，下面只关一次。
    let waited = unsafe { WaitForSingleObject(process, ms) };
    let mut code = 1u32;
    let got = unsafe { GetExitCodeProcess(process, &mut code) }.is_ok();
    unsafe {
        let _ = CloseHandle(process);
    }
    if waited != WAIT_OBJECT_0 {
        return Err(GateError::Other(format!(
            "提权运行超过 {} 秒没结束",
            timeout.as_secs()
        )));
    }
    if !got {
        return Err(GateError::Other("读不到提权进程的退出码".into()));
    }
    Ok(code)
}

#[cfg(windows)]
fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

#[cfg(windows)]
mod reg {
    use super::wide;
    use crate::error::{GateError, Result};
    use windows::core::PCWSTR;
    use windows::Win32::Foundation::{ERROR_FILE_NOT_FOUND, ERROR_SUCCESS};
    use windows::Win32::System::Registry::{
        RegGetValueW, RegSetKeyValueW, HKEY_LOCAL_MACHINE, REG_DWORD, RRF_RT_REG_DWORD,
    };

    pub fn read_dword(key: &str, name: &str) -> Result<Option<u32>> {
        let (k, n) = (wide(key), wide(name));
        let mut data = 0u32;
        let mut size = std::mem::size_of::<u32>() as u32;
        // SAFETY: 两个字符串以 NUL 结尾；缓冲区是一个 u32，大小如实给出。
        let rc = unsafe {
            RegGetValueW(
                HKEY_LOCAL_MACHINE,
                PCWSTR(k.as_ptr()),
                PCWSTR(n.as_ptr()),
                RRF_RT_REG_DWORD,
                None,
                Some(&mut data as *mut u32 as *mut _),
                Some(&mut size),
            )
        };
        if rc == ERROR_FILE_NOT_FOUND {
            return Ok(None);
        }
        if rc != ERROR_SUCCESS {
            return Err(GateError::WinApi {
                api: "RegGetValueW",
                code: rc.0,
            });
        }
        Ok(Some(data))
    }

    pub fn write_dword(key: &str, name: &str, value: u32) -> Result<()> {
        let (k, n) = (wide(key), wide(name));
        // SAFETY: 两个字符串以 NUL 结尾；数据是一个 u32，大小如实给出。
        let rc = unsafe {
            RegSetKeyValueW(
                HKEY_LOCAL_MACHINE,
                PCWSTR(k.as_ptr()),
                PCWSTR(n.as_ptr()),
                REG_DWORD.0,
                Some(&value as *const u32 as *const _),
                std::mem::size_of::<u32>() as u32,
            )
        };
        if rc != ERROR_SUCCESS {
            return Err(GateError::WinApi {
                api: "RegSetKeyValueW",
                code: rc.0,
            });
        }
        Ok(())
    }
}

#[cfg(not(windows))]
pub fn deploy() -> Result<()> {
    Err(unsupported())
}
#[cfg(not(windows))]
pub fn remove() -> Result<()> {
    Ok(())
}
#[cfg(not(windows))]
pub fn service_off_boot() -> Result<Option<String>> {
    Ok(None)
}
#[cfg(not(windows))]
pub fn stop_service() {}
#[cfg(not(windows))]
pub fn is_elevated() -> bool {
    false
}
#[cfg(not(windows))]
pub fn run_elevated(_exe: &Path, _params: &str, _timeout: std::time::Duration) -> Result<u32> {
    Err(unsupported())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn citool_success_and_failure_are_read_from_the_json() {
        assert!(parse_result("{\"OperationResult\":0}\r\n", "上锁").is_ok());
        let e = parse_result("{\"OperationResult\":-2147024894}", "撤锁")
            .unwrap_err()
            .to_string();
        assert!(e.contains("0x80070002"), "{e}");
        assert!(parse_result("Access is denied.", "上锁").is_err());
        assert!(parse_result("{\"Other\":1}", "上锁").is_err());
        // 前后夹着别的字也认
        assert!(parse_result("note\n{\"OperationResult\":0}\nmore", "上锁").is_ok());
    }

    #[test]
    fn the_embedded_policy_matches_its_source() {
        let xml = include_str!("../assets/app-control/anthropic-deny.xml");
        assert!(xml.contains(&format!("<PolicyID>{POLICY_ID}</PolicyID>")));
        // 只拒用户态（场景 12）里的 Anthropic，驱动（场景 131）一个不拒
        assert!(xml.contains("Anthropic, PBC"));
        assert_eq!(xml.matches("<DeniedSigner ").count(), 1);
        assert!(xml.contains("Disabled:Script Enforcement"));
        assert!(xml.contains("Enabled:Update Policy No Reboot"));
        assert!(!xml.contains("Enabled:Audit Mode"));
        let s131 = xml.find("<SigningScenario Value=\"131\"").unwrap();
        let s12 = xml.find("<SigningScenario Value=\"12\"").unwrap();
        let kernel = if s131 < s12 {
            &xml[s131..s12]
        } else {
            &xml[s131..]
        };
        assert!(!kernel.contains("DeniedSigner"));
        #[cfg(windows)]
        assert!(!POLICY.is_empty());
    }

    #[test]
    fn the_active_file_is_named_after_the_policy_id() {
        if let Some(p) = active_policy_file() {
            assert!(p.ends_with(format!("{POLICY_ID}.cip")));
            assert!(p.to_string_lossy().contains("CiPolicies"));
        }
    }
}
