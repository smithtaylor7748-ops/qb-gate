//! 旧装法（Squirrel）Claude 桌面端的升级：编排（0.25.23）。文件那一半在 `install::desktop_update`。
//!
//! 使用者在软件页点了「更新」才走这里，七段，顺序有讲究：
//!
//!   1. 重新查一次最新版（不用缓存：点下去的那一刻以 winget 清单为准）；
//!   2. 下载到缓存目录、核 SHA-256（清单里那个）；
//!   3. 核 Authenticode（状态 `Valid`、主体含 Anthropic）—— 前三段不碰本机任何东西，失败就停；
//!   4. 系统级执行锁正生效就停：官方安装包也是 Anthropic 签名，会被内核拦下（先开门）；
//!   5. 关桌面端：跟中转启动同一套（`workspace::close_desktop_for_relay`：面板自己起的按会话停、交回租约，
//!      其余的走一键关闭那套证据），关不干净就停；
//!   6. 开维护窗口（解锁全部，含 `app-*`）→ 跑 `<安装包> --silent`，只等它自己退出；
//!   7. 收尾：照门禁重锁（新的 `app-<版本>` 也扫到）；原来有租约、IP 仍合格就把租约还回去。

use crate::error::{GateError, Result};
use crate::gate::GateState;
use crate::install::desktop_update as du;
use crate::sink::ProgressSink;

/// 进度条一共几段。
pub const TOTAL: u32 = 7;

/// 升级旧装法的桌面端。返回给人看的一句。
///
/// ⛔ 调用方必须已经拿着 `operations::exclusive()`（同 `install_ops`）。
pub async fn run(gate: &GateState, rep: &dyn ProgressSink) -> Result<String> {
    rep.phase(1, "查 winget 清单里的最新版");
    let (local, app_dir) = du::local().ok_or_else(|| {
        GateError::Other("本机不是旧装法的 Claude 桌面端（没有 app-<版本>），不归面板升级".into())
    })?;
    let arch = du::local_arch(&app_dir);
    let inst = du::latest_installer(&arch)
        .await
        .map_err(|e| GateError::Other(format!("查新版失败：{e}")))?;
    if !du::is_newer(&inst.version, &local) {
        let msg = format!("已经是最新版 {local}");
        rep.done(&msg);
        return Ok(msg);
    }
    rep.log(1, &format!("{local} → {}（{arch}）", inst.version));

    rep.phase(2, "下载官方安装包并核对 SHA-256");
    let exe = du::download(&inst, rep, 2).await?;

    rep.phase(3, "核对签名");
    let signer = du::verify_signature(&exe).await?;
    rep.log(3, &signer);

    rep.phase(4, "看系统级执行锁");
    if qb_platform::app_control::is_active() {
        return Err(GateError::Other(
            "系统级执行锁正生效：官方安装包也是 Anthropic 签名，会被拦下。先开门再更新".into(),
        ));
    }

    rep.phase(5, "关闭 Claude 桌面端");
    let closed = crate::workspace::close_desktop_for_relay(gate, |n| {
        rep.log(5, &format!("正在关闭 {n} 个桌面端进程"))
    })
    .await
    .map_err(|e| GateError::Other(format!("更新要先关 Claude 桌面端，没关成，什么都没装：{e}")))?;

    rep.phase(6, &format!("安装 {}", inst.version));
    let window = crate::gate::Maintenance::with_unlock(gate);
    let installed = du::run_installer(&exe).await;

    rep.phase(7, "按门禁重新上锁");
    let done = window.finish(gate).await;
    installed?;

    let now = du::local().map(|(v, _)| v);
    if now.as_deref() != Some(inst.version.as_str()) {
        return Err(GateError::Other(format!(
            "安装包跑完了，可本机还是 {}（{}）。{}",
            now.unwrap_or_else(|| "没有 app-*".into()),
            app_dir.display(),
            done.detail
        )));
    }
    // 版本变了：上次查的结果作废，下次界面问的时候按新版本重查。
    du::forget();
    let msg = format!(
        "Claude 桌面端已从 {local} 更新到 {}{}。{}",
        inst.version,
        if closed > 0 {
            "（先关掉了开着的桌面端，要用再从面板启动）"
        } else {
            ""
        },
        done.detail
    );
    crate::audit::write(&msg);
    rep.done(&msg);
    Ok(msg)
}
