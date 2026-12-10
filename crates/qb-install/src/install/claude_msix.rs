//! MSIX 版 Claude 桌面端装在哪、从哪个文件起（2026-12-10）。
//!
//! # 为什么有这个文件
//!
//! 2026-12-10 官方桌面端自己更新时把 Squirrel 装法（`%LOCALAPPDATA%\AnthropicClaude\claude.exe` 存根 +
//! `app-<版本>\`）整份换成了 MSIX 包（本机实测 `Claude_18.57950.2.0_x64__pzs8sxrjxfjjc`），原目录删光。
//! 面板只认存根，于是「启动 Claude 桌面端」直接报「找不到启动存根」。这不是本机才有的事 ——
//! 跟着官方更新走的每一台机器都会变成这样。
//!
//! # 怎么找
//!
//! `Get-AppxPackage`（文档化的入口，跟 [`super::codex_desktop`] 一个办法）按**发布者含 Anthropic、
//! 名字含 Claude、不是框架包**筛，再读它的清单：主程序是哪个 `Executable`、它声明了哪个应用执行别名。
//! **不写死包家族名、版本号、别名**，都从系统登记里读 —— 换版本、换别名、企业分发的同名包都跟得上。
//!
//! # 起哪个文件
//!
//! 有应用执行别名（本机是 `claude-desktop.exe`）就起别名：经别名 `CreateProcess` 起的进程带包身份
//! （跟开始菜单起的那份行为一致），而且继承面板给的环境变量与 Job（中转会话要
//! `CLAUDE_USER_DATA_DIR`）。别名先找包家族自己那个目录里的（`WindowsApps\<包家族名>\`，
//! 只属于这个包），再找顶层的（同名别名谁后装归谁）。使用者在「设置 → 应用执行别名」里
//! 把它关掉了，才直接起包目录里的主程序 —— 那样起的进程没有包身份，能用，但跟官方测过的不完全一样。
//!
//! # 锁不上
//!
//! `WindowsApps` 下的文件归 TrustedInstaller，面板改不了它的 ACL，执行锁加不到 MSIX 版身上。
//! 补位的是看门狗：桌面端开着就核出口 IP，不对就关（`qb-app` 的 `gate_ops::run_watchdog`）。
//!
//! PowerShell 输出在 Rust 里解析（[`parse`] 是纯函数，可单测）；脚本里不拼任何路径、没有双引号。

use crate::error::{GateError, Result};
use serde::Deserialize;
use std::path::{Path, PathBuf};

/// 找到的那一份 MSIX 版桌面端。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MsixDesktop {
    /// 包版本（`18.57950.2.0` 这种，跟 Squirrel 的 `1.x` 不是一套号）。
    pub version: String,
    /// 包的安装目录（`…\WindowsApps\<包全名>`）。
    pub install_dir: PathBuf,
    /// 主程序：安装目录 + 清单里的 `Executable`（本机是 `app\Claude.exe`）。
    pub exe: PathBuf,
    /// 应用执行别名；使用者关掉了就是 `None`。
    pub alias: Option<PathBuf>,
    /// 包全名（`Claude_<版本>_<架构>__<发布者哈希>`）。启动拦截按它登记（`qb-platform::package_debug`）；
    /// 包一更新它就变，所以每次上锁都现查。读不到是空串。
    pub full_name: String,
    /// 包家族名（`Claude_<发布者哈希>`），从系统登记里读，不写死。包的私有数据在
    /// `%LOCALAPPDATA%\Packages\<包家族名>` 下，见 [`container_roaming`]。读不到（不像一个目录名）就是空串。
    pub family: String,
}

impl MsixDesktop {
    /// 面板起它用哪个文件：有别名起别名，没有才起主程序。理由见文件头。
    pub fn launcher(&self) -> &Path {
        self.alias.as_deref().unwrap_or(&self.exe)
    }
}

#[derive(Debug, Deserialize)]
struct RawPackage {
    #[serde(default, rename = "Version")]
    version: String,
    #[serde(default, rename = "InstallLocation")]
    install_location: String,
    #[serde(default, rename = "Family")]
    family: String,
    #[serde(default, rename = "FullName")]
    full_name: String,
    #[serde(default, rename = "Apps")]
    apps: Vec<RawApp>,
}

