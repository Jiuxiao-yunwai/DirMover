use crate::{
    error::{AppError, AppResult},
    models::{
        MigrationRequest, MoveRow, ScanProgress, TaskDescriptor, TaskEvent, TaskKind, TaskState,
    },
    services::migration::{self, repair},
    state::AppState,
    tasks::ProgressThrottle,
};
use std::{
    collections::HashSet,
    path::Path,
    sync::{Arc, Mutex},
    time::Instant,
};
use tauri::{State, ipc::Channel};
use uuid::Uuid;

#[derive(serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SpaceEstimate {
    source: crate::models::DriveInfo,
    target: crate::models::DriveInfo,
    released_bytes: u64,
    required_bytes: u64,
    reserve_bytes: u64,
}

#[tauri::command]
pub async fn estimate_migration(
    request: MigrationRequest,
    record_id: Option<Uuid>,
    state: State<'_, AppState>,
) -> AppResult<SpaceEstimate> {
    let storage = state.storage().clone();
    tauri::async_runtime::spawn_blocking(move || {
        let source = Path::new(&request.source);
        let target = Path::new(&request.destination);
        if let Some(id) = record_id {
            migration::validate_relocation(&storage, id, source, target)?;
        } else {
            migration::validate_move(&storage, source, target)?;
        }
        let unit = crate::platform::allocation_unit(target)?;
        let (released_bytes, required_bytes) =
            crate::services::scanner::estimate_space(source, unit)?;
        let target_drive = crate::platform::drive_info(target)?;
        migration::check_capacity(&target_drive.root, target_drive.free_bytes, required_bytes)?;
        Ok(SpaceEstimate {
            source: crate::platform::drive_info(source)?,
            target: target_drive,
            released_bytes,
            required_bytes,
            reserve_bytes: migration::RESERVED_FREE_SPACE,
        })
    })
    .await
    .map_err(|error| AppError::Task(format!("空间估算异常结束：{error}")))?
}

#[tauri::command]
pub async fn detect_file_usage(path: String) -> AppResult<crate::services::scanner::FileUsage> {
    tauri::async_runtime::spawn_blocking(move || {
        crate::services::scanner::file_usage(Path::new(&path))
    })
    .await
    .map_err(|error| AppError::Task(format!("文件占用检测异常结束：{error}")))?
}

#[tauri::command]
pub async fn measure_move(record_id: Uuid, state: State<'_, AppState>) -> AppResult<u64> {
    let state = state.inner().clone();
    tauri::async_runtime::spawn_blocking(move || {
        let record = state
            .storage()
            .load_moves()?
            .into_iter()
            .find(|r| r.id == record_id)
            .ok_or_else(|| AppError::NotFound("迁移记录不存在。".into()))?;
        let target = Path::new(&record.destination);
        if !migration::is_active(&record) || crate::platform::is_reparse_point(target)? {
            return Err(AppError::Conflict(
                "目标目录或原位置联接已变化，请重新检查记录。".into(),
            ));
        }
        let stats = crate::services::scanner::measure_for_migration(
            target,
            &crate::tasks::CancellationFlag::new(),
        );
        if stats.errors > 0 {
            return Err(AppError::Task(format!(
                "有 {} 项无法读取，未能取得完整大小。",
                stats.errors
            )));
        }
        Ok(stats.bytes)
    })
    .await
    .map_err(|e| AppError::Task(e.to_string()))?
}

#[tauri::command]
pub fn start_migration(
    source: String,
    destination: String,
    on_event: Channel<TaskEvent>,
    state: State<'_, AppState>,
) -> AppResult<TaskDescriptor> {
    enqueue_migration(source, destination, None, on_event, state.inner())
}

#[tauri::command]
pub fn start_relocation(
    record_id: Uuid,
    source: String,
    destination: String,
    on_event: Channel<TaskEvent>,
    state: State<'_, AppState>,
) -> AppResult<TaskDescriptor> {
    enqueue_migration(
        source,
        destination,
        Some(record_id),
        on_event,
        state.inner(),
    )
}

