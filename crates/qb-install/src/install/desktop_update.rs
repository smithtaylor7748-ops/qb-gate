//! 旧装法（Squirrel）Claude 桌面端的升级由面板接管（0.25.23）。
//!
//! # 为什么
//!
//! 为了不让官方更新把桌面端换成 MSIX 版（那个开机自启、以 SYSTEM 运行的服务锁不住），可以设官方企业策略
//! `HKLM\SOFTWARE\Policies\Claude\disableAutoUpdates = 1`（12-10 的退回脚本就设了）。代价是桌面端不再自己升级 ——
//! 这个文件补上「查新版、下载、核对、装」。
//!
//! # 新版从哪查
//!
//! winget 的公开清单 `microsoft/winget-pkgs` 下 `manifests/a/Anthropic/Claude`：GitHub API 列版本目录、取最大的那个，
//! 读它的 `Anthropic.Claude.installer.yaml`，挑对应架构、`InstallerType` 为 `exe` 的那一条（`InstallerUrl` 在
//! `downloads.claude.ai`，带 `InstallerSha256`）。官方每一版都同时出 exe 和 MSIX，版本号一样。
//! claude.ai 自己的接口在 Cloudflare 后面，程序问不到，不用。
//!
//! ⚠ 未登录的 GitHub API 一个出口 IP 一小时 60 次（面板自己的更新检查因此不走它，见 `self_update`）。这里一天只问一次，
//! 撞上限流照实报「限流了」，**不当成「没有新版」**（§7.17）。
//!
//! # 本机是哪一版、什么架构
//!
//! 版本从 `app-<版本>` 目录名读（[`super::inventory::desktop_app_dir`]）；架构读那个 `claude.exe` 的 PE 头（[`pe_arch`]）——
//! 装的是什么就升什么，不猜面板自己跑在什么架构上（x64 的面板在 ARM64 上跑在模拟层里）。没有 `app-*` 就不是旧装法，
//! 什么都不显示（MSIX 版由它自己 / 系统更新）。
//!
//! # 装
//!
//! 这里只管文件：下载到 `<数据目录>\installers-cache\claude-desktop\`、核 SHA-256（清单里那个）、核 Authenticode
//! （状态 `Valid`、主体含 Anthropic）、跑 `<安装包> --silent` 并只等它自己退出。关桌面端、开维护窗口（解锁 → 装 →
//! 照门禁重锁）是编排层的事（`qb-app` 的 `usecase::desktop_update_ops`）。

use crate::error::{GateError, Result};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};
use ts_rs::TS;

const LISTING_URL: &str =
    "https://api.github.com/repos/microsoft/winget-pkgs/contents/manifests/a/Anthropic/Claude";

fn manifest_url(version: &str) -> String {
    format!(
        "https://raw.githubusercontent.com/microsoft/winget-pkgs/master/manifests/a/Anthropic/Claude/{version}/Anthropic.Claude.installer.yaml"
    )
}

/// 查过一次之后多久内不再联网（面板启动时一次，之后每天一次）。
const RECHECK: Duration = Duration::from_secs(20 * 3600);
/// 安装包最多跑多久。
const INSTALL_TIMEOUT: Duration = Duration::from_secs(15 * 60);
/// 安装包最大多少（本机 18.57950.2 是 297 MB）。
const MAX_SIZE: u64 = 1 << 30;

/// 给界面看的。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, TS)]
#[ts(export, rename = "DesktopUpdateStatus")]
pub struct Status {
    /// 本机是旧装法（有 `app-<版本>`）。不是就什么都不显示。
    pub applicable: bool,
    /// 本机的版本。
    pub local: Option<String>,
    /// winget 清单里最新的版本。
    pub latest: Option<String>,
    /// 有比本机新的。
    pub available: bool,
    /// `x64` / `arm64`。
    pub arch: Option<String>,
    /// 查不成的原因（如实报，不当成「没有新版」）。
    pub error: Option<String>,
    /// 什么时候查的（RFC 3339）。
    pub checked_at: Option<String>,
}

/// 清单里挑出来的那一个安装包。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Installer {
    pub version: String,
    pub arch: String,
    pub url: String,
    pub sha256: String,
}