#[derive(Debug, Deserialize)]
struct RawApp {
    #[serde(default, rename = "Id")]
    id: String,
    #[serde(default, rename = "Executable")]
    executable: String,
    #[serde(default, rename = "Aliases")]
    aliases: Vec<String>,
}

/// 读系统登记的那段脚本。**一个双引号都没有**（同 `killswitch` 的说明：整段作为 `-Command` 的参数传，
/// 双引号要过一轮命令行转义），也不拼任何路径。
const SCRIPT: &str = r#"
$ErrorActionPreference = 'Stop'
$rows = @(Get-AppxPackage -Name '*Claude*' | Where-Object { -not $_.IsFramework -and $_.Publisher -like '*Anthropic*' } | ForEach-Object {
  $p = $_
  $apps = @()
  try {
    $m = Get-AppxPackageManifest -Package $p.PackageFullName
    $apps = @($m.Package.Applications.Application | ForEach-Object {
      $a = $_
      $aliases = @($a.Extensions.Extension | Where-Object { $_.Category -eq 'windows.appExecutionAlias' } | ForEach-Object { $_.AppExecutionAlias.ExecutionAlias.Alias })
      [pscustomobject]@{ Id = [string]$a.Id; Executable = [string]$a.Executable; Aliases = $aliases }
    })
  } catch { }
  [pscustomobject]@{ Version = [string]$p.Version; InstallLocation = [string]$p.InstallLocation; Family = [string]$p.PackageFamilyName; FullName = [string]$p.PackageFullName; Apps = $apps }
})
ConvertTo-Json -InputObject $rows -Compress -Depth 5
"#;

/// 查本机的 MSIX 版桌面端。`Ok(None)` = 确实没装；**查询本身失败是 `Err`，不许降级成「没装」**（§7.17）。
#[cfg(windows)]
pub fn find() -> Result<Option<MsixDesktop>> {
    let out = crate::process::powershell_std(SCRIPT)
        .output()
        .map_err(|e| GateError::Other(format!("起 PowerShell 查 MSIX 包失败：{e}")))?;
    let stdout = String::from_utf8_lossy(&out.stdout);
    if stdout.trim().is_empty() {
        let err = String::from_utf8_lossy(&out.stderr).trim().to_string();
        return Err(GateError::Other(format!(
            "查 MSIX 包没拿到任何输出（PowerShell 退出码 {}）：{}",
            out.status.code().unwrap_or(-1),
            if err.is_empty() {
                "stderr 也是空的"
            } else {
                &err
            }
        )));
    }
    let local = dirs::data_local_dir();
    let found = parse(&stdout, local.as_deref(), &|p| {
        // 别名是 AppExecLink 重解析点，跟着它去 `metadata` 会失败 —— 只看它自己在不在。
        std::fs::symlink_metadata(p).is_ok()
    })?;
    // 别名没了还要起主程序，那主程序就得真的在（包坏了 / 只登记没落地时不在）。
    Ok(found.filter(|m| m.alias.is_some() || m.exe.is_file()))
}

#[cfg(not(windows))]
pub fn find() -> Result<Option<MsixDesktop>> {
    Ok(None)
}

/// 包的私有 `Roaming`：`<local>\Packages\<包家族名>\LocalCache\Roaming`（2026-12-10 实测）。
///
/// MSIX 版桌面端（以及它起的子进程）对 `%APPDATA%` 的写入走一层文件系统虚拟化：
/// * 真实 `%APPDATA%` 里**已经有**的真目录：原地读写，跟 Squirrel 版一样；
/// * 它**新建的顶层**文件夹（比如新机器上第一次跑时的 `Claude`、它自己的 `Claude-NativeHost`）落在这里，
///   外面的程序在 `%APPDATA%` 里看不到；
/// * 真实 `%APPDATA%` 里**外面建的目录联结点**：读、覆盖写都正常，可「新建文件」（`CREATE_NEW`，
///   Node 的 `open(…, 'wx')`）一律报「文件已存在」—— 桌面端存会话、存设置都是先建 `*.tmp` 再改名，
///   于是一条都存不下（本机 `main.log` 一天 502 条 `EEXIST`，新会话不进列表）；
/// * 放在**这里**的联结点（外面建的也一样）则一切正常。
///
/// 所以面板给 MSIX 版桌面端切资料目录时，联结点要建在这里，不能建在 `%APPDATA%\Claude`（`qb-accounts`）。
pub fn container_roaming(local: &Path, family: &str) -> Option<PathBuf> {
    is_plain_name(family).then(|| {
        local
            .join("Packages")
            .join(family)
            .join("LocalCache")
            .join("Roaming")
    })
}

