mod commands;
mod core;
mod db;
mod error;
mod mini;
mod platform;
mod settings;
mod state;
mod data_root;
mod sync;

use tauri::menu::{Menu, MenuItem};
use tauri::tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};
use tauri::{AppHandle, Manager};

use state::AppState;

pub fn run() {
    tauri::Builder::default()
        // 单实例插件必须最先注册：第二次启动时聚焦已有窗口。
        .plugin(tauri_plugin_single_instance::init(|app, _args, _cwd| {
            show_main_window(app);
        }))
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_global_shortcut::Builder::new().build())
        // 主窗口与迷你窗口都常驻隐藏：关闭请求只收起，不销毁 WebView。
        // 这样托盘「显示主窗口」始终能找到 `main`，无需在菜单回调里重建窗口。
        .on_window_event(|window, event| {
            if let tauri::WindowEvent::Resized(size) = event {
                if window.label() == mini::MINI_LABEL {
                    mini::schedule_window_size_save(window.app_handle(), size.width, size.height);
                }
                return;
            }
            if let tauri::WindowEvent::CloseRequested { api, .. } = event {
                if matches!(window.label(), "main" | mini::MINI_LABEL) {
                    api.prevent_close();
                    if window.label() == mini::MINI_LABEL {
                        mini::flush_pending_window_size(window.app_handle());
                    }
                    if let Err(err) = window.hide() {
                        eprintln!("[MemeDock] 隐藏窗口 {} 失败：{err}", window.label());
                    } else if window.label() == mini::MINI_LABEL {
                        mini::notify_mini_hidden(window.app_handle());
                    }
                }
            }
        })
        .setup(|app| {
            let app_data_dir = app.path().app_data_dir()?;
            let config_dir = app.path().app_config_dir()?;
            let config_file = config_dir.join(data_root::CONFIG_FILE_NAME);
            // 默认数据目录 = <exe 同级>/MemeDockData；自定义目录指针保存在 config.json。
            let data_root_path = data_root::resolve_initial_root(&config_file, &app_data_dir)?;
            let conn = db::open(&data_root_path.join("library.db"))?;
            // 仅一次性把旧库的 QQ 个人收藏原图纳入默认监听；其余旧来源保持关闭，由用户在 QQ 同步面板选择。
            match sync::auto_sync::backfill_legacy_personal_original_watch(&conn) {
                Ok(count) if count > 0 => eprintln!("[MemeDock] 已为旧库 {count} 个 QQ个人收藏 原图来源启用后台自动增量"),
                Ok(_) => {}
                Err(err) => eprintln!("[MemeDock] 旧库自动监听默认值回填失败（不影响手动同步）：{err}"),
            }
            app.manage(AppState::new(conn, data_root_path.clone(), config_file));
            app.manage(mini::MiniState::new());
            app.manage(commands::library_transfer_cmd::OutputOperationRegistry::default());
            // 运行时再显式授权 data_root 下两个目录，与 tauri.conf.json 的静态 scope 双重收窄。
            let scope = app.asset_protocol_scope();
            let _ = scope.allow_directory(&data_root_path.join("thumbs"), true);
            let _ = scope.allow_directory(&data_root_path.join("library"), true);
            // 淘金池缩略图与已登记启用的只读缓存桶目录：只按明确路径放行，不放行盘符。
            commands::sticker_cmd::allow_pool_asset_directories(app.handle(), &data_root_path);
            setup_tray(app.handle())?;
            // 快捷键注册放在托盘之后：若被占用，冲突提示可以同时更新托盘 tooltip 并弹警告框。
            mini::register_global_shortcut(app.handle());
            // 启动完成约 4 秒后仅对已启用的 auto_watch 源静默增量扫描一次。
            sync::auto_sync::start_auto_sync(app.handle().clone());
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            commands::sticker_cmd::import_files,
            commands::sticker_cmd::import_folder,
            commands::sticker_cmd::import_dropped_files,
            commands::sticker_cmd::search_stickers,
            commands::sticker_cmd::get_library_stats,
            commands::sticker_cmd::list_categories,
            commands::sticker_cmd::upsert_category,
            commands::sticker_cmd::delete_category,
            commands::sticker_cmd::reorder_categories,
            commands::sticker_cmd::list_tags,
            commands::sticker_cmd::upsert_tag,
            commands::sticker_cmd::delete_tag,
            commands::sticker_cmd::reorder_tags,
            commands::sticker_cmd::get_sticker_detail,
            commands::sticker_cmd::update_sticker,
            commands::sticker_cmd::batch_update_stickers,
            commands::sticker_cmd::delete_stickers,
            commands::sticker_cmd::restore_stickers,
            commands::sticker_cmd::reveal_in_explorer,
            commands::sticker_cmd::copy_sticker_to_clipboard,
            commands::sticker_cmd::preview_pinyin,
            commands::sticker_cmd::probe_qq_sources,
            commands::sticker_cmd::sync_qq_directories,
            commands::sticker_cmd::preview_qq_reclassify,
            commands::sticker_cmd::apply_qq_reclassify,
            commands::sticker_cmd::list_sync_logs,
            commands::sticker_cmd::list_sync_sources,
            commands::sticker_cmd::update_sync_source,
            commands::sticker_cmd::sync_enabled_qq_sources,
            commands::sticker_cmd::list_cache_pool_items,
            commands::sticker_cmd::ensure_pool_thumbs,
            commands::sticker_cmd::promote_pool_items,
            commands::sticker_cmd::toggle_pool_favorite,
            commands::sticker_cmd::toggle_pool_category,
            commands::sticker_cmd::tag_pool_items,
            commands::sticker_cmd::ignore_pool_items,
            commands::sticker_cmd::restore_pool_items,
            commands::sticker_cmd::cleanup_missing_pool_items,
            commands::sticker_cmd::preview_qq_slimming,
            commands::sticker_cmd::apply_qq_slimming,
            commands::data_root_cmd::probe_data_root,
            commands::data_root_cmd::change_data_root,
            commands::mini_cmd::get_mini_bootstrap,
            commands::mini_cmd::toggle_mini_pin,
            commands::mini_cmd::hide_mini,
            commands::mini_cmd::show_main_window,
            commands::mini_cmd::use_sticker,
            commands::mini_cmd::use_pool_item,
            commands::mini_cmd::update_mini_settings,
            commands::mini_cmd::check_mini_blur_hide,
            commands::mini_cmd::get_browse_state,
            commands::mini_cmd::save_browse_state,
            commands::mini_cmd::apply_mini_window_size,
            commands::mini_cmd::flush_mini_window_size,
            commands::mini_cmd::get_library_revision,
            commands::library_transfer_cmd::preview_library_export,
            commands::library_transfer_cmd::start_library_export,
            commands::library_transfer_cmd::start_library_backup,
            commands::library_transfer_cmd::cancel_library_operation,
            commands::library_transfer_cmd::open_output_directory,
        ])
        .run(tauri::generate_context!())
        .expect("MemeDock 启动失败");
}