/// GitHub「列目录」的回答 → 最大的版本号。**纯函数**。
///
/// 只认全是数字和点的目录名（`18.57950.2`），按数字比（[`super::inventory::version_key`]）。
pub fn latest_version(listing: &str) -> Result<String> {
    #[derive(Deserialize)]
    struct Item {
        name: String,
        #[serde(rename = "type")]
        kind: String,
    }
    let items: Vec<Item> = serde_json::from_str(listing).map_err(|_| {
        let msg = serde_json::from_str::<serde_json::Value>(listing)
            .ok()
            .and_then(|v| v["message"].as_str().map(str::to_string))
            .unwrap_or_else(|| "看不懂的回答".into());
        GateError::Other(format!("GitHub 回的不是版本目录列表：{msg}"))
    })?;
    items
        .into_iter()
        .filter(|i| i.kind == "dir")
        .map(|i| i.name)
        .filter(|n| !n.is_empty() && n.chars().all(|c| c.is_ascii_digit() || c == '.'))
        .max_by_key(|n| super::inventory::version_key(n))
        .ok_or_else(|| GateError::Other("winget 清单里一个版本目录都没有".into()))
}

/// `installer.yaml` → 对应架构、`InstallerType` 为 `exe` 的那一条。**纯函数**。
///
/// `InstallerType` 可以写在顶层、也可以写在每一条里（条目里的说了算）。
pub fn pick_installer(yaml: &str, version: &str, arch: &str) -> Result<Installer> {
    #[derive(Deserialize)]
    #[serde(rename_all = "PascalCase")]
    struct Manifest {
        installer_type: Option<String>,
        #[serde(default)]
        installers: Vec<Entry>,
    }
    #[derive(Deserialize)]
    #[serde(rename_all = "PascalCase")]
    struct Entry {
        architecture: String,
        installer_type: Option<String>,
        installer_url: String,
        installer_sha256: String,
    }
    let m: Manifest = serde_yaml_ng::from_str(yaml)
        .map_err(|e| GateError::Other(format!("winget 清单 {version} 读不懂：{e}")))?;
    let top = m.installer_type.clone();
    let e = m
        .installers
        .into_iter()
        .find(|e| {
            e.architecture.eq_ignore_ascii_case(arch)
                && e.installer_type
                    .as_deref()
                    .or(top.as_deref())
                    .is_some_and(|t| t.eq_ignore_ascii_case("exe"))
        })
        .ok_or_else(|| {
            GateError::Other(format!(
                "winget 清单 {version} 里没有 {arch} 的 exe 安装包（只有 MSIX 的话面板不装）"
            ))
        })?;
    if !allowed_url(&e.installer_url) {
        return Err(GateError::Other(format!(
            "winget 清单 {version} 里的下载地址不是 Anthropic 的域名：{}",
            e.installer_url
        )));
    }
    let sha = e.installer_sha256.trim().to_ascii_uppercase();
    if sha.len() != 64 || !sha.chars().all(|c| c.is_ascii_hexdigit()) {
        return Err(GateError::Other(format!(
            "winget 清单 {version} 里的 SHA-256 格式不对：{sha}"
        )));
    }
    Ok(Installer {
        version: version.to_string(),
        arch: arch.to_string(),
        url: e.installer_url,
        sha256: sha,
    })
}

/// 下载地址只认 https 的 `claude.ai` / `anthropic.com`（及其子域名）。**纯函数**。
pub fn allowed_url(url: &str) -> bool {
    let Ok(u) = reqwest::Url::parse(url) else {
        return false;
    };
    let host = u.host_str().unwrap_or("").to_ascii_lowercase();
    u.scheme() == "https"
        && ["claude.ai", "anthropic.com"]
            .iter()
            .any(|d| host == *d || host.ends_with(&format!(".{d}")))
}

/// PE 头里的机器类型 → `x64` / `arm64` / `x86`。**纯函数**，`head` 是文件开头几 KB。
pub fn pe_arch(head: &[u8]) -> Option<&'static str> {
    if head.len() < 0x40 || &head[..2] != b"MZ" {
        return None;
    }
    let off = u32::from_le_bytes(head[0x3C..0x40].try_into().ok()?) as usize;
    let sig = head.get(off..off + 4)?;
    if sig != b"PE\0\0" {
        return None;
    }
    let machine = u16::from_le_bytes(head.get(off + 4..off + 6)?.try_into().ok()?);
    match machine {
        0x8664 => Some("x64"),
        0xAA64 => Some("arm64"),
        0x014C => Some("x86"),
        _ => None,
    }
}