#[tauri::command]
pub async fn start_migrations(
    requests: Vec<MigrationRequest>,
    on_preflight: Channel<(Uuid, usize, String)>,
    on_event: Channel<TaskEvent>,
    state: State<'_, AppState>,
) -> AppResult<Vec<TaskDescriptor>> {
    if requests.is_empty() {
        return Err(AppError::InvalidInput(
            "请至少选择一个待迁移文件夹。".to_string(),
        ));
    }
    let mut sources = HashSet::new();
    let mut destinations = HashSet::new();
    for request in &requests {
        if request.source.trim().is_empty() || request.destination.trim().is_empty() {
            return Err(AppError::InvalidInput(
                "迁移来源和目标不能为空。".to_string(),
            ));
        }
        if !sources.insert(request.source.to_lowercase()) {
            return Err(AppError::InvalidInput(format!(
                "同一批次中不能重复迁移：{}",
                request.source
            )));
        }
        if !destinations.insert(request.destination.to_lowercase()) {
            return Err(AppError::InvalidInput(format!(
                "同一批次中存在重复目标：{}",
                request.destination
            )));
        }
    }

    let requests = if requests.len() > 1 {
        let (task, flag) =
            state
                .tasks()
                .start(TaskKind::Migration, "preflight", "正在预检迁移目录…")?;
        let id = task.id;
        let storage = state.storage().clone();
        let result = tauri::async_runtime::spawn_blocking(move || {
            migration::check_batch_capacity(&storage, &requests, &flag, |index, path| {
                on_preflight
                    .send((id, index, path.to_owned()))
                    .map_err(|e| AppError::Task(e.to_string()))
            })?;
            flag.begin_commit()?;
            Ok::<_, AppError>(requests)
        })
        .await
        .map_err(|e| AppError::Task(e.to_string()))
        .and_then(|result| result);
        match result {
            Ok(requests) => {
                state.tasks().complete(id, None, "批量预检完成。")?;
                requests
            }
            Err(AppError::Cancelled) => {
                state.tasks().cancelled(id)?;
                return Err(AppError::Cancelled);
            }
            Err(error) => {
                state.tasks().fail(id, error.to_string())?;
                return Err(error);
            }
        }
    } else {
        requests
    };
    requests
        .into_iter()
        .map(|request| {
            enqueue_migration(
                request.source,
                request.destination,
                None,
                on_event.clone(),
                state.inner(),
            )
        })
        .collect()
}

