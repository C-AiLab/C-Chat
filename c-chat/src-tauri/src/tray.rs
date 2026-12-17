//! 卡 F：后台常驻。
//!
//! 关窗口不等于退出。这个应用在线的时候才叫在线：iroh 的连接、群里的回执、
//! 助手的定时任务，全都挂在进程还活着这件事上。所以点右上角的叉，应该是把
//! 窗口收进托盘，而不是把整台"服务器"关掉。
//!
//! 三件事：
//!
//!   1. `CloseRequested` 拦下来 → 隐藏窗口，进程留着；
//!   2. 托盘菜单里能看见这个行为，并且能关掉（有人要的就是"叉掉就退出"）；
//!   3. 左键点托盘图标把窗口叫回来 —— 收起来的东西必须有个明显的方式拿回来。
//!
//! 设置键 `close_to_tray` 默认关。叉掉就是退出 —— 默认行为必须是一个人闭着
//! 眼睛也知道的那个。想常驻的人（比如装了靠定时任务干活的插件）自己开一次，
//! 或者点插件在设置页递的那句建议。
//!
//! 它不是导出项：`config_portability` 只带白名单里的三个键，这份"这台机器
//! 怎么用窗口"的偏好留在本机。

use tauri::menu::{CheckMenuItem, Menu, MenuItem, PredefinedMenuItem};
use tauri::tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};
use tauri::{Manager, Runtime, WindowEvent};

use crate::db::Database;

/// 关窗口时驻留托盘。只有 `"1"` / `"true"` 算开，缺省与其它任何值都算关。
pub const SETTING: &str = "close_to_tray";

const TRAY_ID: &str = "cc-main";
const RESIDE_ID: &str = "reside";

/// 菜单里那一项。设置页改的也是它，所以两边永远同步。
static RESIDE_ITEM: std::sync::OnceLock<CheckMenuItem<tauri::Wry>> = std::sync::OnceLock::new();

pub fn enabled(db: &Database) -> bool {
    // 只认两个明确的"开"。空串、缺失、`"0"`、以及任何看不懂的值都是关：
    // 一个读不懂的开关不该替用户把进程留在后台。
    matches!(
        crate::user::get_setting(db, SETTING).as_deref(),
        Some("1") | Some("true")
    )
}

pub fn set_enabled(db: &Database, on: bool) {
    let _ = crate::user::set_setting(db, SETTING, if on { "1" } else { "0" });
}

fn resident_tip(on: bool) -> &'static str {
    if on {
        "C-Chat（关窗后驻留）"
    } else {
        "C-Chat"
    }
}

fn show_main<R: Runtime>(app: &tauri::AppHandle<R>) {
    if let Some(w) = app.get_webview_window("main") {
        let _ = w.show();
        let _ = w.unminimize();
        let _ = w.set_focus();
    }
}

/// 当前账户的设置表。托盘与窗口事件都在 GUI 线程上，一次 SQLite 读取足够便宜。
fn setting_now<R: Runtime>(app: &tauri::AppHandle<R>) -> Option<bool> {
    app.try_state::<std::sync::Arc<crate::account::AccountManager>>()
        .map(|mgr| enabled(&mgr.current().db))
}