/// `latest` 比 `local` 新吗（逐段按数字比）。**纯函数**。
pub fn is_newer(latest: &str, local: &str) -> bool {
    super::inventory::version_key(latest) > super::inventory::version_key(local)
}

/// 本机旧装法的版本和 `app-<版本>` 目录。没有就不是旧装法。
pub fn local() -> Option<(String, PathBuf)> {
    super::inventory::desktop_app_dir(&dirs::data_local_dir()?)
}

/// 装着的那个 `claude.exe` 是什么架构；读不出来按本机架构猜。
pub fn local_arch(app_dir: &Path) -> String {
    use std::io::Read;
    let mut head = vec![0u8; 4096];
    let read = std::fs::File::open(app_dir.join("claude.exe"))
        .and_then(|mut f| f.read(&mut head))
        .unwrap_or(0);
    head.truncate(read);
    pe_arch(&head).map(str::to_string).unwrap_or_else(|| {
        match super::antigravity_setup::Arch::current() {
            super::antigravity_setup::Arch::Arm64 => "arm64".into(),
            super::antigravity_setup::Arch::X64 => "x64".into(),
        }
    })
}

/// 联网查最新的那个安装包（列目录 + 读清单）。
pub async fn latest_installer(arch: &str) -> Result<Installer> {
    let c = super::managed::http()?;
    let resp = c
        .get(LISTING_URL)
        .header("Accept", "application/vnd.github+json")
        .send()
        .await
        .map_err(|e| GateError::Other(format!("连不上 GitHub（api.github.com）：{e}")))?;
    let code = resp.status();
    if code.as_u16() == 403 || code.as_u16() == 429 {
        return Err(GateError::Other(
            "GitHub 接口限流了（不登录时同一个出口一小时 60 次，共用出口容易撞上），过一会儿再查"
                .into(),
        ));
    }
    if !code.is_success() {
        return Err(GateError::Other(format!(
            "GitHub 列 winget 清单目录失败：HTTP {code}"
        )));
    }
    let listing = resp
        .text()
        .await
        .map_err(|e| GateError::Other(format!("读 GitHub 的回答失败：{e}")))?;
    let version = latest_version(&listing)?;
    let yaml = c
        .get(manifest_url(&version))
        .send()
        .await
        .and_then(|r| r.error_for_status())
        .map_err(|e| GateError::Other(format!("读 winget 清单 {version} 失败：{e}")))?
        .text()
        .await
        .map_err(|e| GateError::Other(format!("读 winget 清单 {version} 失败：{e}")))?;
    pick_installer(&yaml, &version, arch)
}

/// 查一次（联网）。不返回 `Err`：查不成写在 `error` 里。
async fn check() -> Status {
    let Some((local, dir)) = local() else {
        return Status::default();
    };
    let arch = local_arch(&dir);
    let mut s = Status {
        applicable: true,
        local: Some(local.clone()),
        arch: Some(arch.clone()),
        checked_at: Some(chrono::Utc::now().to_rfc3339()),
        ..Default::default()
    };
    match latest_installer(&arch).await {
        Ok(inst) => {
            s.available = is_newer(&inst.version, &local);
            s.latest = Some(inst.version);
        }
        Err(e) => s.error = Some(e.to_string()),
    }
    s
}

static CACHE: std::sync::Mutex<Option<(Instant, Status)>> = std::sync::Mutex::new(None);
static CHECKING: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

/// 给界面的状态：查过、没过 [`RECHECK`]、本机版本也没变就用上次的；`force` 或过期了才联网。
/// 不是旧装法时不联网。
pub async fn status(force: bool) -> Status {
    let Some((local, _)) = local() else {
        return Status::default();
    };
    let _one = CHECKING.lock().await;
    if !force {
        if let Some((at, s)) = CACHE.lock().ok().and_then(|c| c.clone()) {
            if at.elapsed() < RECHECK && s.local.as_deref() == Some(local.as_str()) {
                return s;
            }
        }
    }
    let s = check().await;
    if let Ok(mut c) = CACHE.lock() {
        *c = Some((Instant::now(), s.clone()));
    }
    s
}

/// 作废上次查的结果（装完新版之后：下次界面问的时候按新版本重查）。
pub fn forget() {
    if let Ok(mut c) = CACHE.lock() {
        *c = None;
    }
}