fn enqueue_migration(
    source: String,
    destination: String,
    record_id: Option<Uuid>,
    on_event: Channel<TaskEvent>,
    state: &AppState,
) -> AppResult<TaskDescriptor> {
    let (task, cancellation) =
        state
            .tasks()
            .start_queued(TaskKind::Migration, "queued", "迁移任务已加入后台队列。")?;
    let task_id = task.id;
    let queue = state.migration_queue();
    let (ticket, ahead) = match queue.reserve() {
        Ok(reservation) => reservation,
        Err(error) => {
            let _ = state.tasks().fail(task_id, error.to_string());
            return Err(error);
        }
    };
    let task = if ahead > 0 {
        state.tasks().update_queued(
            task_id,
            "queued",
            format!("已加入后台队列，前方有 {ahead} 个任务。"),
        )?
    } else {
        task
    };
    let state = state.clone();
    tauri::async_runtime::spawn(async move {
        let turn = match queue.wait_turn(ticket).await {
            Ok(guard) => guard,
            Err(error) => {
                emit_failure(&state, task_id, &on_event, error);
                return;
            }
        };
        let failure_state = state.clone();
        let failure_channel = on_event.clone();
        let result = tauri::async_runtime::spawn_blocking(move || {
            let _turn = turn;
            if cancellation.is_cancelled() {
                emit_cancelled(&state, task_id, &on_event);
                return;
            }
            match state
                .tasks()
                .mark_running(task_id, "prepare", "正在准备迁移…")
            {
                Ok(task) if task.state == TaskState::Running => {
                    let _ = on_event.send(TaskEvent::Progress { task });
                }
                Ok(_) => {
                    emit_cancelled(&state, task_id, &on_event);
                    return;
                }
                Err(error) => {
                    emit_failure(&state, task_id, &on_event, error);
                    return;
                }
            }
            let progress = progress_emitter(state.clone(), task_id, on_event.clone());
            let result = if let Some(id) = record_id {
                migration::relocate_directory(
                    state.storage(),
                    id,
                    Path::new(&source),
                    Path::new(&destination),
                    &cancellation,
                    &progress,
                )
            } else {
                migration::move_directory(
                    state.storage(),
                    Path::new(&source),
                    Path::new(&destination),
                    &cancellation,
                    &progress,
                )
            };
            let _ = state.clear_scans();
            match result {
                Ok(outcome) => {
                    if let Ok(task) =
                        state
                            .tasks()
                            .complete(task_id, outcome.record_id, &outcome.summary)
                    {
                        let _ = on_event.send(TaskEvent::Completed {
                            task,
                            summary: outcome.summary,
                        });
                    }
                }
                Err(AppError::Cancelled) => {
                    emit_cancelled(&state, task_id, &on_event);
                }
                Err(error) => emit_failure(&state, task_id, &on_event, error),
            }
        })
        .await;
        if let Err(error) = result {
            let _ = failure_state.clear_scans();
            emit_failure(
                &failure_state,
                task_id,
                &failure_channel,
                AppError::Task(format!("迁移工作线程异常结束：{error}")),
            );
        }
    });
    Ok(task)
}

#[tauri::command]
pub fn start_restore(
    record_id: Uuid,
    on_event: Channel<TaskEvent>,
    state: State<'_, AppState>,
) -> AppResult<TaskDescriptor> {
    let (task, cancellation) =
        state
            .tasks()
            .start_queued(TaskKind::Restore, "queued", "还原任务已加入后台队列。")?;
    let task_id = task.id;
    let queue = state.migration_queue();
    let (ticket, ahead) = match queue.reserve() {
        Ok(reservation) => reservation,
        Err(error) => {
            let _ = state.tasks().fail(task_id, error.to_string());
            return Err(error);
        }
    };
    let task = if ahead > 0 {
        state.tasks().update_queued(
            task_id,
            "queued",
            format!("已加入后台队列，前方有 {ahead} 个任务。"),
        )?
    } else {
        task
    };
    let state = state.inner().clone();
    tauri::async_runtime::spawn(async move {
        let turn = match queue.wait_turn(ticket).await {
            Ok(guard) => guard,
            Err(error) => {
                emit_failure(&state, task_id, &on_event, error);
                return;
            }
        };
        let failure_state = state.clone();
        let failure_channel = on_event.clone();
        let result = tauri::async_runtime::spawn_blocking(move || {
            let _turn = turn;
            if cancellation.is_cancelled() {
                emit_cancelled(&state, task_id, &on_event);
                return;
            }
            match state
                .tasks()
                .mark_running(task_id, "prepare", "正在准备还原…")
            {
                Ok(task) if task.state == TaskState::Running => {
                    let _ = on_event.send(TaskEvent::Progress { task });
                }
                Ok(_) => {
                    emit_cancelled(&state, task_id, &on_event);
                    return;
                }
                Err(error) => {
                    emit_failure(&state, task_id, &on_event, error);
                    return;
                }
            }
            let progress = progress_emitter(state.clone(), task_id, on_event.clone());
            let result =
                migration::restore_directory(state.storage(), record_id, &cancellation, &progress);
            let _ = state.clear_scans();
            match result {
                Ok(outcome) => {
                    if let Ok(task) =
                        state
                            .tasks()
                            .complete(task_id, outcome.record_id, &outcome.summary)
                    {
                        let _ = on_event.send(TaskEvent::Completed {
                            task,
                            summary: outcome.summary,
                        });
                    }
                }
                Err(AppError::Cancelled) => {
                    emit_cancelled(&state, task_id, &on_event);
                }
                Err(error) => emit_failure(&state, task_id, &on_event, error),
            }
        })
        .await;
        if let Err(error) = result {
            let _ = failure_state.clear_scans();
            emit_failure(
                &failure_state,
                task_id,
                &failure_channel,
                AppError::Task(format!("迁移工作线程异常结束：{error}")),
            );
        }
    });
    Ok(task)
}