/// 托盘图标 + 菜单。菜单是这件事的说明书：能不能关窗退出，一眼可见。
pub fn build(app: &tauri::AppHandle) -> Result<(), String> {
    let show = MenuItem::with_id(app, "show", "显示主窗口", true, None::<&str>)
        .map_err(|e| e.to_string())?;
    let reside = CheckMenuItem::with_id(
        app,
        RESIDE_ID,
        "关闭窗口时驻留后台",
        true,
        setting_now(app).unwrap_or(false),
        None::<&str>,
    )
    .map_err(|e| e.to_string())?;
    let quit = MenuItem::with_id(app, "quit", "退出 C-Chat", true, None::<&str>)
        .map_err(|e| e.to_string())?;
    let sep = PredefinedMenuItem::separator(app).map_err(|e| e.to_string())?;
    let menu = Menu::with_items(app, &[&show, &reside, &sep, &quit]).map_err(|e| e.to_string())?;

    let icon = app
        .default_window_icon()
        .cloned()
        .ok_or_else(|| "default window icon unavailable".to_string())?;

    // 菜单项的勾要能从设置页那边改：托盘接口没有 menu 的 getter，所以把这一项
    // 自己留住。桌面端只有一种 runtime，静态槽不必泛型。
    let _ = RESIDE_ITEM.set(reside.clone());

    TrayIconBuilder::with_id(TRAY_ID)
        .icon(icon)
        .tooltip(resident_tip(setting_now(app).unwrap_or(false)))
        .menu(&menu)
        .show_menu_on_left_click(false)
        .on_tray_icon_event(|tray, event| {
            // 左键是"把它叫回来"，右键才是菜单。收进托盘后没人愿意先想菜单在哪。
            if let TrayIconEvent::Click {
                button: MouseButton::Left,
                button_state: MouseButtonState::Up,
                ..
            } = event
            {
                show_main(tray.app_handle());
            }
        })
        .on_menu_event(move |app, event| match event.id().as_ref() {
            "show" => show_main(app),
            RESIDE_ID => {
                if let Some(mgr) = app.try_state::<std::sync::Arc<crate::account::AccountManager>>() {
                    let state = mgr.current();
                    let now = !enabled(&state.db);
                    set_enabled(&state.db, now);
                    if let Some(tray) = app.tray_by_id(TRAY_ID) {
                        let _ = tray.set_tooltip(Some(resident_tip(now)));
                    }
                }
            }
            "quit" => app.exit(0),
            _ => {}
        })
        .build(app)
        .map_err(|e| e.to_string())?;
    Ok(())
}

/// 窗口事件：拦下关闭，藏起来。
///
/// 只在"驻留"开着的时候拦。关掉这个设置之后，叉就是叉 —— 一个不允许用户
/// 退出的程序不是常驻，是赖着不走。
pub fn on_window_event<R: Runtime>(window: &tauri::Window<R>, event: &WindowEvent) {
    if let WindowEvent::CloseRequested { api, .. } = event {
        let app = window.app_handle();
        if setting_now(app).unwrap_or(false) {
            api.prevent_close();
            let _ = window.hide();
        }
    }
}

/// Reflect the total unread count in the tray tooltip.
pub fn set_unread<R: Runtime>(app: &tauri::AppHandle<R>, count: u32) {
    if let Some(tray) = app.tray_by_id(TRAY_ID) {
        let resident = setting_now(app).unwrap_or(false);
        let tip = if count > 0 {
            format!("C-Chat ({count} 条未读){}", if resident { "（关窗后驻留）" } else { "" })
        } else {
            resident_tip(resident).to_string()
        };
        let _ = tray.set_tooltip(Some(&tip));
    }
}

/// 前端把设置改了之后，让托盘菜单的勾跟着变（两边读同一张表，这里只补界面）。
pub fn sync_menu<R: Runtime>(app: &tauri::AppHandle<R>, on: bool) {
    if let Some(tray) = app.tray_by_id(TRAY_ID) {
        let _ = tray.set_tooltip(Some(resident_tip(on)));
    }
    // 勾选状态也得跟着走：菜单里的勾是"现在是不是这样"的唯一可见答案。
    if let Some(item) = RESIDE_ITEM.get() {
        let _ = item.set_checked(on);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn db() -> Database {
        let dir = std::env::temp_dir().join(format!("cchat-tray-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        Database::init(&dir.join("data.db")).unwrap()
    }

    #[test]
    fn residency_is_off_until_the_user_turns_it_on() {
        let db = db();
        assert!(!enabled(&db), "默认不驻留：叉就是退出");
        set_enabled(&db, true);
        assert!(enabled(&db));
        set_enabled(&db, false);
        assert!(!enabled(&db));
    }

    #[test]
    fn only_an_explicit_yes_counts_as_resident() {
        let db = db();
        for raw in ["1", "true"] {
            crate::user::set_setting(&db, SETTING, raw);
            assert!(enabled(&db), "{raw} should mean on");
        }
        // 缺失之外的一切都是关：空串、`0`、看不清的字。
        for raw in ["0", "", "false", "maybe", " 1 "] {
            crate::user::set_setting(&db, SETTING, raw);
            assert!(!enabled(&db), "{raw:?} should mean off");
        }
    }
}
