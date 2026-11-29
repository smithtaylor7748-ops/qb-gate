pub mod browser_audit;
pub mod chrome;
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
#[cfg(target_os = "macos")]
pub mod gemini_setup;
#[cfg(target_os = "macos")]
pub mod macos_cli_tools;
pub mod macos_install;
pub mod sillytavern;
pub mod sillytavern_setup;
