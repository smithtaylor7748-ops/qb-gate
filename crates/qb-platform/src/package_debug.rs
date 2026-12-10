//! MSIX 包的「激活拦截」：Windows 的包调试设置（`IPackageDebugSettings`，PLMDebug 用的同一个接口）。
//!
//! # 为什么有这个文件（2026-12-10）
//!
//! MSIX 版 Claude 桌面端的程序在 `WindowsApps` 下，归 TrustedInstaller，面板改不了它的 ACL ——
//! 原来那把「执行锁」（给 `claude.exe` 加 Deny）加不上。这个接口是 Windows 给打包应用留的、
//! **不要管理员**的口子：给一个包登记一条「调试器」命令行之后，这个包每一次**经系统激活**
//! （开始菜单、任务栏、桌面快捷方式、协议链接、开机自启）起进程时，系统先把新进程挂起，
//! 再起这条命令行、末尾追加 ` -p <进程号> -tid <线程号>`，由它决定放行（恢复线程）还是结束。
//! 设置存在当前用户名下，重启后还在，撤掉才失效。
//!
//! 本机实测（MSIX 版 18.57950.2.0）：开始菜单式激活被挂住、3 秒后内存一字未变、结束成功；
//! **经应用执行别名起的进程不被挂住**（调试器会被叫，进程照跑）—— 那条路仍归看门狗巡检兜底。
//!
//! 这里只放系统调用；什么时候登记、拦下之后做什么在 `qb-iplock` 的 `gate::msix_hook`。

use crate::error::{GateError, Result};
use std::path::PathBuf;

/// 给包登记激活拦截。`command_line` 由系统原样执行，末尾追加 ` -p <pid> -tid <tid>`。
#[cfg(windows)]
pub fn enable(package_full_name: &str, command_line: &str) -> Result<()> {
    imp::with_settings(|s| unsafe {
        s.EnableDebugging(
            &windows::core::HSTRING::from(package_full_name),
            &windows::core::HSTRING::from(command_line),
            windows::core::PCWSTR::null(),
        )
    })
    .map_err(|e| GateError::Other(format!("登记启动拦截失败（{package_full_name}）：{e}")))
}

/// 撤掉包的激活拦截。本来就没有登记也算成功。
#[cfg(windows)]
pub fn disable(package_full_name: &str) -> Result<()> {
    imp::with_settings(|s| unsafe {
        s.DisableDebugging(&windows::core::HSTRING::from(package_full_name))
    })
    .map_err(|e| GateError::Other(format!("撤掉启动拦截失败（{package_full_name}）：{e}")))
}

/// 放行：恢复被挂起的那条线程。
#[cfg(windows)]
pub fn resume_thread(tid: u32) -> Result<()> {
    use windows::Win32::Foundation::CloseHandle;
    use windows::Win32::System::Threading::{OpenThread, ResumeThread, THREAD_SUSPEND_RESUME};
    let h = unsafe { OpenThread(THREAD_SUSPEND_RESUME, false, tid) }
        .map_err(|e| GateError::Other(format!("打不开线程 {tid}：{e}")))?;
    let r = unsafe { ResumeThread(h) };
    unsafe {
        let _ = CloseHandle(h);
    }
    if r == u32::MAX {
        return Err(GateError::Other(format!("恢复线程 {tid} 失败")));
    }
    Ok(())
}

/// 拦下：结束被挂起的那个进程。
#[cfg(windows)]
pub fn terminate(pid: u32) -> Result<()> {
    use windows::Win32::Foundation::CloseHandle;
    use windows::Win32::System::Threading::{OpenProcess, TerminateProcess, PROCESS_TERMINATE};
    let h = unsafe { OpenProcess(PROCESS_TERMINATE, false, pid) }
        .map_err(|e| GateError::Other(format!("打不开进程 {pid}：{e}")))?;
    let r = unsafe { TerminateProcess(h, 1) };
    unsafe {
        let _ = CloseHandle(h);
    }
    r.map_err(|e| GateError::Other(format!("结束进程 {pid} 失败：{e}")))
}

/// 进程的映像路径。挂起中的进程也读得出（读的是内核里的映像名，不靠它的 PEB）。
#[cfg(windows)]
pub fn image_path(pid: u32) -> Option<PathBuf> {
    use windows::core::PWSTR;
    use windows::Win32::Foundation::CloseHandle;
    use windows::Win32::System::Threading::{
        OpenProcess, QueryFullProcessImageNameW, PROCESS_NAME_WIN32,
        PROCESS_QUERY_LIMITED_INFORMATION,
    };
    let h = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) }.ok()?;
    let mut buf = vec![0u16; 32768];
    let mut size = buf.len() as u32;
    let ok = unsafe {
        QueryFullProcessImageNameW(h, PROCESS_NAME_WIN32, PWSTR(buf.as_mut_ptr()), &mut size)
    }
    .is_ok();
    unsafe {
        let _ = CloseHandle(h);
    }
    ok.then(|| PathBuf::from(String::from_utf16_lossy(&buf[..size as usize])))
}

#[cfg(windows)]
mod imp {
    use windows::Win32::System::Com::{
        CoCreateInstance, CoInitializeEx, CoUninitialize, CLSCTX_ALL, COINIT_MULTITHREADED,
    };
    use windows::Win32::UI::Shell::{IPackageDebugSettings, PackageDebugSettings};

    /// 这条线程上 COM 是不是我们初始化的；是才由我们收尾。
    /// 已经被别人初始化成单线程套间（界面线程）时 `CoInitializeEx` 报 `RPC_E_CHANGED_MODE`，
    /// COM 照样能用，只是不归我们收。
    struct Com(bool);
    impl Drop for Com {
        fn drop(&mut self) {
            if self.0 {
                unsafe { CoUninitialize() };
            }
        }
    }

    pub(super) fn with_settings(
        f: impl FnOnce(&IPackageDebugSettings) -> windows::core::Result<()>,
    ) -> windows::core::Result<()> {
        let _com = Com(unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) }.is_ok());
        let s: IPackageDebugSettings =
            unsafe { CoCreateInstance(&PackageDebugSettings, None, CLSCTX_ALL) }?;
        f(&s)
    }
}

#[cfg(not(windows))]
pub fn enable(_package_full_name: &str, _command_line: &str) -> Result<()> {
    Err(GateError::Other("只在 Windows 上可用".into()))
}
#[cfg(not(windows))]
pub fn disable(_package_full_name: &str) -> Result<()> {
    Ok(())
}
#[cfg(not(windows))]
pub fn resume_thread(_tid: u32) -> Result<()> {
    Ok(())
}
#[cfg(not(windows))]
pub fn terminate(_pid: u32) -> Result<()> {
    Ok(())
}
#[cfg(not(windows))]
pub fn image_path(_pid: u32) -> Option<PathBuf> {
    None
}