/// 下载到缓存目录并核 SHA-256（同一版已经下过、哈希也对就直接用）。返回安装包路径。
pub async fn download(
    inst: &Installer,
    rep: &dyn crate::sink::ProgressSink,
    step: u32,
) -> Result<PathBuf> {
    let dir = qb_foundation::paths::state_dir()
        .join("installers-cache")
        .join("claude-desktop");
    std::fs::create_dir_all(&dir)?;
    let file = dir.join(format!("Claude-{}-{}.exe", inst.version, inst.arch));
    if file.is_file() && sha256_file(&file).is_ok_and(|h| h.eq_ignore_ascii_case(&inst.sha256)) {
        rep.log(step, "这一版之前下过，哈希对得上，直接用");
        return Ok(file);
    }
    let part = dir.join(format!("Claude-{}-{}.exe.partial", inst.version, inst.arch));
    let _ = std::fs::remove_file(&part);
    let got = super::managed::download_with(
        &super::managed::http()?,
        &inst.url,
        &part,
        None,
        Some(MAX_SIZE),
        rep,
        step,
    )
    .await?;
    if !got.eq_ignore_ascii_case(&inst.sha256) {
        let _ = std::fs::remove_file(&part);
        return Err(GateError::Other(format!(
            "下载的安装包 SHA-256 跟 winget 清单对不上（清单 {}，下到的 {got}），已删掉，什么都没装",
            inst.sha256
        )));
    }
    let _ = std::fs::remove_file(&file);
    std::fs::rename(&part, &file)?;
    Ok(file)
}

/// 核 Authenticode：状态 `Valid`、签名主体含 Anthropic。不过就删掉安装包。
pub async fn verify_signature(exe: &Path) -> Result<String> {
    let status = crate::signature::status_of(exe).await;
    let signer = crate::signature::signer_of(exe).await;
    match (status.as_deref(), signer.as_deref()) {
        (Some("Valid"), Some(s)) if s.contains("Anthropic") => Ok(s.to_string()),
        (None, _) | (_, None) => Err(GateError::Other(
            "读不出安装包的签名（没验成），没有装".into(),
        )),
        (st, sg) => {
            let _ = std::fs::remove_file(exe);
            Err(GateError::Other(format!(
                "安装包签名不对（状态 {}，主体 {}），已删掉，什么都没装",
                st.unwrap_or("?"),
                sg.unwrap_or("?")
            )))
        }
    }
}

/// 跑 `<安装包> --silent`，只等它自己退出（Squirrel 装完不会自己起桌面端）。
pub async fn run_installer(exe: &Path) -> Result<()> {
    let mut cmd = tokio::process::Command::new(exe);
    cmd.arg("--silent");
    let child = cmd
        .spawn()
        .map_err(|e| GateError::Other(format!("起官方安装包失败：{e}")))?;
    let out = tokio::time::timeout(INSTALL_TIMEOUT, child.wait_with_output())
        .await
        .map_err(|_| {
            GateError::Other(format!(
                "官方安装包跑了 {} 分钟还没结束",
                INSTALL_TIMEOUT.as_secs() / 60
            ))
        })?
        .map_err(|e| GateError::Other(format!("等官方安装包结束失败：{e}")))?;
    if !out.status.success() {
        return Err(GateError::Other(format!(
            "官方安装包退出码 {}（日志在 %LOCALAPPDATA%\\SquirrelTemp）",
            out.status.code().unwrap_or(-1)
        )));
    }
    Ok(())
}

