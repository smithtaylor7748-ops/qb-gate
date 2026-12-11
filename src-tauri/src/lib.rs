// QB Gate — Copyright (C) 2026 smithtaylor7748-ops
// Licensed under AGPL-3.0-only with the additional terms permitted by its section 7:
// see LICENSE and LICENSE-ADDITIONAL-TERMS.md at the repository root.
//! QB Gate —— Claude 环境控制面板。
//!
//! 命令层。业务逻辑全在各自模块里，这里只做参数搬运与状态持有。

// 地基层（L0）住在 `qb-foundation` 里，这里原样再导出一次。
//
// 为什么是 `pub use` 而不是让全项目改写成 `qb_foundation::error`：
// `crate::error::Result` 在 29 个模块里出现了几百次，而拆 crate 这件事
// 本身**不该产生任何语义变化**。再导出之后 `crate::error` / `crate::paths`
// / `crate::audit` 仍然指得通，搬家的 diff 就只剩 Cargo.toml 那几行 ——
// 一旦测试数变了或者行为变了，原因绝不会是「搬家搬丢了」。
pub use qb_foundation::{audit, error, paths, sink};

// 平台层（L1）住在 `qb-platform` 里，同样原样再导出。
//
// `acl` 只在 Windows 上存在 —— 非 Windows 那份连模块都没有，
// 所以这条也得跟着 cfg，否则跨平台编译会找不到这个名字。
#[cfg(windows)]
pub use qb_platform::acl;
pub use qb_platform::{
    config_io, endpoint, firewall, logging, operations, panic_hook, process, progress, readiness,
    repository, secret, sessions, settings, signature,
};

// 契约层（L0.5）。`crate::domain::*` 在命令层出现几十次，同样原样再导出。
pub use qb_accounts::{accounts, residue};
pub use qb_app::{snapshot, usecase, workspace};
pub use qb_contract::domain;
pub use qb_extensions::{extensions, plugins};
pub use qb_install::install;
pub use qb_iplock::gate;
pub use qb_launch::{killswitch, launch};
pub use qb_probe::probe;
pub use qb_relay::relay;
pub use qb_station::{health, router, schedule, station, turnstate};
pub use qb_sysenv::sysenv;

pub mod app;
pub mod commands;
pub mod events;
mod startup;
mod station_login;

/// Station login pages can never invoke application commands, including custom commands.
fn main_window_commands<F: Fn(tauri::ipc::Invoke) -> bool + Send + Sync + 'static>(
    handler: F,
) -> impl Fn(tauri::ipc::Invoke) -> bool + Send + Sync + 'static {
    move |invoke| {
        if invoke.message.webview_ref().label() != "main" {
            invoke
                .resolver
                .reject("This window has no application access");
            return true;
        }
        handler(invoke)
    }
}
pub mod tray;
pub mod update;
pub mod window;

// `crate::AppState` 在命令、托盘、启动三处出现几十次。
// 搬进 `app` 之后原样再导出，调用点一个字不用改。
pub use app::AppState;

// `Reporter` 的 phase/log/done/fail 现在是 trait 方法（E0）——
// trait 不在作用域里就调不到。