/// [`find`] 的结果在进程里留五分钟（查不到也留，查询失败只留一分钟）。
///
/// 账户页、用量统计每分钟都要问一次「桌面端是不是 MSIX 版」，每次起一个 PowerShell 太重
/// （0.25.18 刚把每分钟的空转收掉）。装 / 卸 MSIX 版之后最多五分钟就跟上；
/// 面板自己装、卸、切账户之前用 [`forget`] 清掉，下一次就是新查的。
pub fn cached() -> Option<MsixDesktop> {
    use std::sync::Mutex;
    use std::time::{Duration, Instant};
    static CACHE: Mutex<Option<(Instant, Duration, Option<MsixDesktop>)>> = Mutex::new(None);
    let mut guard = CACHE.lock().unwrap_or_else(|e| e.into_inner());
    let stale = FORGET.load(std::sync::atomic::Ordering::Relaxed);
    if let Some((at, ttl, value)) = guard.as_ref() {
        if !stale && at.elapsed() < *ttl {
            return value.clone();
        }
    }
    let (ttl, value) = match find() {
        Ok(v) => (Duration::from_secs(300), v),
        Err(_) => (Duration::from_secs(60), None),
    };
    *guard = Some((Instant::now(), ttl, value.clone()));
    FORGET.store(false, std::sync::atomic::Ordering::Relaxed);
    value
}

static FORGET: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// 让下一次 [`cached`] 重新查（装 / 卸 / 切换之前调）。
pub fn forget() {
    FORGET.store(true, std::sync::atomic::Ordering::Relaxed);
}

/// 把脚本输出变成 [`MsixDesktop`]。**纯函数**：`exists` 回答「这个别名文件在不在」。
///
/// 好几份（新旧版本并排登记、企业另分发了一份）取版本最大的那份；主程序挑法：清单里
/// `Executable` 的文件名是 `Claude.exe` 的那个应用，没有就取 `Id` 叫 `Claude` 的，再没有就第一个。
pub fn parse(
    text: &str,
    local: Option<&Path>,
    exists: &dyn Fn(&Path) -> bool,
) -> Result<Option<MsixDesktop>> {
    let text = text.trim();
    let rows: Vec<RawPackage> = serde_json::from_str(text).map_err(|e| {
        GateError::Other(format!(
            "解析 MSIX 包清单失败：{e}；原样输出前 200 字：{}",
            text.chars().take(200).collect::<String>()
        ))
    })?;
    let mut best: Option<(Vec<u64>, MsixDesktop)> = None;
    for row in rows {
        if row.install_location.trim().is_empty() {
            continue;
        }
        let Some(app) = main_app(&row.apps) else {
            continue;
        };
        let Some(rel) = safe_relative(&app.executable) else {
            continue;
        };
        let install_dir = PathBuf::from(row.install_location.trim());
        let alias = local.and_then(|l| {
            let root = l.join("Microsoft").join("WindowsApps");
            app.aliases
                .iter()
                .filter(|a| is_plain_exe_name(a))
                .flat_map(|a| {
                    let mut c = Vec::new();
                    if is_plain_name(&row.family) {
                        c.push(root.join(&row.family).join(a));
                    }
                    c.push(root.join(a));
                    c
                })
                .find(|p| exists(p))
        });
        let found = MsixDesktop {
            version: row.version.clone(),
            exe: install_dir.join(rel),
            install_dir,
            alias,
            full_name: if is_plain_name(&row.full_name) {
                row.full_name.clone()
            } else {
                String::new()
            },
            family: if is_plain_name(&row.family) {
                row.family.clone()
            } else {
                String::new()
            },
        };
        let key = super::inventory::version_key(&row.version);
        if best.as_ref().is_none_or(|(k, _)| key > *k) {
            best = Some((key, found));
        }
    }
    Ok(best.map(|(_, m)| m))
}