fn sha256_file(p: &Path) -> std::io::Result<String> {
    use sha2::{Digest, Sha256};
    use std::io::Read;
    let mut f = std::fs::File::open(p)?;
    let mut h = Sha256::new();
    let mut buf = vec![0u8; 1 << 20];
    loop {
        let n = f.read(&mut buf)?;
        if n == 0 {
            break;
        }
        h.update(&buf[..n]);
    }
    Ok(format!("{:X}", h.finalize()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_largest_numeric_version_folder_wins() {
        let listing = r#"[
            {"name":"1.0.211","type":"dir"},
            {"name":"18.57950.2","type":"dir"},
            {"name":"5.11492.5","type":"dir"},
            {"name":"README.md","type":"file"},
            {"name":"18.9.0","type":"dir"},
            {"name":"beta","type":"dir"}
        ]"#;
        assert_eq!(latest_version(listing).unwrap(), "18.57950.2");
        let e = latest_version(r#"{"message":"API rate limit exceeded"}"#)
            .unwrap_err()
            .to_string();
        assert!(e.contains("rate limit"), "{e}");
        assert!(latest_version("[]").is_err());
    }

    const YAML: &str = r#"
PackageIdentifier: Anthropic.Claude
PackageVersion: 18.57950.2
InstallerType: msix
Installers:
- Architecture: x64
  InstallerType: exe
  InstallerUrl: https://downloads.claude.ai/releases/win32/x64/18.57950.2/Claude-18.57950.2-x64.exe
  InstallerSha256: 0a8feae113bcbd4e4517fc070afbbe9c6fcb5345101024b003d7ea00842c1329
  Scope: user
  InstallerSwitches:
    Silent: --silent
  ProductCode: AnthropicClaude
- Platform:
  - Windows.Desktop
  MinimumOSVersion: 10.0.19041.0
  Architecture: x64
  InstallerUrl: https://downloads.claude.ai/releases/win32/x64/18.57950.2/Claude.msix
  InstallerSha256: 1111111111111111111111111111111111111111111111111111111111111111
  PackageFamilyName: Claude_pzs8sxrjxfjjc
  RestrictedCapabilities:
  - localSystemServices
  - runFullTrust
- Architecture: arm64
  InstallerType: exe
  InstallerUrl: https://downloads.claude.ai/releases/win32/arm64/18.57950.2/Claude-18.57950.2-arm64.exe
  InstallerSha256: 2222222222222222222222222222222222222222222222222222222222222222
ManifestType: installer
ManifestVersion: 1.10.0
"#;

    #[test]
    fn the_exe_for_the_installed_architecture_is_picked_not_the_msix() {
        let x = pick_installer(YAML, "18.57950.2", "x64").unwrap();
        assert!(x.url.ends_with("Claude-18.57950.2-x64.exe"), "{}", x.url);
        assert_eq!(
            x.sha256,
            "0A8FEAE113BCBD4E4517FC070AFBBE9C6FCB5345101024B003D7EA00842C1329"
        );
        let a = pick_installer(YAML, "18.57950.2", "arm64").unwrap();
        assert!(a.url.contains("/arm64/"));
        // 顶层写着 msix、条目里没写的那条不算 exe
        let only_msix = YAML.replace("  InstallerType: exe\n", "");
        assert!(pick_installer(&only_msix, "18.57950.2", "x64").is_err());
    }

    #[test]
    fn a_download_outside_anthropic_domains_is_refused() {
        assert!(allowed_url("https://downloads.claude.ai/a.exe"));
        assert!(allowed_url("https://storage.anthropic.com/a.exe"));
        assert!(!allowed_url("http://downloads.claude.ai/a.exe"));
        assert!(!allowed_url("https://claude.ai.evil.example/a.exe"));
        assert!(!allowed_url("https://evilclaude.ai/a.exe"));
        let bad = YAML.replace(
            "https://downloads.claude.ai/releases/win32/x64/18.57950.2/Claude-18.57950.2-x64.exe",
            "https://example.com/Claude.exe",
        );
        assert!(pick_installer(&bad, "18.57950.2", "x64").is_err());
    }

    #[test]
    fn the_pe_header_tells_the_architecture() {
        let mut h = vec![0u8; 0x200];
        h[0] = b'M';
        h[1] = b'Z';
        h[0x3C..0x40].copy_from_slice(&0x80u32.to_le_bytes());
        h[0x80..0x84].copy_from_slice(b"PE\0\0");
        h[0x84..0x86].copy_from_slice(&0x8664u16.to_le_bytes());
        assert_eq!(pe_arch(&h), Some("x64"));
        h[0x84..0x86].copy_from_slice(&0xAA64u16.to_le_bytes());
        assert_eq!(pe_arch(&h), Some("arm64"));
        assert_eq!(pe_arch(b"not a pe"), None);
        h[0x80] = b'X';
        assert_eq!(pe_arch(&h), None);
    }

    #[test]
    fn newer_is_compared_number_by_number() {
        assert!(is_newer("18.57950.2", "5.11492.5"));
        assert!(is_newer("18.57950.10", "18.57950.9"));
        assert!(!is_newer("18.57950.2", "18.57950.2"));
        assert!(!is_newer("5.11492.5", "18.57950.2"));
    }
}
