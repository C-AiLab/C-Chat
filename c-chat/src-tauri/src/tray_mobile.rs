//! 卡 F 在手机上的空实现。
//!
//! 托盘、关窗驻留都是桌面窗口管理器才有的概念：手机上一个应用退到后台由
//! 系统接管生命周期，没有"收进托盘"这回事。这里保留同名接口，让共享代码
//! （`commands::set_close_to_tray`、`lib.rs` 的启动流程）不必到处写平台分支；
//! 所有调用都是无副作用的空操作，设置项本身照常存进数据库但不起作用。

use crate::db::Database;

pub const SETTING: &str = "close_to_tray";

pub fn enabled(_db: &Database) -> bool {
    false
}

pub fn set_enabled(_db: &Database, _on: bool) {}

pub fn build(_app: &tauri::AppHandle) -> Result<(), String> {
    Ok(())
}

pub fn sync_menu<R: tauri::Runtime>(_app: &tauri::AppHandle<R>, _on: bool) {}

pub fn set_unread<R: tauri::Runtime>(_app: &tauri::AppHandle<R>, _count: u32) {}
