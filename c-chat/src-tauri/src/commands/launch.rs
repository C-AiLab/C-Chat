//! 卡 K：外部程序的 IPC 面。
//!
//! 六个动词，全部只对**用户登记的**程序生效：
//!
//!   - `launch_targets`  列表 + 最近一次结果
//!   - `launch_pick`     打开系统文件选择器，只挑 `.exe`（取消返回 null）
//!   - `launch_add`      登记（路径来自上一步）
//!   - `launch_remove`   移除
//!   - `launch_run`      运行（先落一条运行记录，再起进程，退出写回）
//!   - `launch_stop`     连子进程树一起停
//!   - `launch_state`    面板轮询用：在跑的 + 最近几次
//!   - `launch_log`      某次运行的日志尾巴
//!
//! 插件没有对应动词，也不会拿到这些命令的入口：它们只在前端设置页和侧边栏
//! 面板里被调用。这是"宿主动词"的意思——能力在宿主，不在包。

use std::path::PathBuf;
use std::sync::Arc;

use tauri::State;

use crate::account::AccountManager;
use crate::launch::{self, RunRow, Target};

#[derive(serde::Serialize)]
pub struct LaunchState {
    pub targets: Vec<Target>,
    pub runs: Vec<RunRow>,
}

#[tauri::command]
pub fn launch_targets(mgr: State<'_, Arc<AccountManager>>) -> Vec<Target> {
    launch::targets(&mgr.current().db)
}

/// 选一个可执行文件。返回绝对路径与建议名字；取消就是 None，不算错误。
#[tauri::command]
pub async fn launch_pick(
    app: tauri::AppHandle,
    _mgr: State<'_, Arc<AccountManager>>,
) -> Result<Option<serde_json::Value>, String> {
    let picked = tauri::async_runtime::spawn_blocking(move || {
        use tauri_plugin_dialog::DialogExt;
        app.dialog()
            .file()
            .set_title("选择一个要启动的程序")
            .add_filter("Windows 程序", &["exe"])
            .blocking_pick_file()
    })
    .await
    .map_err(|e| format!("文件对话框不可用：{e}"))?;

    let Some(path) = picked else {
        return Ok(None);
    };
    let path = path
        .into_path()
        .map_err(|e| format!("对话框没有返回路径：{e}"))?;
    let name = path
        .file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_default();
    Ok(Some(serde_json::json!({
        "path": path.display().to_string(),
        "name": name,
    })))
}

#[tauri::command]
pub fn launch_add(
    mgr: State<'_, Arc<AccountManager>>,
    name: String,
    path: String,
    args: Option<Vec<String>>,
) -> Result<Vec<Target>, String> {
    let state = mgr.current();
    launch::add(&state.db, &name, &path, args.unwrap_or_default())?;
    Ok(launch::targets(&state.db))
}

#[tauri::command]
pub fn launch_remove(
    mgr: State<'_, Arc<AccountManager>>,
    id: i64,
) -> Result<Vec<Target>, String> {
    let state = mgr.current();
    launch::remove(&state.db, id)?;
    Ok(launch::targets(&state.db))
}

/// 运行。返回新的 run_id；前端据此轮询 `launch_log`。
///
/// 进程退出是在后台线程里记的：这里必须立刻返回，否则一个跑了三小时的游戏
/// 会把 IPC 那句 await 挂三小时。
#[tauri::command]
pub fn launch_run(mgr: State<'_, Arc<AccountManager>>, id: i64) -> Result<i64, String> {
    let state = mgr.current();
    let plan = launch::prepare(&state.db, id)?;
    let run_id = launch::record_start(&state.db, id, &plan)?;
    let log = launch::log_path(&state.data_dir, run_id);
    let running = launch::spawn(&plan, &log)?;
    launch::record_pid(&state.db, run_id, running.pid, &log);

    let watcher = state.clone();
    std::thread::spawn(move || {
        let code = running.wait();
        launch::record_exit(&watcher.db, run_id, code);
    });
    Ok(run_id)
}

#[tauri::command]
pub fn launch_stop(run_id: i64) -> Result<(), String> {
    launch::stop(run_id)
}

#[tauri::command]
pub fn launch_state(mgr: State<'_, Arc<AccountManager>>) -> LaunchState {
    let state = mgr.current();
    LaunchState {
        targets: launch::targets(&state.db),
        runs: launch::runs(&state.db, 12),
    }
}

#[tauri::command]
pub fn launch_log(
    mgr: State<'_, Arc<AccountManager>>,
    run_id: i64,
    lines: Option<usize>,
) -> String {
    let state = mgr.current();
    let tail = lines.unwrap_or(200);
    launch::log_tail(&launch::log_path(&state.data_dir, run_id), tail)
}

/// 设置页里「打开日志目录」用。返回值是给用户复制的路径，不是给插件的句柄。
#[tauri::command]
pub fn launch_log_dir(mgr: State<'_, Arc<AccountManager>>) -> String {
    let dir: PathBuf = mgr.current().data_dir.join("launch-logs");
    let _ = std::fs::create_dir_all(&dir);
    dir.display().to_string()
}