#[tauri::command]
pub async fn recover_move(record_id: Uuid, state: State<'_, AppState>) -> AppResult<String> {
    queued_change(state, move |storage| {
        migration::recover_interrupted(storage, record_id)
    })
    .await
}

#[tauri::command]
pub async fn inspect_move(
    record_id: Uuid,
    candidate: Option<String>,
    state: State<'_, AppState>,
) -> AppResult<repair::Preview> {
    let state = state.inner().clone();
    tauri::async_runtime::spawn_blocking(move || {
        repair::preview(state.storage(), record_id, candidate)
    })
    .await
    .map_err(|error| AppError::Task(format!("检查异常结束：{error}")))?
}

#[tauri::command]
pub async fn archived_moves(state: State<'_, AppState>) -> AppResult<Vec<MoveRow>> {
    let state = state.inner().clone();
    tauri::async_runtime::spawn_blocking(move || repair::archived(state.storage()))
        .await
        .map_err(|error| AppError::Task(format!("读取归档异常结束：{error}")))?
}

#[tauri::command]
pub async fn repair_move(
    request: repair::Request,
    state: State<'_, AppState>,
) -> AppResult<String> {
    queued_change(state, move |storage| repair::execute(storage, request)).await
}

async fn queued_change(
    state: State<'_, AppState>,
    change: impl FnOnce(&crate::storage::Storage) -> AppResult<String> + Send + 'static,
) -> AppResult<String> {
    let queue = state.migration_queue();
    let (ticket, _) = queue.reserve()?;
    let state = state.inner().clone();
    let turn = queue.wait_turn(ticket).await?;
    tauri::async_runtime::spawn_blocking(move || {
        let _turn = turn;
        let result = change(state.storage());
        state.clear_scans()?;
        result
    })
    .await
    .map_err(|error| AppError::Task(format!("恢复任务异常结束：{error}")))?
}

fn emit_cancelled(state: &AppState, task_id: Uuid, channel: &Channel<TaskEvent>) {
    if let Ok(task) = state.tasks().cancelled(task_id) {
        let _ = channel.send(TaskEvent::Cancelled { task });
    }
}

#[tauri::command]
pub async fn list_moves(state: State<'_, AppState>) -> AppResult<Vec<MoveRow>> {
    let state = state.inner().clone();
    tauri::async_runtime::spawn_blocking(move || migration::move_rows(state.storage()))
        .await
        .map_err(|error| AppError::Task(format!("迁移记录检查异常结束：{error}")))?
}

fn progress_emitter(
    state: AppState,
    task_id: Uuid,
    channel: Channel<TaskEvent>,
) -> impl Fn(ScanProgress) + Send + Sync {
    let last = Arc::new(Mutex::new(ProgressThrottle::default()));
    move |update: ScanProgress| {
        let should_emit = last
            .lock()
            .map(|mut previous| previous.allows(&update, Instant::now()))
            .unwrap_or(false);
        if should_emit
            && let Ok(task) =
                state
                    .tasks()
                    .update(task_id, update.percentage, update.phase, update.message)
        {
            let _ = channel.send(TaskEvent::Progress { task });
        }
    }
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
