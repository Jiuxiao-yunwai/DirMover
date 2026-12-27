use crate::{
    error::{AppError, AppResult},
    models::{
        FolderRow, FolderUsagePoint, LinkRow, ScanPage, ScanProgress, ScanQuery, TaskDescriptor,
        TaskEvent, TaskKind,
    },
    services::scanner,
    state::AppState,
    tasks::{CancellationFlag, ProgressThrottle},
};
use std::{
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    time::Instant,
};
use tauri::{State, ipc::Channel};
use uuid::Uuid;

#[tauri::command]
pub async fn list_child_folders(
    path: String,
    state: State<'_, AppState>,
) -> AppResult<Vec<FolderRow>> {
    let storage = state.storage().clone();
    tauri::async_runtime::spawn_blocking(move || {
        let mut rows = scanner::list_child_folders(Path::new(&path), &CancellationFlag::new())?;
        scanner::label_links(&mut rows, &storage.load_moves()?);
        Ok(rows)
    })
    .await
    .map_err(|error| AppError::Task(format!("目录预览任务异常结束：{error}")))?
}

#[tauri::command]
pub fn start_scan(
    root: String,
    force: bool,
    on_event: Channel<TaskEvent>,
    state: State<'_, AppState>,
) -> AppResult<TaskDescriptor> {
    let normalized = PathBuf::from(&root).to_string_lossy().into_owned();
    if !force && let Some(snapshot) = state.find_scan_by_root(&normalized)? {
        let (task, _) = state
            .tasks()
            .start(TaskKind::Scan, "cache", "正在读取扫描缓存…")?;
        let completed = state.tasks().complete(
            task.id,
            Some(snapshot.snapshot.id),
            "已加载本次运行的扫描缓存。",
        )?;
        let _ = on_event.send(TaskEvent::Completed {
            task: completed.clone(),
            summary: "已加载本次运行的扫描缓存。".to_string(),
        });
        return Ok(completed);
    }

    let generation = state.scan_generation()?;
    let (task, cancellation) = state
        .tasks()
        .start(TaskKind::Scan, "prepare", "正在准备扫描…")?;
    let task_id = task.id;
    let state = state.inner().clone();
    tauri::async_runtime::spawn_blocking(move || {
        let last_emitted = Arc::new(Mutex::new(ProgressThrottle::default()));
        let event_state = state.clone();
        let event_channel = on_event.clone();
        let event_throttle = last_emitted.clone();
        let progress = move |update: ScanProgress| {
            let should_emit = event_throttle
                .lock()
                .map(|mut last| last.allows(&update, Instant::now()))
                .unwrap_or(false);
            if should_emit
                && let Ok(task) = event_state.tasks().update(
                    task_id,
                    update.percentage,
                    update.phase,
                    update.message,
                )
            {
                let _ = event_channel.send(TaskEvent::Progress { task });
            }
        };

        let result = state.storage().load_moves().and_then(|moves| {
            scanner::scan_children(Path::new(&root), &moves, &cancellation, &progress)
        });
        match result {
            Ok(snapshot) => {
                let summary = format!(
                    "扫描完成（{}）：{} 个一级文件夹",
                    snapshot.engine,
                    snapshot.folders.len()
                );
                let result_id = snapshot.id;
                let store_result = state.publish_scan(snapshot, generation);
                match store_result {
                    Ok(_) => {
                        if let Ok(task) = state.tasks().complete(task_id, Some(result_id), &summary)
                        {
                            let _ = on_event.send(TaskEvent::Completed { task, summary });
                        }
                    }
                    Err(error) => emit_failure(&state, task_id, &on_event, error),
                }
            }
            Err(AppError::Cancelled) => {
                if let Ok(task) = state.tasks().cancelled(task_id) {
                    let _ = on_event.send(TaskEvent::Cancelled { task });
                }
            }
            Err(error) => emit_failure(&state, task_id, &on_event, error),
        }
    });
    Ok(task)
}

#[tauri::command]
pub fn cancel_task(task_id: Uuid, state: State<'_, AppState>) -> AppResult<TaskDescriptor> {
    state.tasks().cancel(task_id)
}

#[tauri::command]
pub fn get_task(task_id: Uuid, state: State<'_, AppState>) -> AppResult<TaskDescriptor> {
    state.tasks().get(task_id)
}

#[tauri::command]
pub async fn query_scan_result(
    result_id: Uuid,
    query: ScanQuery,
    state: State<'_, AppState>,
) -> AppResult<ScanPage> {
    let snapshot = state.scan(result_id)?;
    tauri::async_runtime::spawn_blocking(move || snapshot.page(query))
        .await
        .map_err(|error| AppError::Task(format!("扫描结果查询异常结束：{error}")))?
}

#[tauri::command]
pub async fn folder_usage_history(
    path: String,
    state: State<'_, AppState>,
) -> AppResult<Vec<FolderUsagePoint>> {
    let storage = state.storage().clone();
    tauri::async_runtime::spawn_blocking(move || storage.folder_usage_history(Path::new(&path)))
        .await
        .map_err(|error| AppError::Task(format!("读取占用曲线失败：{error}")))?
}

#[tauri::command]
pub async fn detect_links(root: String, state: State<'_, AppState>) -> AppResult<Vec<LinkRow>> {
    let state = state.inner().clone();
    tauri::async_runtime::spawn_blocking(move || {
        let links = scanner::find_links(Path::new(&root), &CancellationFlag::new())?;
        state
            .storage()
            .replace_links_for_root(Path::new(&root), &links)?;
        Ok(links)
    })
    .await
    .map_err(|error| AppError::Task(format!("链接检测任务异常结束：{error}")))?
}

fn emit_failure(state: &AppState, task_id: Uuid, channel: &Channel<TaskEvent>, error: AppError) {
    if let Ok(task) = state.tasks().fail(task_id, error.to_string()) {
        let _ = channel.send(TaskEvent::Failed {
            task,
            code: error.code().to_string(),
            message: error.to_string(),
            recoverable: error.recoverable(),
        });
    }
}