pub fn run() {
    // MSIX 版桌面端的启动拦截（2026-12-10，`gate::msix_hook`）：门关着时系统把挂起的桌面端进程交给
    // 这一趟，卸载前撤掉拦截也走这里。跟下面的卸载还原一样，这一趟不是面板：在日志、数据库、
    // 单实例插件之前处理完就退出。
    {
        let args: Vec<String> = std::env::args().collect();
        if let Some(i) = args.iter().position(|a| a == gate::msix_hook::HOOK_ARG) {
            std::process::exit(gate::msix_hook::on_activation(&args[i + 1..]));
        }
        if args.iter().any(|a| a == gate::msix_hook::UNHOOK_ARG) {
            std::process::exit(gate::msix_hook::unhook_for_uninstall());
        }
        // 系统级执行锁（2026-12-10，`gate::system_lock`）：面板提权跑的那一趟、卸载前撤规则都走这里。
        if let Some(i) = args.iter().position(|a| a == gate::system_lock::ARG) {
            std::process::exit(gate::system_lock::run_cli(&args[i + 1..]));
        }
    }
    // 卸载还原协议处理者必须在日志、数据库和单实例插件之前完成。
    if std::env::args().any(|a| a == qb_platform::url_protocol::RESTORE_ARG) {
        std::process::exit(
            if qb_platform::url_protocol::restore_for_uninstall().is_ok() {
                0
            } else {
                1
            },
        );
    }
    // 第一件事。晚一步就可能漏掉启动期的崩溃 —— 而启动期恰恰是最容易崩、
    // 也最难让使用者复现的阶段（恢复失败、配置坏了、权限不够都在这一段）。
    panic_hook::install();
    // 紧跟着装日志：启动恢复那一段（配置解析、迁移、ACL 修复）
    // 恰恰是最需要日志、而使用者最难复现的地方。
    logging::install();
    tauri::Builder::default()
        .plugin(tauri_plugin_single_instance::init(|app, args, _| {
            // 面板开着时点了 `qbgate://` 链接：第二个实例被拦下，链接在它的参数里（阶段 5，导入链接）。
            commands::import_links::receive(app, &args);
            // 开机自启收在托盘里、或者轻量模式把界面释放了的时候再双击快捷方式：叫出来（没有就重建）。
            window::reveal(app, None);
        }))
        .plugin(tauri_plugin_opener::init())
        .plugin(tauri_plugin_dialog::init())
        // 主窗口是藏着建的，页面第一次加载完才露面（阶段 7 · X7，见 `window` 的模块头）。
        .on_page_load(window::on_page_load)
        // **关窗口 = 收进托盘，不是退出。**
        //
        // 退出会重锁全部副本（见下面 RunEvent::Exit 那段），而重锁挡住的是
        // **下一次启动**。Claude 桌面端的 Code 页每开一个新会话就要拉起一次
        // `%APPDATA%\Claude\claude-code\<版本>\claude.exe` —— 那个路径正在
        // `targets::lockable()` 里。于是实机现象是：正在聊的那个会话好好的，
        // 一开新会话就报「Claude Code couldn't start」，而使用者只是顺手把
        // 面板窗口关了，根本不知道这两件事有关系。
        //
        // 收进托盘之后看门狗还在跑、租约还在，门是有人看着的开 ——
        // 这跟「没人看着还敞着」是两码事，安全模型没有被放松。
        // 真要退出走托盘菜单的「退出 QB Gate」，那条路照旧重锁。
        //
        // 2026-10-27（阶段 7 · X7）：设置里开了「轻量模式」就不藏，让窗口真的关掉、WebView2 一起释放；
        // 进程靠下面 `RunEvent::ExitRequested` 那一段留着。判断在 `window::keep_on_close`。
        .on_window_event(|window, event| {
            if let tauri::WindowEvent::CloseRequested { api, .. } = event {
                // 托盘没建起来就照旧退出 —— 藏起一个叫不回来的窗口更糟。
                if window::keep_on_close(window.label(), tray::available()) {
                    api.prevent_close();
                    let _ = window.hide();
                    audit::write("面板收进托盘（门禁与看门狗继续运行）");
                }
            }
        })
        .manage(AppState::default())
        .invoke_handler(main_window_commands(tauri::generate_handler![
            startup::startup_status,
            startup::startup_retry,
            startup::startup_discard_blocked,
            commands::workspace::official_configuration_preview,
            commands::workspace::official_configuration_migrate,
            commands::workspace::official_switch_preview,
            commands::workspace::workspace_state,
            commands::workspace::provider_save,
            commands::workspace::credential_save,
            commands::workspace::session_launch,
            commands::workspace::session_stop,
            commands::workspace::extension_catalog,
            commands::workspace::extension_check_updates,
            commands::workspace::extension_preview,
            commands::workspace::extension_install,
            commands::workspace::extension_uninstall,
            commands::workspace::extension_check,
            // MCP 面板（中转站重构阶段 5，M1）。
            commands::workspace::mcp_list,
            commands::workspace::mcp_save,
            commands::workspace::mcp_delete,
            commands::workspace::mcp_set_target,
            commands::workspace::mcp_import,
            // Skills 面板（中转站重构阶段 5，M2）。
            commands::workspace::skills_list,
            commands::workspace::skills_discover,
            commands::workspace::skills_discover_zip,
            commands::workspace::skills_install,
            commands::workspace::skills_install_zip,
            commands::workspace::skills_set_target,
            commands::workspace::skills_uninstall,
            commands::workspace::skills_restore,
            commands::workspace::skills_import,
            commands::workspace::skills_check_updates,
            commands::workspace::skills_update,
            commands::workspace::skills_search,
            // 提示词库（中转站重构阶段 5，M3）。
            commands::workspace::prompts_list,
            commands::workspace::prompts_save,
            commands::workspace::prompts_delete,
            commands::workspace::prompts_enable,
            commands::workspace::prompts_import,
            // 工具文件（阶段 5，C3 / C4 的附带件）：OpenClaw / Hermes / Pi 自己的说明与记忆。
            commands::workspace::tool_files_view,
            commands::workspace::tool_files_save,
            commands::workspace::tool_files_delete,
            commands::workspace::tool_files_search,
            commands::workspace::tool_files_hermes_save,
            commands::workspace::tool_files_hermes_web,
            commands::gate::gate_status,
            commands::gate::gate_check_interval_save,
            commands::gate::gate_lock_all,
            commands::gate::gate_unlock_all,
            commands::gate::gate_reopen,
            commands::gate::gate_clean_stale,
            commands::gate::allowlist_write,
            commands::gate::allowlist_add_current,
            commands::gate::country_presets,
            commands::probe::checkup_scan,
            // 环境变量清理（中转站重构阶段 7 · X5）：只删当前用户那一处，先备份，能还原。
            commands::env_cleanup::env_vars_scan,
            commands::env_cleanup::env_vars_remove,
            commands::env_cleanup::env_backups,
            commands::env_cleanup::env_backup_restore,
            commands::env_cleanup::env_backup_delete,
            commands::probe::browser_probe_start,
            // Chrome 浏览器助手（协议 2，2026-11-14）。连接 / 重连只由点击触发；启动时只在配对过时恢复监听。
            commands::browser_companion::browser_companion_status,
            commands::browser_companion::browser_companion_connect,
            commands::browser_companion::browser_companion_reconnect,
            commands::browser_companion::browser_companion_unpair,
            commands::browser_companion::browser_companion_folder,
            commands::browser_companion::browser_companion_open_folder,
            commands::probe::browser_probe_wait,
            commands::probe::browser_probe_last,
            commands::install::managed_history,
            commands::install::managed_codex_latest,
            commands::install::managed_rollback,
            commands::gate::hook_status,
            commands::gate::hook_install,
            commands::gate::hook_uninstall,
            commands::gate::watchdog_start,
            commands::gate::watchdog_stop,
            commands::probe::probe_ip,
            commands::probe::probe_ip_lookup,
            commands::ipv6::ipv6_status,
            commands::ipv6::ipv6_set,
            commands::probe::probe_dns,
            commands::probe::purity_criteria,
            // 中转站（0.14.0）。启停本机路由、线路池、请求日志、健康度与排序。
            commands::station::station_router_status,
            commands::station::station_turnstate_disable,
            commands::quality_check::quality_check_run,
            commands::quality_check::quality_check_cancel,
            commands::station::station_set_current,
            // 本机路由每个软件一份的设置（含备用名单，2026-10-24 中转站重构阶段 1；2026-11-14 起选线只有「设为当前」）。
            commands::station::station_router_settings,
            commands::station::station_router_settings_save,
            // 聚合模型此刻发布哪些（中转站重构阶段 3）。
            commands::station::station_aggregate_models,
            // 站点的备用地址与测速（中转站重构阶段 4，多端点）。
            commands::station::station_endpoints,
            commands::station::station_endpoint_add,
            commands::station::station_endpoint_remove,
            commands::station::station_endpoint_promote,
            commands::station::station_endpoints_test,
            // 把线路写进共存型工具（中转站重构阶段 4，写真 Key）。
            commands::station::station_coexist_status,
            commands::station::station_coexist_write,
            commands::station::station_coexist_remove,
            // 阶段 4 · C5：桌面端导入线路、跳过首次确认、VS Code 插件联动、Codex 会话归桶。
            commands::station::station_import_desktop_routes,
            commands::station::claude_onboarding_status,
            commands::station::claude_onboarding_set,
            commands::station::claude_vscode_status,
            commands::station::claude_vscode_link,
            commands::station::claude_vscode_unlink,
            commands::station::codex_history_status,
            commands::station::codex_history_merge,
            commands::station::codex_history_restore,
            // 桌面端直连档（阶段 4，写真 Key）。
            commands::station::station_desktop_direct,
            commands::station::station_desktop_direct_set,
            // 聚合模型写进客户端配置时出的问题（阶段 4）。
            commands::station::station_aggregate_config_problem,
            // 项目（中转站重构阶段 5，M4）：只换中转那一侧，不碰官方账户。
            commands::station::projects_list,
            commands::station::projects_create,
            commands::station::projects_rename,
            commands::station::projects_delete,
            commands::station::projects_apply,
            commands::station::projects_clear,
            // 导入链接（阶段 5，X4）：qbgate:// 点开的、粘贴的 ccswitch:// 都走这四条。
            commands::import_links::deeplink_peek,
            commands::import_links::deeplink_handler_status,
            commands::import_links::deeplink_handler_set,
            commands::import_links::deeplink_ack,
            commands::import_links::deeplink_paste,
            commands::import_links::deeplink_import,
            commands::station::station_route_retest,
            commands::station::station_dispatch_view,
            commands::station::station_probe_now,
            commands::station::station_probe_settings_save,
            // 本机路由的网络设置（R6）：监听范围与路由口令、中转线路的出站代理。
            commands::station::station_router_network,
            commands::station::station_router_listen_save,
            commands::station::station_router_key_rotate,
            commands::station::station_outbound_proxy_save,
            commands::station::station_outbound_proxy_test,
            commands::station::station_outbound_proxy_scan,
            commands::station::station_launch,
            commands::station::station_schedules,
            commands::station::station_schedule_set,
            commands::station::station_probe,
            commands::station::station_client_config,
            commands::station::station_client_config_save,
            commands::station::station_routes,
            commands::station::station_put_route,
            commands::station::station_remove_route,
            commands::station::station_logs,
            commands::station::station_usage_report,
            commands::station::station_usage_overview,
            commands::session_manager::sessions_list,
            commands::session_manager::sessions_read,
            commands::session_manager::sessions_export,
            commands::session_manager::sessions_delete,
            commands::session_manager::sessions_trash,
            commands::session_manager::sessions_trash_restore,
            commands::session_manager::sessions_trash_purge,
            commands::session_manager::sessions_reveal,
            commands::session_manager::antigravity_conversations,
            commands::station::station_usage_requests,
            commands::station::station_refresh_health,
            commands::station::station_decide,
            commands::station::station_audits,
            commands::station::station_run_audit,
            commands::station::station_models,
            commands::station::station_billing_settings,
            commands::station::station_billing_save,
            commands::station::station_billing_connect,
            commands::station::station_billing_browser,
            commands::station::station_billing_refresh,
            commands::station::station_site_quota,
            commands::station::station_usage_script_get,
            commands::station::station_usage_script_save,
            commands::station::station_usage_script_test,
            commands::install::detect_software,
            // 其他命令行工具（中转站重构阶段 7 · X3）。现状只读文件；最新版本、官方脚本点了才联网；脚本给人看过才跑。
            commands::tool_manager::cli_tools_status,
            commands::tool_manager::cli_tools_latest,
            commands::tool_manager::cli_tools_install,
            commands::tool_manager::cli_tools_update,
            commands::tool_manager::cli_tools_uninstall,
            commands::tool_manager::cli_tools_script_fetch,
            commands::tool_manager::cli_tools_script_run,
            commands::install::install_probe,
            commands::install::install_run,
            commands::install::claude_traces,
            commands::install::chrome_reinstall,
            commands::system::launch_claude,
            commands::codex_commands::codex_accounts,
            commands::codex_commands::codex_desktop_status,
            commands::codex_commands::codex_close,
            commands::codex_commands::codex_repair_registration,
            commands::codex_commands::codex_create,
            commands::codex_commands::codex_switch,
            commands::codex_commands::codex_launch,
            commands::codex_commands::codex_archive,
            commands::codex_commands::codex_usage,
            commands::codex_commands::codex_usage_summary,
            commands::codex_commands::codex_rate_limits,
            commands::codex_commands::codex_desktop_install,
            commands::codex_commands::codex_desktop_latest,
            commands::codex_commands::codex_locale_status,
            commands::codex_commands::codex_locale_set,
            commands::accounts::accounts_list,
            commands::accounts::accounts_create,
            commands::accounts::accounts_delete,
            commands::accounts::accounts_tokens,
            commands::accounts::accounts_token_summary,
            commands::accounts::accounts_usage_overview,
            commands::accounts::account_probe,
            // Claude 官方额度（中转站重构阶段 6 · U2）：只在点刷新图标时联网。
            commands::accounts::claude_quota,
            commands::accounts::accounts_switch,
            commands::install::managed_status,
            commands::install::managed_probe_dir,
            commands::install::managed_set_dir,
            commands::install::managed_externals,
            commands::install::managed_cleanup,
            commands::install::purge_plan,
            commands::install::purge_execute,
            // 「两个口子」与浏览器隐私面（0.19.0）。会改系统的那几条
            // **只能由点击触发** —— 别把它们接到任何定时器或启动流程上。
            commands::network::firewall_rules,
            commands::network::firewall_adapters,
            commands::network::firewall_block,
            commands::network::firewall_revoke_all,
            commands::network::proxy_read,
            commands::network::proxy_backup,
            commands::network::proxy_apply,
            commands::network::proxy_rollback,
            commands::network::browser_audit,
            commands::network::browser_webrtc_harden,
            commands::network::browser_webrtc_clear,
            commands::network::egress_checks_scan,
            commands::network::egress_checks_fix,
            commands::network::egress_checks_undo,
            commands::network::environment_stun,
            commands::network::environment_proxy_runtime,
            commands::network::environment_asn,
            commands::network::environment_client_locale,
            commands::system::relay_presets,
            commands::system::settings_load,
            commands::system::settings_save,
            // 开机自启（中转站重构阶段 7 · X7）：以注册表为准，不进设置文件。
            commands::system::autostart_status,
            commands::system::autostart_set,
            commands::backup::snapshot_list,
            commands::backup::snapshot_create,
            commands::backup::snapshot_restore,
            commands::backup::snapshot_remove,
            commands::system::progress_load,
            commands::system::progress_set,
            commands::install::upgrade_plan,
            commands::install::upgrade_execute,
            commands::install::update_status,
            // 应用自己的更新（0.25.3）。`update_install` 会让面板退出 —— 只能从更新弹窗点出来。
            commands::install::update_check,
            commands::install::claude_desktop_update_check,
            commands::install::claude_desktop_update_run,
            commands::install::update_skip,
            commands::install::update_install,
            commands::gate::killswitch_preview,
            commands::gate::killswitch_execute,
            commands::plugins::plugin_list,
            commands::plugins::plugin_start,
            commands::plugins::plugin_stop,
            commands::plugins::tavern_gpt_status,
            commands::plugins::tavern_gpt_token,
            commands::plugins::tavern_gpt_quota,
            commands::plugins::codex_quota,
            commands::plugins::tavern_gemini_status,
            commands::antigravity_native::tavern_antigravity_status,
            commands::antigravity_native::tavern_antigravity_save,
            commands::antigravity_native::tavern_antigravity_models,
            commands::antigravity_native::tavern_antigravity_token,
            commands::antigravity_native::tavern_antigravity_start,
            commands::antigravity_native::tavern_antigravity_stop,
            commands::plugins::tavern_gemini_token,
            commands::plugins::tavern_gemini_quota,
            commands::plugins::tavern_bridge_roleplay_test,
            commands::plugins::antigravity_ui_status,
            commands::plugins::antigravity_ui_start,
            commands::plugins::antigravity_ui_stop,
            commands::plugins::antigravity_ui_config_save,
            commands::plugins::antigravity_ui_rules,
            commands::plugins::antigravity_ui_rules_save,
            commands::plugins::antigravity_ui_rules_reset,
            commands::plugins::claude_zh_leftovers,
            commands::plugins::claude_zh_cleanup,
            commands::antigravity::antigravity_status,
            commands::antigravity::antigravity_running,
            commands::antigravity::antigravity_launch,
            commands::antigravity::antigravity_close,
            commands::antigravity::antigravity_install,
            commands::antigravity::antigravity_latest,
            commands::antigravity::antigravity_ide_create,
            commands::antigravity::antigravity_ide_select,
            commands::antigravity::antigravity_ide_archive,
            commands::antigravity::antigravity_account_attach,
            commands::antigravity::antigravity_hub_adopt,
            commands::antigravity::antigravity_hub_discard,
            commands::antigravity::antigravity_usage,
            commands::antigravity::antigravity_hub_quota,
            commands::antigravity::antigravity_account_quota,
            commands::antigravity::gemini_login,
            commands::antigravity::gemini_cli_install,
            commands::plugins::codex_egress_status,
            commands::plugins::codex_egress_config,
            commands::plugins::codex_egress_config_save,
            commands::plugins::codex_egress_start,
            commands::plugins::codex_egress_install,
            commands::plugins::codex_egress_stop,
            commands::plugins::tavern_config,
            commands::plugins::tavern_config_save,
            commands::plugins::tavern_bridge_health,
            commands::plugins::tavern_bridge_settings,
            commands::plugins::tavern_bridge_settings_save,
            commands::plugins::tavern_bridge_telemetry,
            commands::plugins::tavern_bridge_telemetry_clear,
            commands::plugins::tavern_bridge_call_detail,
            commands::plugins::tavern_locate,
            commands::plugins::tavern_assets,
            commands::plugins::tavern_backup,
            commands::plugins::tavern_backups,
            commands::plugins::tavern_restore,
            // 软件页托管 SillyTavern（2026-09-29）。`tavern_latest` 联网，只在使用者点了之后发。
            commands::plugins::tavern_setup_status,
            commands::plugins::tavern_latest,
            commands::plugins::tavern_install,
            commands::plugins::tavern_update,
            commands::plugins::tavern_uninstall,
            // 2026-09-29：软件页 SillyTavern 卡的版本（`tavern_releases` / `tavern_release` 联网，只在点了之后发）；
            // 账户页「酒馆」弹窗的控制台、角色卡 · 世界书 · 扩展（扩展的检查 / 更新 / 安装跑 git，联网）、回收站。
            commands::plugins::tavern_releases,
            commands::plugins::tavern_release,
            commands::plugins::tavern_swap_previous,
            commands::plugins::tavern_console,
            commands::plugins::tavern_characters,
            commands::plugins::tavern_character_detail,
            commands::plugins::tavern_character_thumbnail,
            commands::plugins::tavern_characters_import,
            commands::plugins::tavern_character_delete,
            commands::plugins::tavern_worlds,
            commands::plugins::tavern_world_detail,
            commands::plugins::tavern_worlds_import,
            commands::plugins::tavern_world_delete,
            commands::plugins::tavern_extensions,
            commands::plugins::tavern_extension_check,
            commands::plugins::tavern_extension_update,
            commands::plugins::tavern_extension_install,
            commands::plugins::tavern_extension_delete,
            commands::plugins::tavern_trash,
            commands::plugins::tavern_trash_restore,
            commands::plugins::tavern_trash_purge,
            commands::install::relocate_where,
            commands::install::relocate_probe,
            commands::install::relocate_run,
            commands::install::relocate_desktop_restore,
            commands::install::codex_desktop_move_settings,
            commands::install::codex_desktop_location,
            // 官方账户页 · 归档与恢复（round-1105-c）
            commands::codex_commands::codex_archived,
            commands::codex_commands::codex_restore,
            commands::antigravity::antigravity_archived,
            commands::antigravity::antigravity_restore,
            commands::accounts::account_credentials,
            commands::accounts::account_email_accept,
            commands::codex_commands::codex_official_refresh,
            commands::antigravity::antigravity_cli_quota,
        ]))
        .setup(|app| {
            use tauri::Manager;
            // 「界面该刷新了」在这里接上托盘。
            //
            // 装配点是全项目唯一同时认识 `app` 与 `tray` 的地方 ——
            // 让 `app::start_watchdog` 自己去调 `tray::refresh` 的话，
            // `app ↔ tray` 就是一对循环依赖（棘轮会当场报红）。
            {
                let handle = app.handle().clone();
                app.state::<AppState>()
                    .set_refresh_ui(std::sync::Arc::new(move || tray::refresh(&handle)));
            }
            // 冷启动：点 `qbgate://` 链接起的面板，链接是启动参数（阶段 5，导入链接）。界面挂上来时自己来取。
            commands::import_links::receive(app.handle(), &std::env::args().collect::<Vec<_>>());
            // 每次启动拉一轮官方价目。
            //
            // **后台跑，不挡启动**：拉不到就继续用内置快照（见
            // `station_refresh_prices`），面板照常打开。价目是「查套路」算真实
            // 倍率的分母，隔一阵子官方调一次价，不更新的话会把调价冤枉成造假。
            tauri::async_runtime::spawn(async {
                match commands::station::station_refresh_prices().await {
                    Ok(v) if v.live_models > 0 => {
                        audit::write(&format!("已更新官方价目：{} 个模型", v.live_models))
                    }
                    Ok(v) => {
                        for p in &v.problems {
                            audit::write(&format!("官方价目沿用内置快照：{p}"));
                        }
                    }
                    Err(e) => audit::write(&format!("官方价目更新失败，沿用内置快照：{e}")),
                }
            });
            // 上一次一键更新留下的安装包（0.25.3）。面板刚被安装包重新打开时它可能还在收尾、
            // 删不掉，那就等下一次启动。
            tauri::async_runtime::spawn_blocking(update::clean_leftovers);
            // 上次「先从列表移除、目录稍后归档」的槽位，启动时再挪一次。
            tauri::async_runtime::spawn_blocking(|| {
                let _ = qb_accounts::codex::retry_pending(&qb_accounts::codex::root());
                let _ = qb_accounts::antigravity::account::retry_pending(
                    &qb_accounts::antigravity::account::root(),
                );
            });
            if !startup::initialize(app.handle()).ready {
                if let Err(e) = tray::init(app.handle()) {
                    audit::write(&format!("托盘建立失败：{e}"));
                }
                // 启动恢复没过：开机自启也照常露面 —— 藏起来等于让使用者永远看不到要他处理的那件事。
                window::start(app.handle(), false);
                return Ok(());
            }
            #[cfg(windows)]
            for path in gate::targets::lockable() {
                if path.is_file() {
                    match acl::repair_legacy_null_dacl(&path) {
                        Ok(true) => {
                            audit::write(&format!("已修复已知旧版 NULL DACL：{}", path.display()))
                        }
                        Err(e) => audit::write(&format!("旧版权限修复失败：{e}")),
                        _ => {}
                    }
                }
            }
            // 启动时重建锁，等价于现有实现的 -Mode Check：
            // 宁可多锁一次，也不要因为上次异常退出而敞着。
            //
            // **但白名单为空时绝不上锁。** 那种情况通常是首次运行：
            // 锁上之后 open_authorized 一定过不了（IP 不可能在空名单里），
            // 用户就被自己的工具关在门外了。空名单 = 还没配置好，
            // 这时候什么都不做才是对的。
            // 先重建执行锁，再等待网卡切换；UAC 等待不能留下一扇无监督的门。
            let restore_lease = match gate::allowlist::read() {
                Ok(list) if !list.is_empty() => {
                    let _ = gate::lock_all();
                    true
                }
                _ => {
                    audit::write("白名单为空，启动时不上锁（首次运行请先添加当前 IP）");
                    false
                }
            };
            // 网卡切换先完成，再恢复租约/启动监督，避免启动时的短暂断网被误判。
            // 后台等待 UAC，窗口仍可打开；错误在 IP 纯净度中可见。
            let handle = app.handle().clone();
            tauri::async_runtime::spawn(async move {
                {
                    use tauri::Manager;
                    commands::ipv6::apply_on_start(&handle.state::<AppState>()).await;
                }
                if restore_lease {
                    // 关好门之后，再看上次退出时门是不是开着的。
                    //
                    // **顺序不能反。** 「先别关门等我查完 IP」会在查询的那几秒里
                    // 留一扇没人看着的门，而面板刚启动时恰恰最可能是上次崩溃 /
                    // 断电留下的场面。所以是「宁可多锁一次，再决定要不要开」。
                    //
                    // 不做这件事的代价，是使用者反复报的那个现象：面板一重启，
                    // 租约随进程没了，桌面端 Code 页从此开不了新会话
                    // （`Claude Code couldn't start`），而且**没有任何东西会去救** ——
                    // `watchdog::decide` 要求 `lease_held` 才会走 `ReclaimLease`。
                    let handle = handle.clone();
                    tauri::async_runtime::spawn(async move {
                        use tauri::Manager;
                        let st = handle.state::<AppState>();
                        if st
                            .gate
                            .manual_paused
                            .load(std::sync::atomic::Ordering::SeqCst)
                        {
                            return;
                        }
                        if let Some(mode) = gate::try_restore_lease(&st.gate).await {
                            app::start_watchdog(mode, &st, Some(handle.clone()));
                            tray::refresh(&handle);
                        }
                    });
                }
                {
                    use tauri::Manager;
                    app::start_watchdog(
                        gate::watchdog::WatchMode::Cli,
                        &handle.state::<AppState>(),
                        Some(handle.clone()),
                    );
                    // 旧 turn-state 入口已停用。遗留接管 marker 在启动时自动恢复，
                    // 避免该槽位继续连接上一次面板留下的失效端口；失败时保留手动恢复入口。
                    match usecase::turnstate_ops::disable() {
                        Ok(Some(t)) => audit::write(&format!(
                            "面板重启：上次的识别没有关闭，已自动关闭并恢复槽位「{}」的配置",
                            t.slot_label
                        )),
                        Ok(None) => {}
                        Err(e) => audit::write(&format!(
                            "面板重启：恢复旧 turn-state 接管配置失败，请到账户页「质量检查」中手动恢复：{e}"
                        )),
                    }
                    // 0.30.0：反重力 IDE 有激活槽位时，它的调试端口文件在槽位目录里 ——
                    // 启动时先告诉汉化引擎该去哪读，不然面板重启后「附加」找的还是默认那份的文件。
                    if let Err(e) = usecase::antigravity_ops::sync_ide_profile() {
                        audit::write(&format!("读反重力 IDE 槽位索引失败（汉化引擎会按默认资料目录找端口）：{e}"));
                    }
                    // 本机路由的设置（含备用名单）、自动选线排的顺序（开着时）、各软件的当前线路（2026-10-24 起落盘）装回去。
                    // 路由本身不在这里拉起（跟原来一样，「启动」/ 开启识别时才起）；
                    // 这一步只保证它起来之后接着用上次那条，而不是 503「还没选上游」。
                    if let Err(e) =
                        commands::station::restore_router_state(&handle.state::<AppState>())
                    {
                        audit::write(&format!(
                            "面板启动：没能把中转站的路由设置 / 上次选中的线路装回去（这次要重新选）：{e}"
                        ));
                    }
                    // 设置里开了「面板启动时拉起本机路由」（2026-10-27 使用者定的，默认关）才起。
                    if settings::load().start_router_on_launch {
                        commands::station::start_router_on_launch(&handle).await;
                    }
                    // 智能调度是**落盘的承诺**：上次开着的，这次起来要接着跑。
                    // 不接回去的话，使用者重启一次面板，调度就悄悄停了 ——
                    // 而界面上那个开关还是「开」的（它读的是同一张表）。
                    if commands::station::station_schedules()
                        .map(|all| all.iter().any(|s| s.enabled))
                        .unwrap_or(false)
                    {
                        commands::station::start_scheduler(
                            &handle.state::<AppState>(),
                            Some(handle.clone()),
                        );
                    }
                }
                // 启动对齐：把时区 / 区域格式对到出口 IP 的归属地。
                //
                // **后台跑，不挡启动。** 它要先查一次出口 IP（要联网），
                // 放在主线程上等于拿网络延迟给窗口出现的时间封顶。
                //
                // **放在就绪判定之后。** 首次运行、面板还没配置好时什么都不该做 ——
                // 那时读到的是默认值（时区对齐是开的），照做就会在使用者还没同意过
                // 任何事之前弹一个 UAC 去改系统时区。跟上面「白名单为空就不上锁」
                // 是同一条理由：还没配置好 = 现在什么都不做才是对的。
                //
                // 已经一致的机器上这里不产生任何动作（见 `locale_ops::decide` 的第一条），
                // 所以「默认开」不等于每次开面板都折腾一遍系统。每一项做没做、
                // 为什么没做，`align_on_start` 自己会写进审计日志。
                tauri::async_runtime::spawn(async {
                    if let Err(e) = usecase::locale_ops::align_on_start().await {
                        audit::write(&format!("启动对齐失败：{e}"));
                    }
                });
            });
            // 浏览器助手：配对过才恢复监听（端口沿用上次的）；没配对过不开任何端口。
            tauri::async_runtime::spawn(commands::browser_companion::resume_on_start(
                app.handle().clone(),
            ));
            // 托盘：不打开主窗口也能看状态、切账户、切中转站。
            // 建不起来不该让整个程序起不来 —— 有些精简版 Windows 没有
            // 通知区域，那时候面板本身仍然完全可用。
            if let Err(e) = tray::init(app.handle()) {
                audit::write(&format!("托盘建立失败（不影响面板使用）：{e}"));
            }
            // 开机自启（阶段 7 · X7）带着 `--autostart` 起来：不露面，只留托盘。托盘没建起来就照常露面。
            let silent = qb_platform::autostart::launched_by_autostart(std::env::args())
                && tray::available();
            window::start(app.handle(), silent);
            Ok(())
        })
        .build(tauri::generate_context!())
        .expect("启动 QB Gate 失败")
        .run(|_app, event| {
            // 轻量模式（阶段 7 · X7）把最后一个窗口关掉时，Tauri 默认会退出整个程序。
            // `code` 是 `None` 的只有这一种（「最后一个窗口关了」）；托盘的「退出」、一键更新走的是
            // `app.exit(…)`，带着退出码，照常退。托盘没建起来就不拦 —— 那时候关窗口本来就该退出。
            if let tauri::RunEvent::ExitRequested {
                code: None, api, ..
            } = &event
            {
                if tray::available() {
                    api.prevent_exit();
                    return;
                }
            }
            // **面板退出时把门关上。**
            //
            // 没有这一步的话：用户在租约期内关掉面板，claude.exe 上的
            // Deny ACE 就一直摘着，看门狗也随进程没了 —— 门开着，
            // 而且没有任何东西在看。这跟「跑起来之后出口 IP 悄悄变了」
            // 是同一类风险，只是触发方式变成了「关掉了面板」。
            //
            // 启动时那段注释写的是「宁可多锁一次，也不要因为上次异常退出
            // 而敞着」——那是在给这个洞打补丁。现在正常退出这条路自己堵上了，
            // 启动时那道保险仍然留着（应对崩溃 / 断电）。
            //
            // 已经在跑的进程不受影响（Windows 不会因为加了 Deny ACE 就杀掉
            // 已加载的映像），挡住的是**下一次启动**。
            if matches!(event, tauri::RunEvent::Exit) {
                // 先告诉连着的浏览器「面板下线」（插件据此拦住受保护的网站并说明原因），再重锁。
                commands::browser_companion::stop_on_exit();
                if readiness::status().ready {
                    match gate::lock_all() {
                        Ok(n) => audit::write(&format!("面板退出，已重新上锁 {n} 个可执行文件")),
                        Err(e) => audit::write(&format!("面板退出时重锁失败：{e}")),
                    }
                }
                // 一键更新（0.25.3）：核过的安装包在**重锁之后**才启动。反过来的话，
                // 安装包（被动模式）会把还没退完的面板直接结束，上面这段重锁就跑不到了。
                // 顺序有测试钉着（`update::tests`）。
                update::launch_pending();
            }
        });
}
