#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

// Desktop binary entry. Everything lives in the library crate so Tauri's
// mobile targets (iOS / Android) can link the same code through
// `c_chat_lib::run` (`#[tauri::mobile_entry_point]`) instead of a second
// binary. The desktop-only `--validate-extension` switch and automatic exit
// codes are handled by `run_desktop`.
fn main() {
    c_chat_lib::run_desktop();
}
