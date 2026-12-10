pub mod browser_audit;
pub mod chrome;
/// MSIX 版 Claude 桌面端（2026-12-10 起官方更新默认换成了它）。
pub mod claude_msix;
/// 其余六个命令行工具（中转站重构阶段 7 · X3）。
pub mod cli_tools;
pub mod cli_tools_version;
pub mod detect;
pub mod inventory;
pub mod managed;
pub mod native_claude;
pub mod purge;
pub mod relocate;
pub mod self_update;
pub mod upgrade;
pub mod versions;
pub mod winget;

pub mod antigravity;
pub mod antigravity_setup;
pub mod codex_desktop;
pub mod codex_store;
pub mod sillytavern;
pub mod sillytavern_setup;