pub(crate) fn show_main_window(app: &AppHandle) {
    let Some(window) = app.get_webview_window("main") else {
        eprintln!("[MemeDock] 无法显示主窗口：未找到 label=main 的窗口");
        return;
    };
    // 先恢复（取消最小化）再显示，最后请求焦点；每一步失败都留日志，不静默吞错。
    if let Err(err) = window.unminimize() {
        eprintln!("[MemeDock] 恢复主窗口失败：{err}");
    }
    if let Err(err) = window.show() {
        eprintln!("[MemeDock] 显示主窗口失败：{err}");
    }
    if let Err(err) = window.set_focus() {
        eprintln!("[MemeDock] 聚焦主窗口失败：{err}");
    }
}

/// 托盘：保留 M1 的左键显示主窗口；右键菜单可呼出迷你窗口、显示主窗口或退出。
fn setup_tray(app: &AppHandle) -> tauri::Result<()> {
    let mini_item = MenuItem::with_id(app, "tray-mini", "显示迷你窗口", true, None::<&str>)?;
    let show_item = MenuItem::with_id(app, "tray-show", "显示主窗口", true, None::<&str>)?;
    let quit_item = MenuItem::with_id(app, "tray-quit", "退出 MemeDock", true, None::<&str>)?;
    let menu = Menu::with_items(app, &[&mini_item, &show_item, &quit_item])?;

    let mut builder = TrayIconBuilder::with_id(mini::TRAY_ID)
        .tooltip("MemeDock — 表情库")
        .menu(&menu)
        .show_menu_on_left_click(false)
        .on_menu_event(|app, event| match event.id().as_ref() {
            "tray-mini" => mini::open_mini(app),
            "tray-show" => show_main_window(app),
            "tray-quit" => {
                mini::flush_pending_window_size(app);
                app.exit(0);
            }
            _ => {}
        })
        .on_tray_icon_event(|tray, event| {
            if let TrayIconEvent::Click {
                button: MouseButton::Left,
                button_state: MouseButtonState::Up,
                ..
            } = event
            {
                show_main_window(tray.app_handle());
            }
        });

    if let Some(icon) = app.default_window_icon() {
        builder = builder.icon(icon.clone());
    }
    builder.build(app)?;
    Ok(())
}
