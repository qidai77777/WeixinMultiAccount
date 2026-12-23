//! WeixinMultiAccount（微信多开）· 微信 4.x 多账号管理器。
//!
//! 模块划分：
//! - `config`   配置与日志
//! - `weixin`   微信 4.x 内置档案
//! - `win`      进程、窗口、句柄、版本
//! - `patch`    特征码、PE、规则、缓存、开关
//! - `account`  账号扫描、登录、共存
//! - `login_cfg` 登录配置快照（备份 / 还原）
//! - `commands` 前端唯一入口

mod account;
mod commands;
mod config;
mod error;
mod login_cfg;
mod patch;
#[cfg(test)]
mod probe;
mod profile;
mod state;
mod util;
mod weixin;
mod win;

use tauri::Manager;

pub fn run() {
    env_logger::Builder::from_env(env_logger::Env::default().default_filter_or("info")).init();

    tauri::Builder::default()
        .manage(state::AppState::new())
        .setup(|app| {
            if let Some(window) = app.get_webview_window("main") {
                let _ = window.set_title("微信多开");
            }
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            commands::bootstrap,
            commands::dashboard,
            commands::detect_paths,
            commands::save_path,
            commands::check_path,
            commands::save_setting,
            commands::save_global,
            commands::get_accounts,
            commands::account_avatar,
            commands::update_account,
            commands::delete_account,
            commands::reset_account,
            commands::scan_patches,
            commands::get_patch_status,
            commands::toggle_patch,
            commands::set_channel_enabled,
            commands::create_coexist,
            commands::delete_coexist,
            commands::rebuild_coexist,
            commands::kill_mutex,
            commands::login_accounts,
            commands::quit_account,
            commands::switch_window,
            commands::fetch_login_size,
            commands::open_config_dir,
            commands::open_dll_dir,
            commands::open_install_dir,
            commands::open_data_dir,
            commands::open_log_dir,
            commands::open_user_dir,
            commands::open_path,
            commands::read_log,
            commands::log_path,
            commands::win_minimize,
            commands::win_toggle_maximize,
            commands::win_close,
        ])
        .run(tauri::generate_context!())
        .expect("启动 Tauri 应用失败");
}