fn main_app(apps: &[RawApp]) -> Option<&RawApp> {
    let file_is_claude = |a: &&RawApp| {
        Path::new(&a.executable.replace('\\', "/"))
            .file_name()
            .and_then(|n| n.to_str())
            .is_some_and(|n| n.eq_ignore_ascii_case("claude.exe"))
    };
    apps.iter()
        .find(file_is_claude)
        .or_else(|| apps.iter().find(|a| a.id.eq_ignore_ascii_case("claude")))
        .or_else(|| apps.first())
}

/// 清单里的 `Executable` 只许是包内的相对路径：不许是绝对路径、不许带 `..`。
fn safe_relative(executable: &str) -> Option<PathBuf> {
    let e = executable.trim();
    if e.is_empty() || e.contains(':') || e.starts_with('\\') || e.starts_with('/') {
        return None;
    }
    let parts: Vec<&str> = e.split(['\\', '/']).filter(|s| !s.is_empty()).collect();
    if parts.is_empty() || parts.contains(&"..") {
        return None;
    }
    Some(parts.iter().collect())
}

fn is_plain_name(s: &str) -> bool {
    !s.is_empty() && !s.contains(['\\', '/', ':']) && s != "." && s != ".."
}

fn is_plain_exe_name(s: &str) -> bool {
    is_plain_name(s) && s.to_ascii_lowercase().ends_with(".exe")
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 2026-12-10 本机 `Get-AppxPackage` 原样输出的形状（四个应用、各带一个别名）。
    const REAL: &str = r#"[{"Version":"18.57950.2.0","InstallLocation":"C:\\Program Files\\WindowsApps\\Claude_18.57950.2.0_x64__pzs8sxrjxfjjc","Family":"Claude_pzs8sxrjxfjjc","FullName":"Claude_18.57950.2.0_x64__pzs8sxrjxfjjc","Apps":[{"Id":"Claude","Executable":"app\\Claude.exe","Aliases":["claude-desktop.exe"]},{"Id":"SshAskpass","Executable":"app\\resources\\claude-ssh-askpass.exe","Aliases":["claude-ssh-askpass.exe"]},{"Id":"SshProxy","Executable":"app\\resources\\claude-ssh-proxy.exe","Aliases":["claude-ssh-proxy.exe"]},{"Id":"MakeDataFolder","Executable":"app\\resources\\claude-make-data-folder.exe","Aliases":["claude-make-data-folder.exe"]}]}]"#;

    fn local() -> PathBuf {
        PathBuf::from(r"C:\Users\Demo'Quote [x]\AppData\Local")
    }

    #[test]
    fn the_real_package_resolves_to_its_family_alias() {
        let l = local();
        let want_alias = l
            .join("Microsoft")
            .join("WindowsApps")
            .join("Claude_pzs8sxrjxfjjc")
            .join("claude-desktop.exe");
        let w = want_alias.clone();
        let m = parse(REAL, Some(&l), &move |p| p == w).unwrap().unwrap();
        assert_eq!(m.version, "18.57950.2.0");
        assert_eq!(
            m.exe,
            PathBuf::from(
                r"C:\Program Files\WindowsApps\Claude_18.57950.2.0_x64__pzs8sxrjxfjjc\app\Claude.exe"
            )
        );
        assert_eq!(m.alias.as_deref(), Some(want_alias.as_path()));
        assert_eq!(m.launcher(), want_alias.as_path());
    }

    /// 包家族目录里没有别名时退到顶层那个。
    #[test]
    fn falls_back_to_the_top_level_alias() {
        let l = local();
        let top = l
            .join("Microsoft")
            .join("WindowsApps")
            .join("claude-desktop.exe");
        let t = top.clone();
        let m = parse(REAL, Some(&l), &move |p| p == t).unwrap().unwrap();
        assert_eq!(m.alias.as_deref(), Some(top.as_path()));
    }

    /// 使用者在系统设置里关了别名：起主程序，绝不起成别的应用（askpass / proxy）的别名。
    #[test]
    fn without_an_alias_the_main_executable_is_launched() {
        let l = local();
        let m = parse(REAL, Some(&l), &|_| false).unwrap().unwrap();
        assert!(m.alias.is_none());
        assert!(
            m.launcher().ends_with(r"app\Claude.exe"),
            "{:?}",
            m.launcher()
        );
    }

    #[test]
    fn nothing_installed_is_none_and_garbage_is_an_error() {
        assert_eq!(parse("[]", Some(&local()), &|_| true).unwrap(), None);
        assert!(parse("", Some(&local()), &|_| true).is_err());
        assert!(parse("Get-AppxPackage : 拒绝访问", Some(&local()), &|_| true).is_err());
    }

    /// 并排登记了两版：取大的那版（按数字比，不按字符串）。
    #[test]
    fn the_newest_registered_version_wins() {
        let two = r#"[
          {"Version":"9.9.0.0","InstallLocation":"C:\\WA\\Claude_9.9.0.0_x64__h","Family":"Claude_h","Apps":[{"Id":"Claude","Executable":"app\\Claude.exe","Aliases":[]}]},
          {"Version":"18.1.0.0","InstallLocation":"C:\\WA\\Claude_18.1.0.0_x64__h","Family":"Claude_h","Apps":[{"Id":"Claude","Executable":"app\\Claude.exe","Aliases":[]}]}
        ]"#;
        let m = parse(two, Some(&local()), &|_| false).unwrap().unwrap();
        assert_eq!(m.version, "18.1.0.0");
    }

    /// 清单里的路径不许跳出包目录，别名名字不许带目录。
    #[test]
    fn manifest_paths_cannot_escape_the_package() {
        let bad = r#"[{"Version":"1.0.0.0","InstallLocation":"C:\\WA\\Claude_1","Family":"..\\..","Apps":[{"Id":"Claude","Executable":"..\\..\\Windows\\System32\\cmd.exe","Aliases":["..\\x.exe"]}]}]"#;
        assert_eq!(parse(bad, Some(&local()), &|_| true).unwrap(), None);
        let abs = r#"[{"Version":"1.0.0.0","InstallLocation":"C:\\WA\\Claude_1","Family":"F","Apps":[{"Id":"Claude","Executable":"C:\\Windows\\notepad.exe","Aliases":[]}]}]"#;
        assert_eq!(parse(abs, Some(&local()), &|_| true).unwrap(), None);
        let alias_dir = r#"[{"Version":"1.0.0.0","InstallLocation":"C:\\WA\\Claude_1","Family":"F","Apps":[{"Id":"Claude","Executable":"app\\Claude.exe","Aliases":["sub\\evil.exe"]}]}]"#;
        let m = parse(alias_dir, Some(&local()), &|_| true)
            .unwrap()
            .unwrap();
        assert!(m.alias.is_none(), "带目录的别名名字不该被认");
    }

    /// 清单读失败（脚本里 `catch` 吞掉）时 `Apps` 是空的：这一份不算，不猜主程序叫什么。
    #[test]
    fn a_package_whose_manifest_could_not_be_read_is_skipped() {
        let none = r#"[{"Version":"1.0.0.0","InstallLocation":"C:\\WA\\Claude_1","Family":"F","Apps":[]}]"#;
        assert_eq!(parse(none, Some(&local()), &|_| true).unwrap(), None);
    }

    /// 包家族名从登记里读，拼出包的私有 Roaming；不像目录名的家族名不拼。
    #[test]
    fn the_container_roaming_comes_from_the_registered_family() {
        let l = local();
        let m = parse(REAL, Some(&l), &|_| false).unwrap().unwrap();
        assert_eq!(m.family, "Claude_pzs8sxrjxfjjc");
        assert_eq!(m.full_name, "Claude_18.57950.2.0_x64__pzs8sxrjxfjjc");
        assert_eq!(
            container_roaming(&l, &m.family).unwrap(),
            l.join(r"Packages\Claude_pzs8sxrjxfjjc\LocalCache\Roaming")
        );
        assert!(container_roaming(&l, "").is_none());
        assert!(container_roaming(&l, r"..\x").is_none());
    }

    /// 脚本守 `killswitch` 那条规矩：没有双引号、不拼路径。
    #[test]
    fn the_script_has_no_double_quotes() {
        assert!(!SCRIPT.contains('"'));
    }
}
