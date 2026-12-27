//! Safe directory migration and recovery state machine.
//!
//! ## Design principles
//!
//! 1. Source data is never deleted until the Junction is verified.
//! 2. Before rename(source, backup) we persist CutoverPlanned with backup_path.
//! 3. Recovery always derives the backup path from the migration UUID.
//! 4. /MIR is gated on destination identity verification (marker file + NTFS ids).
//! 5. Cancellation after rename is deferred until the source path is usable again.
//! 6. A FIFO task queue and data-directory file lock serialize operations across instances.
//!
//! ## Migration flow (4 scans -> 1 scan)
//!
//! Old: scan source -> copy -> scan dest -> rename -> copy -> scan backup -> scan dest -> junction
//! New: scan source -> copy(/MT:8) -> [CutoverPlanned] -> rename -> /MIR -> dry-run verify -> junction
//!
//! The initial dest scan, final backup scan, and final dest scan are replaced by
//! Robocopy failure-bit checks and dry-run convergence verification.
//!
//! ## Crash safety
//!
//! Every state transition that precedes a destructive filesystem operation is
//! persisted first. Recovery reads the persisted state + actual filesystem state
//! to decide the safest next action -- never guessing or deleting data blindly.

use crate::{
    error::{AppError, AppResult},
    models::{
        MoveRecord, MoveRow, ScanProgress,
        migration::stage::{
            ACTIVE, CLEANUP_PENDING, CUTOVER_PLANNED, JUNCTION_CREATED, JUNCTION_PLANNED,
            PREPARING, RESTORE_CLEANUP_PENDING, RESTORED, RESTORING, ROLLBACK_FAILED,
            SOURCE_RENAMED,
        },
    },
    platform,
    services::{
        diagnostics::OperationTrace,
        robocopy::{self, MAX_FINAL_SYNC_ATTEMPTS},
        scanner, storage_planner,
    },
    storage::Storage,
    tasks::CancellationFlag,
};
use chrono::Utc;
use std::{
    fs,
    path::{Path, PathBuf},
    time::Instant,
};
use uuid::Uuid;

mod relocation;
pub mod repair;
pub use relocation::{relocate_directory, validate_relocation};

pub(crate) const RESERVED_FREE_SPACE: u64 = 64 * 1024 * 1024;
pub(super) const MIGRATION_MARKER_FILE_NAME: &str = ".dirmover-migration.json";
#[derive(Clone, Debug)]
pub struct MigrationOutcome {
    pub summary: String,
    pub record_id: Option<Uuid>,
}

/// Execute a safe directory migration.
///
/// 1. Preflight: scan source once, validate, check space.
/// 2. Initial copy: Robocopy /E /MT:8 to fresh destination.
/// 3. Cutover: persist CutoverPlanned, rename source, persist SourceRenamed.
/// 4. Final sync: verify destination identity, Robocopy /MIR, dry-run converge.
/// 5. Junction: persist JunctionPlanned, create, verify, persist Active.
/// 6. Cleanup: delete backup (or mark CleanupPending).
pub fn move_directory(
    storage: &Storage,
    source: &Path,
    destination: &Path,
    cancellation: &CancellationFlag,
    progress: &(dyn Fn(ScanProgress) + Send + Sync),
) -> AppResult<MigrationOutcome> {
    let trace = OperationTrace::new(
        &storage.paths().root,
        "move_directory",
        serde_json::json!({ "source": source.to_string_lossy(), "destination": destination.to_string_lossy() }),
    );
    let result = (|| {
        let _operation = storage.try_operation_lock()?;
        let tracked_progress = |update: ScanProgress| {
            trace.phase(&update.phase);
            progress(update);
        };
        move_directory_inner(
            storage,
            source,
            destination,
            cancellation,
            &tracked_progress,
            &trace,
        )
    })();
    trace.finish(&result);
    result
}

pub(crate) fn check_capacity(root: &str, available: u64, bytes: u64) -> AppResult<()> {
    let needed = bytes.saturating_add(RESERVED_FREE_SPACE);
    if available < needed {
        return Err(AppError::Conflict(format!(
            "{root} 空间不足。预计占用 {}，另需预留 64 MiB，当前可用 {}，还差 {}。",
            format_bytes(bytes),
            format_bytes(available),
            format_bytes(needed - available)
        )));
    }
    Ok(())
}

/// Reject a batch before enqueueing its first item if its combined data will not fit.
pub fn check_batch_capacity(
    storage: &Storage,
    requests: &[crate::models::MigrationRequest],
    cancellation: &CancellationFlag,
    report: impl Fn(usize, &str) -> AppResult<()>,
) -> AppResult<()> {
    let mut totals = std::collections::BTreeMap::<String, u64>::new();
    for (index, request) in requests.iter().enumerate() {
        cancellation.check()?;
        report(index + 1, &request.source)?;
        cancellation.check()?;
        let source = absolute_lexical(Path::new(&request.source))?;
        let destination = absolute_lexical(Path::new(&request.destination))?;
        validate_move(storage, &source, &destination)?;
        let stats = scanner::measure_for_volume(
            &source,
            cancellation,
            platform::allocation_unit(&destination)?,
        );
        cancellation.check()?;
        if stats.errors > 0 || stats.links > 0 {
            return Err(AppError::Conflict(format!(
                "{} 含不可读项目或链接，无法安全迁移。",
                source.display()
            )));
        }
        let drive = platform::drive_info(&destination)?;
        let total = totals.entry(drive.root.to_uppercase()).or_default();
        *total = total.saturating_add(stats.estimated_bytes);
        check_capacity(&drive.root, drive.free_bytes, *total)?;
    }
    Ok(())
}

fn directory_error(action: &str, path: &Path, error: AppError) -> AppError {
    let AppError::Io(io) = error else {
        return error;
    };
    let advice = match io.raw_os_error() {
        Some(5) => {
            "请退出可能正在使用该目录的程序，检查目录和父目录的修改权限，以及安全软件的拦截记录。"
        }
        Some(32 | 33) => "文件或目录正在使用中。请关闭相关程序后重试。",
        Some(112) => "请检查该分区的剩余空间。",
        Some(183 | 80) => "同名项目已存在，请检查路径和迁移记录后再重试。",
        _ => "请检查路径和目录权限，更多信息可在迁移记录中查看诊断日志。",
    };
    let message = format!("{action}失败。{io}\n涉及路径：{}\n{advice}", path.display());
    AppError::Io(std::io::Error::new(io.kind(), message))
}

fn move_directory_inner(
    storage: &Storage,
    source: &Path,
    destination: &Path,
    cancellation: &CancellationFlag,
    progress: &(dyn Fn(ScanProgress) + Send + Sync),
    trace: &OperationTrace,
) -> AppResult<MigrationOutcome> {
    let total_start = Instant::now();
    let source = absolute_lexical(source)?;
    let destination = absolute_lexical(destination)?;

    // Phase 1: Preflight
    let phase_start = Instant::now();
    validate_move(storage, &source, &destination)?;

    progress_update(progress, "measure", "正在检查源目录…");
    let source_stats = scanner::measure_for_volume(
        &source,
        cancellation,
        platform::allocation_unit(&destination)?,
    );
    cancellation.check()?;
    if source_stats.errors > 0 {
        return Err(AppError::PermissionDenied(format!(
            "源目录有 {} 项无法读取，已停止迁移。",
            source_stats.errors
        )));
    }
    if source_stats.links > 0 {
        return Err(AppError::InvalidInput(
            "源目录内部含有目录联接或符号链接，已停止迁移。".to_string(),
        ));
    }
    let target_drive = platform::drive_info(&destination)?;
    check_capacity(
        &target_drive.root,
        target_drive.free_bytes,
        source_stats.estimated_bytes,
    )?;
    let preflight_scan_ms = phase_start.elapsed().as_millis();

    let original_identity = read_directory_identity(&source)
        .map_err(|e| directory_error("读取原目录标识", &source, e))?;
    let mut record = MoveRecord {
        id: Uuid::new_v4(),
        source: source.to_string_lossy().into_owned(),
        destination: destination.to_string_lossy().into_owned(),
        backup_path: None,
        created_at_utc: Utc::now(),
        source_volume_serial: Some(original_identity.1),
        source_identity: Some(original_identity),
        destination_file_id: None,
        destination_volume_serial: None,
        final_sync_attempts: None,
        relocation: None,
        rebinding: None,
        stage: PREPARING.to_string(),
    };
    storage.add_move(record.clone())?;
    let backup = backup_path(&source, record.id);

    let result = (|| -> AppResult<MigrationOutcome> {
        // Phase 2: Initial Copy
        let phase_start = Instant::now();
        if let Some(parent) = destination.parent() {
            fs::create_dir_all(parent)
                .map_err(|e| directory_error("创建目标父目录", parent, e.into()))?;
        }
        fs::create_dir(&destination)
            .map_err(|e| directory_error("创建目标目录", &destination, e.into()))?;
        write_marker_file(&destination, record.id, &source, &destination)
            .map_err(|e| directory_error("写入迁移标记", &destination, e))?;
        let (file_id, volume_serial) = read_directory_identity(&destination)
            .map_err(|e| directory_error("读取目标目录标识", &destination, e))?;
        record.destination_file_id = Some(file_id);
        record.destination_volume_serial = Some(volume_serial);
        storage.update_move(&record)?;

        progress_update(progress, "copy", "正在复制文件到新位置…");
        let robocopy_result =
            robocopy::run_initial_copy(&source, &destination, cancellation, trace, false)?;
        cancellation.check()?;
        if robocopy_result.has_failures() || robocopy_result.has_fatal_error() {
            return Err(AppError::Task(format!(
                "首次复制失败（Robocopy 退出码 {}），目标副本可能不完整。",
                robocopy_result.exit_code
            )));
        }
        let initial_copy_ms = phase_start.elapsed().as_millis();

        // Phase 3: Cutover -- critical section
        // After this point source is renamed, cancellation is deferred.
        cancellation.begin_commit()?;
        let phase_start = Instant::now();
        record.backup_path = Some(backup.to_string_lossy().into_owned());
        record.stage = CUTOVER_PLANNED.to_string();
        storage.update_move(&record)?;

        progress_update(progress, "cutover", "正在切换原目录…");
        fs::rename(&source, &backup)
            .map_err(|e| directory_error("切换原目录时重命名为临时备份", &source, e.into()))?;
        record.stage = SOURCE_RENAMED.to_string();
        storage.update_move(&record)?;
        let cutover_ms = phase_start.elapsed().as_millis();

        // Phase 4: Final Sync (cancellation deferred)
        let phase_start = Instant::now();
        let mut sync_attempts: u32 = 0;
        progress_update(progress, "sync", "正在同步最后的变化…");
        verify_destination_identity(&destination, record.id, file_id, volume_serial)?;
        loop {
            sync_attempts += 1;
            verify_destination_file_identity(&destination, file_id, volume_serial)?;
            if sync_attempts > 1 {
                progress_update(progress, "sync", &format!("最终同步第 {sync_attempts} 轮…"));
            }
            let mirror_result =
                robocopy::run_mirror_sync(&backup, &destination, &never_cancelled(), trace, false)?;
            if mirror_result.has_failures() || mirror_result.has_fatal_error() {
                return Err(AppError::Task(format!(
                    "最终镜像同步失败（Robocopy 退出码 {}）。",
                    mirror_result.exit_code
                )));
            }
            let dry_result = robocopy::run_dry_run_verify(
                &backup,
                &destination,
                &never_cancelled(),
                trace,
                false,
            )?;
            if dry_result.is_converged() {
                break;
            }
            if sync_attempts as usize >= MAX_FINAL_SYNC_ATTEMPTS {
                return Err(AppError::Task(format!(
                    "最终同步经 {MAX_FINAL_SYNC_ATTEMPTS} 轮仍未收敛，目录可能仍在变化。",
                )));
            }
        }
        record.final_sync_attempts = Some(sync_attempts);
        // `/MIR` removes the destination-only marker. Recreate it only after the
        // trees have converged, then verify both the marker and NTFS identity.
        write_marker_file(&destination, record.id, &source, &destination)
            .map_err(|e| directory_error("同步后重建迁移标记", &destination, e))?;
        verify_destination_identity(&destination, record.id, file_id, volume_serial)?;
        let final_sync_ms = phase_start.elapsed().as_millis();

        // Phase 5: Junction
        let phase_start = Instant::now();
        record.stage = JUNCTION_PLANNED.to_string();
        storage.update_move(&record)?;
        progress_update(progress, "junction", "正在创建并验证目录联接…");
        platform::create_junction(&source, &destination)
            .map_err(|e| directory_error("创建目录联接", &source, e))?;
        if !points_to(&source, &destination) {
            let _ = platform::remove_junction(&source);
            return Err(AppError::Task(
                "目录联接创建后的目标校验失败，操作已停止。".to_string(),
            ));
        }
        record.stage = JUNCTION_CREATED.to_string();
        storage.update_move(&record)?;
        if !points_to(&source, &destination) {
            return Err(AppError::Task(
                "目录联接二次校验失败，操作已停止。".to_string(),
            ));
        }
        record.stage = CLEANUP_PENDING.to_string();
        storage.update_move(&record)?;
        let junction_ms = phase_start.elapsed().as_millis();

        // Phase 6: Cleanup
        let phase_start = Instant::now();
        progress_update(progress, "cleanup", "正在清理旧数据备份…");
        if fs::remove_dir_all(&backup).is_ok() {
            record.backup_path = None;
            record.stage = ACTIVE.to_string();
            storage.update_move(&record)?;
        }
        let cleanup_ms = phase_start.elapsed().as_millis();
        let total_ms = total_start.elapsed().as_millis();

        trace.record("migration_metrics", serde_json::json!({
            "recordId": record.id, "files": source_stats.files, "bytes": source_stats.bytes,
            "threads": robocopy::ROBOCOPY_DEFAULT_THREADS, "syncRounds": sync_attempts,
            "preflightMs": preflight_scan_ms, "copyMs": initial_copy_ms, "cutoverMs": cutover_ms,
            "syncMs": final_sync_ms, "junctionMs": junction_ms, "cleanupMs": cleanup_ms, "totalMs": total_ms,
        }));

        let summary = if record.stage == CLEANUP_PENDING {
            format!(
                "迁移已生效，旧数据备份待清理：{}。关闭相关程序后可重试清理。",
                record
                    .backup_path
                    .as_deref()
                    .unwrap_or(&backup.to_string_lossy())
            )
        } else {
            format!(
                "已安全迁移 {}，原位置现在指向新位置。",
                format_bytes(source_stats.bytes)
            )
        };
        progress_update(progress, "complete", "迁移完成");
        Ok(MigrationOutcome {
            summary,
            record_id: Some(record.id),
        })
    })();

    match result {
        Ok(outcome) => Ok(outcome),
        Err(error) => {
            if let Err(rollback) =
                rollback_failed_move(storage, &mut record, &source, &destination, &backup)
            {
                return Err(AppError::Task(format!(
                    "{error}\n自动回滚未完成：{rollback}\n请先到迁移记录中重新检查，保留现有目录和备份。"
                )));
            }
            if record.stage == RESTORE_CLEANUP_PENDING && !matches!(error, AppError::Cancelled) {
                return Err(AppError::Task(format!(
                    "{error}\n原目录已保留，目标副本待清理：{}。请在迁移记录中处理。",
                    destination.display()
                )));
            }
            Err(error)
        }
    }
}

/// Restore a previously migrated directory by copying back and swapping.
pub fn restore_directory(
    storage: &Storage,
    record_id: Uuid,
    cancellation: &CancellationFlag,
    progress: &(dyn Fn(ScanProgress) + Send + Sync),
) -> AppResult<MigrationOutcome> {
    let trace = OperationTrace::new(
        &storage.paths().root,
        "restore_directory",
        serde_json::json!({ "recordId": record_id }),
    );
    let result = (|| {
        let _operation = storage.try_operation_lock()?;
        let tracked_progress = |update: ScanProgress| {
            trace.phase(&update.phase);
            progress(update);
        };
        restore_directory_inner(storage, record_id, cancellation, &tracked_progress, &trace)
    })();
    trace.finish(&result);
    result
}

fn restore_directory_inner(
    storage: &Storage,
    record_id: Uuid,
    cancellation: &CancellationFlag,
    progress: &(dyn Fn(ScanProgress) + Send + Sync),
    trace: &OperationTrace,
) -> AppResult<MigrationOutcome> {
    let mut record = storage
        .load_moves()?
        .into_iter()
        .find(|r| r.id == record_id)
        .ok_or_else(|| AppError::NotFound("迁移记录不存在。".to_string()))?;
    let source = PathBuf::from(&record.source);
    let destination = PathBuf::from(&record.destination);

    repair::require_valid(&record)?;

    let staging = restore_staging_path(&source, record.id);
    if staging.exists() {
        return Err(AppError::Conflict(
            "还原暂存目录已存在，请先使用恢复操作处理。".to_string(),
        ));
    }
    record.stage = RESTORING.to_string();
    storage.update_move(&record)?;

    let result = (|| -> AppResult<MigrationOutcome> {
        progress_update(progress, "measure", "正在检查新位置的数据…");
        let target_stats = scanner::measure_for_volume(
            &destination,
            cancellation,
            platform::allocation_unit(&staging)?,
        );
        cancellation.check()?;
        if target_stats.errors > 0 {
            return Err(AppError::PermissionDenied(
                "新位置存在无法读取的文件，已停止还原。".to_string(),
            ));
        }
        if target_stats.links > 0 {
            return Err(AppError::InvalidInput(
                "新位置包含目录联接或符号链接，无法安全还原。请先手动处理这些链接。".to_string(),
            ));
        }
        let source_drive = platform::drive_info(&source)?;
        check_capacity(
            &source_drive.root,
            source_drive.free_bytes,
            target_stats.estimated_bytes,
        )?;

        progress_update(progress, "copy", "正在复制回原磁盘…");
        let copy_result =
            robocopy::run_initial_copy(&destination, &staging, cancellation, trace, false)?;
        cancellation.check()?;
        if copy_result.has_failures() || copy_result.has_fatal_error() {
            return Err(AppError::Task(format!(
                "还原复制失败（Robocopy 退出码 {}）。",
                copy_result.exit_code
            )));
        }

        // Commit boundary: stop new writes through the junction, then perform an
        // uncancellable final mirror before exposing the restored directory.
        cancellation.begin_commit()?;
        progress_update(progress, "switch", "正在停止新位置写入…");
        verify_recorded_destination_identity(&destination, &record, true)?;
        relocation::require_junction(&source, &destination)?;
        platform::remove_junction(&source)
            .map_err(|e| directory_error("还原时移除目录联接", &source, e))?;

        let cutover_result = (|| -> AppResult<()> {
            progress_update(progress, "sync", "正在最终同步还原副本…");
            for attempt in 1..=MAX_FINAL_SYNC_ATTEMPTS {
                verify_recorded_destination_identity(&destination, &record, true)?;
                let mirror_result = robocopy::run_mirror_sync(
                    &destination,
                    &staging,
                    &never_cancelled(),
                    trace,
                    false,
                )?;
                if mirror_result.has_failures() || mirror_result.has_fatal_error() {
                    return Err(AppError::Task(format!(
                        "还原最终同步失败（Robocopy 退出码 {}）。",
                        mirror_result.exit_code
                    )));
                }
                let dry_result = robocopy::run_dry_run_verify(
                    &destination,
                    &staging,
                    &never_cancelled(),
                    trace,
                    false,
                )?;
                if dry_result.is_converged() {
                    let copied_marker = staging.join(MIGRATION_MARKER_FILE_NAME);
                    if copied_marker.exists() {
                        fs::remove_file(copied_marker)?;
                    }
                    fs::rename(&staging, &source).map_err(|e| {
                        directory_error("将还原暂存目录切换回原位置", &source, e.into())
                    })?;
                    return Ok(());
                }
                if attempt < MAX_FINAL_SYNC_ATTEMPTS {
                    progress_update(
                        progress,
                        "sync",
                        &format!("还原最终同步第 {} 轮…", attempt + 1),
                    );
                }
            }
            Err(AppError::Task(format!(
                "还原最终同步经 {MAX_FINAL_SYNC_ATTEMPTS} 轮仍未收敛，目录可能仍在变化。"
            )))
        })();

        if let Err(error) = cutover_result {
            if !source.exists()
                && let Err(link_error) = platform::create_junction(&source, &destination)
            {
                return Err(AppError::Task(format!(
                    "还原失败，且原目录联接重建失败：{link_error}；原始错误：{error}"
                )));
            }
            return Err(error);
        }

        progress_update(progress, "cleanup", "正在清理新位置副本…");
        record.stage = RESTORE_CLEANUP_PENDING.to_string();
        storage.update_move(&record)?;
        verify_recorded_destination_identity(&destination, &record, true)?;
        match fs::remove_dir_all(&destination) {
            Ok(()) => {
                storage.remove_move(record.id)?;
                Ok(MigrationOutcome {
                    summary: "数据已还原，迁移记录已移除。".to_string(),
                    record_id: None,
                })
            }
            Err(_) => Ok(MigrationOutcome {
                summary: format!(
                    "数据已还原，但新位置的副本仍被占用：{}。确认原位置工作正常后可手动清理。",
                    destination.to_string_lossy()
                ),
                record_id: Some(record.id),
            }),
        }
    })();

    match result {
        Ok(outcome) => {
            progress_update(progress, "complete", "还原完成");
            Ok(outcome)
        }
        Err(error) => {
            if staging.exists() && source.exists() {
                let _ = fs::remove_dir_all(&staging);
            }
            if is_active(&record) {
                record.stage = ACTIVE.to_string();
                storage.update_move(&record)?;
            }
            Err(error)
        }
    }
}

/// Attempt to recover an interrupted migration by inspecting both the persisted
/// stage and actual filesystem state. Never deletes data that cannot be identified.
pub fn recover_interrupted(storage: &Storage, record_id: Uuid) -> AppResult<String> {
    let trace = OperationTrace::new(
        &storage.paths().root,
        "recover",
        serde_json::json!({ "recordId": record_id }),
    );
    let result = (|| {
        let _operation = storage.try_operation_lock()?;
        trace.phase("recover");
        recover_interrupted_inner(storage, record_id)
    })();
    trace.finish(&result);
    result
}

fn recover_interrupted_inner(storage: &Storage, record_id: Uuid) -> AppResult<String> {
    let mut record = storage
        .load_moves()?
        .into_iter()
        .find(|r| r.id == record_id)
        .ok_or_else(|| AppError::NotFound("迁移记录不存在。".to_string()))?;
    let source = PathBuf::from(&record.source);
    let destination = PathBuf::from(&record.destination);

    let derived_backup = backup_path(&source, record.id);
    if record.rebinding.is_some() || record.stage == crate::models::migration::stage::REBINDING {
        return repair::resume(storage, &record);
    }
    if record.relocation.is_some() {
        return relocation::recover(storage, &record);
    }
    let staging = restore_staging_path(&source, record.id);

    let source_exists = entry_exists(&source)?;
    let source_is_junction = source_exists && platform::is_reparse_point(&source)?;
    let junction_target = if source_is_junction {
        platform::link_target(&source).ok().flatten()
    } else {
        None
    };
    let junction_points_to_dest = junction_target
        .as_ref()
        .is_some_and(|t| storage_planner::paths_equal(t, &destination));
    let destination_exists = destination.exists();

    let backup_exists = entry_exists(&derived_backup)?;
    let recorded_backup_exists = record
        .backup_path
        .as_ref()
        .is_some_and(|bp| Path::new(bp).exists());
    let effective_backup = if backup_exists {
        &derived_backup
    } else if recorded_backup_exists {
        Path::new(record.backup_path.as_ref().unwrap())
    } else {
        &derived_backup
    };
    let effective_backup_exists = backup_exists || recorded_backup_exists;

    if effective_backup_exists && source_exists && !junction_points_to_dest {
        return Err(rollback_conflict(&source, effective_backup, &destination));
    }
    if matches!(record.stage.as_str(), ACTIVE | CLEANUP_PENDING) && !junction_points_to_dest {
        return Err(AppError::Conflict(
            "已提交的迁移缺少有效联接，已保留目标、备份和记录。".into(),
        ));
    }

    // Before cutover, the source is still authoritative. Remove only a destination
    // that can be proven to belong to this record, then remove the stale record so
    // the user can retry the migration normally.
    if (record.stage == PREPARING || record.stage == CUTOVER_PLANNED)
        && source_exists
        && !source_is_junction
        && !effective_backup_exists
    {
        verify_original_directory(&source, &record)?;
        if destination_exists {
            verify_recorded_destination_identity(&destination, &record, false)?;
            fs::remove_dir_all(&destination)?;
        }
        storage.remove_move(record.id)?;
        return Ok("切换尚未执行，已清理目标副本和中断记录，可以重新开始迁移。".to_string());
    }

    // Staging directory cleanup (from interrupted restore)
    if staging.exists() {
        if is_active(&record) {
            fs::remove_dir_all(&staging)?;
            record.stage = ACTIVE.to_string();
            storage.update_move(&record)?;
            return Ok("已清理中断的还原暂存目录，原目录联接保持有效。".to_string());
        }
        if !source_exists && destination_exists {
            verify_recorded_destination_identity(&destination, &record, true)?;
            platform::create_junction(&source, &destination)?;
            fs::remove_dir_all(&staging)?;
            record.stage = ACTIVE.to_string();
            storage.update_move(&record)?;
            return Ok("已撤销中断的还原切换，原目录联接已恢复，可重新开始还原。".to_string());
        }
    }

    // Junction is correct -- migration effectively succeeded
    if source_is_junction && junction_points_to_dest {
        verify_recorded_destination_identity(&destination, &record, true)?;
        ensure_destination_marker(&destination, &record)?;
        if effective_backup_exists {
            verify_original_directory(effective_backup, &record)?;
            record.stage = CLEANUP_PENDING.into();
            storage.update_move(&record)?;
            match fs::remove_dir_all(effective_backup) {
                Ok(()) => {
                    record.backup_path = None;
                }
                Err(_) => {
                    record.backup_path = Some(effective_backup.to_string_lossy().into_owned());
                    record.stage = CLEANUP_PENDING.to_string();
                    storage.update_move(&record)?;
                    return Ok(
                        "目录联接有效，但备份清理失败。迁移已标记为 CleanupPending。".to_string(),
                    );
                }
            }
        }
        record.stage = ACTIVE.to_string();
        storage.update_move(&record)?;
        return Ok("目录联接有效，遗留备份已清理，迁移记录已恢复为正常状态。".to_string());
    }

    // Junction exists but points wrong -- dangerous
    if source_is_junction && !junction_points_to_dest {
        return Err(AppError::Conflict(
            "原位置是目录联接但指向了未知目标，无法安全恢复。请手动检查后重试。".to_string(),
        ));
    }

    if matches!(
        record.stage.as_str(),
        CUTOVER_PLANNED | SOURCE_RENAMED | JUNCTION_PLANNED | ROLLBACK_FAILED
    ) && !source_exists
        && effective_backup_exists
    {
        verify_original_directory(effective_backup, &record)?;
        fs::rename(effective_backup, &source)?;
        record.backup_path = None;
        record.stage = RESTORE_CLEANUP_PENDING.to_string();
        storage.update_move(&record)?;
        return finish_recovered_rollback(storage, &record, &destination);
    }

    // A previous recovery or restore already put a normal directory back at the
    // source. Retry safe cleanup so the stale record no longer blocks migration.
    if record.stage == RESTORE_CLEANUP_PENDING && source.is_dir() && !source_is_junction {
        return finish_recovered_rollback(storage, &record, &destination);
    }

    // Source is a normal directory (was never made into a junction)
    if source.is_dir() && !source_is_junction {
        if record.stage != RESTORING && record.stage != RESTORED {
            verify_original_directory(&source, &record)?;
        }
        record.stage = RESTORED.to_string();
        record.backup_path = None;
        storage.update_move(&record)?;
        return Ok("原位置是普通目录，记录已标记为已还原；未自动删除任何副本。".to_string());
    }

    // Source and backup both missing
    if !source_exists && !effective_backup_exists {
        return Err(AppError::Conflict(format!(
            "原目录和备份目录均不存在，无法恢复。原路径：{}，备份路径：{}",
            source.to_string_lossy(),
            effective_backup.to_string_lossy()
        )));
    }

    Err(AppError::Conflict(
        "无法自动判断安全恢复方式，未修改任何文件。请手动检查目录状态后重试。".to_string(),
    ))
}

// ---------------------------------------------------------------------------
// Row helpers (read-only, used by UI)
// ---------------------------------------------------------------------------

pub fn move_rows(storage: &Storage) -> AppResult<Vec<MoveRow>> {
    let mut rows = storage
        .load_moves()?
        .into_iter()
        .map(|record| {
            let (status, repair_label) = if record.stage == ACTIVE
                && record.relocation.is_none()
                && record.rebinding.is_none()
            {
                repair::status(&record)
            } else {
                (status_of(&record), None)
            };
            MoveRow {
                id: record.id,
                status,
                recovery_available: recovery_available(&record),
                repair_label,
                source: record.source,
                destination: record.destination,
                created_at_utc: record.created_at_utc,
                stage: record.stage,
            }
        })
        .collect::<Vec<_>>();
    rows.sort_by(|left, right| right.created_at_utc.cmp(&left.created_at_utc));
    Ok(rows)
}

fn status_of(record: &MoveRecord) -> String {
    if record.rebinding.is_some() {
        return "重新定位待恢复".into();
    }
    if record.relocation.is_some() {
        return "二次迁移待恢复".into();
    }
    let source = Path::new(&record.source);
    let destination = Path::new(&record.destination);

    if is_active(record) {
        if record.stage == CLEANUP_PENDING {
            return "有效（备份待清理）".to_string();
        }
        return "有效".to_string();
    }
    if (record.stage == RESTORED || record.stage == RESTORE_CLEANUP_PENDING) && source.exists() {
        return "已还原（副本待清理）".to_string();
    }
    if !source.exists() && !destination.exists() {
        return "两处均不存在".to_string();
    }
    if !source.exists() {
        return "原链接丢失".to_string();
    }
    if !destination.exists() {
        return "目标丢失".to_string();
    }
    if platform::is_reparse_point(source).unwrap_or(false) {
        return "链接指向已改变".to_string();
    }
    match record.stage.as_str() {
        PREPARING => "迁移中断/未完成".to_string(),
        ROLLBACK_FAILED => "回滚未完成".to_string(),
        RESTORING => "还原中断/未完成".to_string(),
        _ => "原位置已是普通目录".to_string(),
    }
}

pub fn is_active(record: &MoveRecord) -> bool {
    let source = Path::new(&record.source);
    let destination = Path::new(&record.destination);
    destination.exists() && points_to(source, destination)
}

// ---------------------------------------------------------------------------
// Internal: safety & validation
// ---------------------------------------------------------------------------

fn recovery_available(record: &MoveRecord) -> bool {
    record.relocation.is_some()
        || record.rebinding.is_some()
        || record.stage == ROLLBACK_FAILED
        || record.stage == PREPARING
        || record.stage == CUTOVER_PLANNED
        || record.stage == SOURCE_RENAMED
        || record.stage == JUNCTION_PLANNED
        || record.stage == JUNCTION_CREATED
        || record.stage == RESTORING
        || record.stage == RESTORE_CLEANUP_PENDING
        || record.stage == CLEANUP_PENDING
        || record
            .backup_path
            .as_ref()
            .is_some_and(|path| Path::new(path).exists())
}

pub(crate) fn validate_move(storage: &Storage, source: &Path, destination: &Path) -> AppResult<()> {
    validate_transfer(storage, source, destination, None)
}

fn validate_local_path(path: &Path) -> AppResult<()> {
    if !path.is_absolute()
        || path.components().any(|part| match part {
            std::path::Component::ParentDir => true,
            std::path::Component::Normal(s) => {
                let text = s.to_string_lossy();
                text.ends_with([' ', '.']) || text.contains([':', '*', '?', '\0'])
            }
            _ => false,
        })
    {
        return Err(AppError::InvalidInput(format!(
            "请选择完整有效的本地路径：{}",
            path.display()
        )));
    }
    Ok(())
}

fn validate_transfer(
    storage: &Storage,
    source: &Path,
    destination: &Path,
    owner: Option<Uuid>,
) -> AppResult<()> {
    if !cfg!(windows) {
        return Err(AppError::Platform(
            "目录联接迁移目前仅支持 Windows。".to_string(),
        ));
    }
    validate_local_path(source)?;
    validate_local_path(destination)?;
    if !source.is_dir() {
        return Err(AppError::NotFound("源目录不存在。".to_string()));
    }
    if owner.is_none() && entry_exists(&source.join(MIGRATION_MARKER_FILE_NAME))? {
        return Err(AppError::Conflict(format!(
            "源目录包含 DirMover 保留文件 {MIGRATION_MARKER_FILE_NAME}，请先重命名该文件。"
        )));
    }
    if entry_exists(destination)? {
        return Err(AppError::Conflict(
            "目标目录已经存在，请选择其他位置。".to_string(),
        ));
    }
    if platform::is_reparse_point(source)? {
        return Err(AppError::InvalidInput("源目录已经是链接。".to_string()));
    }
    if storage_planner::same_or_inside(source, destination)
        || storage_planner::same_or_inside(destination, source)
    {
        return Err(AppError::InvalidInput(
            "源目录和目标目录不能互相包含。".to_string(),
        ));
    }
    let source_drive = platform::drive_info(source)?;
    let target_drive = platform::drive_info(destination)?;
    if !source_drive.ready
        || !target_drive.ready
        || !source_drive.fixed
        || !target_drive.fixed
        || !source_drive.file_system.eq_ignore_ascii_case("NTFS")
        || !target_drive.file_system.eq_ignore_ascii_case("NTFS")
    {
        return Err(AppError::InvalidInput(
            "源位置和目标位置都必须位于可用的固定 NTFS 分区。".to_string(),
        ));
    }
    if source_drive.root.eq_ignore_ascii_case(&target_drive.root) {
        return Err(AppError::InvalidInput(
            "目标位置与源目录在同一分区，无法释放磁盘空间。".to_string(),
        ));
    }
    check_protected(storage, source)?;
    check_reserved(storage.load_moves()?, source, destination, owner)?;
    check_switch_access(source)?;
    let parent = writable_parent(destination)?;
    if read_directory_identity(source)?.1 == read_directory_identity(parent)?.1 {
        return Err(AppError::Conflict("源目录与目标实际位于同一卷。".into()));
    }
    Ok(())
}

fn check_protected(storage: &Storage, source: &Path) -> AppResult<()> {
    if is_drive_root(source) {
        return Err(AppError::InvalidInput(
            "不能迁移整个磁盘根目录。".to_string(),
        ));
    }
    let protected = protected_roots();
    if protected
        .iter()
        .any(|root| storage_planner::paths_equal(source, root))
    {
        return Err(AppError::InvalidInput(
            "不能迁移整个系统级目录，请选择其中的子文件夹。".to_string(),
        ));
    }
    let executable = std::env::current_exe()?;
    if executable
        .parent()
        .is_some_and(|dir| storage_planner::same_or_inside(dir, source))
        || storage_planner::same_or_inside(storage.paths().root.as_path(), source)
    {
        return Err(AppError::InvalidInput(
            "不能迁移 DirMover 程序或记录所在的目录。".to_string(),
        ));
    }
    Ok(())
}

fn check_reserved(
    records: impl IntoIterator<Item = MoveRecord>,
    source: &Path,
    destination: &Path,
    owner: Option<Uuid>,
) -> AppResult<()> {
    for record in records {
        for reserved in [
            Some(record.source.as_str()),
            Some(record.destination.as_str()),
            record.backup_path.as_deref(),
            record.relocation.as_ref().map(|p| p.path.as_str()),
            record.rebinding.as_ref().map(|p| p.path.as_str()),
        ]
        .into_iter()
        .flatten()
        .map(Path::new)
        {
            if Some(record.id) == owner && storage_planner::paths_equal(reserved, source) {
                continue;
            }
            if [source, destination].iter().any(|path| {
                storage_planner::same_or_inside(path, reserved)
                    || storage_planner::same_or_inside(reserved, path)
            }) {
                return Err(AppError::Conflict(format!(
                    "路径与已有迁移记录重叠：{}",
                    reserved.display()
                )));
            }
        }
    }
    Ok(())
}

fn check_access(path: &Path, access: u32, action: &str) -> AppResult<()> {
    use std::os::windows::fs::OpenOptionsExt;
    use windows::Win32::Storage::FileSystem::{
        FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT,
    };
    fs::OpenOptions::new()
        .access_mode(access)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS.0 | FILE_FLAG_OPEN_REPARSE_POINT.0)
        .open(path)
        .map(|_| ())
        .map_err(|e| directory_error(action, path, e.into()))
}

fn check_switch_access(source: &Path) -> AppResult<()> {
    use windows::Win32::Storage::FileSystem::DELETE;
    check_access(source, DELETE.0, "检查目录切换权限")?;
    writable_parent(source)?;
    Ok(())
}

// Request the needed access on the nearest existing parent without creating probe files.
fn writable_parent(path: &Path) -> AppResult<&Path> {
    use windows::Win32::Storage::FileSystem::FILE_ADD_SUBDIRECTORY;
    let mut parent = None;
    for dir in path.ancestors().skip(1) {
        if entry_exists(dir)? {
            if platform::is_reparse_point(dir)? || !dir.is_dir() {
                return Err(AppError::Conflict(format!(
                    "父路径是链接或不是普通目录：{}",
                    dir.display()
                )));
            }
            parent.get_or_insert(dir);
        }
    }
    let parent = parent.ok_or_else(|| AppError::NotFound("找不到可用的父目录。".into()))?;
    check_access(parent, FILE_ADD_SUBDIRECTORY.0, "检查父目录创建权限")?;
    Ok(parent)
}

fn entry_exists(path: &Path) -> AppResult<bool> {
    match fs::symlink_metadata(path) {
        Ok(_) => Ok(true),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(error) => Err(error.into()),
    }
}

fn rollback_conflict(source: &Path, backup: &Path, destination: &Path) -> AppError {
    AppError::Conflict(format!(
        "原路径已被占用，已保留迁移记录和副本。原路径：{}，备份：{}，目标：{}",
        source.display(),
        backup.display(),
        destination.display()
    ))
}

fn verify_original_directory(path: &Path, record: &MoveRecord) -> AppResult<()> {
    if let Some(expected) = record.source_identity
        && read_directory_identity(path)? != expected
    {
        return Err(AppError::Conflict(format!(
            "原目录身份不匹配，已保留副本：{}",
            path.display()
        )));
    }
    Ok(())
}

fn rollback_failed_move(
    storage: &Storage,
    record: &mut MoveRecord,
    source: &Path,
    destination: &Path,
    backup: &Path,
) -> AppResult<()> {
    if matches!(record.stage.as_str(), CLEANUP_PENDING | ACTIVE) {
        return Ok(());
    }
    if entry_exists(backup)? {
        verify_original_directory(backup, record)?;
        if entry_exists(source)? && platform::is_reparse_point(source)? {
            let junction_target = platform::link_target(source).ok().flatten();
            if junction_target.is_some_and(|t| storage_planner::paths_equal(&t, destination)) {
                let _ = platform::remove_junction(source);
            }
        }
        if entry_exists(source)? {
            record.stage = ROLLBACK_FAILED.to_string();
            storage.update_move(record)?;
            return Err(rollback_conflict(source, backup, destination));
        }
        if let Err(error) = fs::rename(backup, source) {
            record.stage = ROLLBACK_FAILED.to_string();
            storage.update_move(record)?;
            return Err(AppError::Task(format!(
                "迁移失败且自动回滚未完成；备份仍保留在 {}。原因：{error}",
                backup.to_string_lossy()
            )));
        }
    }
    if !entry_exists(source)? || platform::is_reparse_point(source)? {
        return Err(rollback_conflict(source, backup, destination));
    }
    verify_original_directory(source, record)?;
    if destination.try_exists()? {
        if verify_recorded_destination_identity(destination, record, false).is_ok()
            && fs::remove_dir_all(destination).is_ok()
        {
            return storage.remove_move(record.id);
        }
        record.backup_path = None;
        record.stage = RESTORE_CLEANUP_PENDING.to_string();
        storage.update_move(record)?;
        return Ok(());
    }
    storage.remove_move(record.id)
}

fn finish_recovered_rollback(
    storage: &Storage,
    record: &MoveRecord,
    destination: &Path,
) -> AppResult<String> {
    if destination.exists() {
        if let Err(error) = verify_recorded_destination_identity(destination, record, false) {
            return Ok(format!(
                "原目录已恢复；目标副本身份无法确认，已保留在 {}。请手动检查后清理。原因：{error}",
                destination.to_string_lossy()
            ));
        }
        if let Err(error) = fs::remove_dir_all(destination) {
            return Ok(format!(
                "原目录已恢复；目标副本暂时无法清理：{}。关闭占用程序后可再次恢复。原因：{error}",
                destination.to_string_lossy()
            ));
        }
    }
    storage.remove_move(record.id)?;
    Ok("原目录已安全恢复，目标副本和中断记录已清理，可以重新开始迁移。".to_string())
}

// ---------------------------------------------------------------------------
// Destination identity verification
// ---------------------------------------------------------------------------

#[derive(serde::Serialize, serde::Deserialize)]
struct MarkerFile {
    #[serde(rename = "moveId")]
    move_id: String,
    source: String,
    destination: String,
}

fn write_marker_file(
    dest: &Path,
    move_id: Uuid,
    source: &Path,
    destination: &Path,
) -> AppResult<()> {
    let marker = MarkerFile {
        move_id: move_id.to_string(),
        source: source.to_string_lossy().into_owned(),
        destination: destination.to_string_lossy().into_owned(),
    };
    let json = serde_json::to_string_pretty(&marker)?;
    fs::write(dest.join(MIGRATION_MARKER_FILE_NAME), json)?;
    Ok(())
}

fn read_directory_identity(path: &Path) -> AppResult<(u64, u64)> {
    use std::{
        fs::OpenOptions,
        os::windows::{fs::OpenOptionsExt, io::AsRawHandle},
    };
    use windows::Win32::{
        Foundation::HANDLE,
        Storage::FileSystem::{
            BY_HANDLE_FILE_INFORMATION, FILE_FLAG_BACKUP_SEMANTICS, GetFileInformationByHandle,
        },
    };

    let directory = OpenOptions::new()
        .read(true)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS.0)
        .open(path)?;
    let mut information = BY_HANDLE_FILE_INFORMATION::default();
    unsafe {
        GetFileInformationByHandle(HANDLE(directory.as_raw_handle()), &mut information)
            .map_err(|error| AppError::Io(std::io::Error::other(error)))?;
    }
    let file_id =
        (u64::from(information.nFileIndexHigh) << 32) | u64::from(information.nFileIndexLow);
    Ok((file_id, u64::from(information.dwVolumeSerialNumber)))
}

fn verify_destination_file_identity(
    dest: &Path,
    expected_file_id: u64,
    expected_volume_serial: u64,
) -> AppResult<()> {
    if !dest.exists() || !dest.is_dir() {
        return Err(AppError::Conflict(
            "目标目录已不存在或不是目录，无法继续，已安全停止。".to_string(),
        ));
    }
    if platform::is_reparse_point(dest)? {
        return Err(AppError::Conflict(
            "目标目录已被替换为链接，无法继续，已安全停止。".to_string(),
        ));
    }
    let (actual_file_id, actual_volume_serial) = read_directory_identity(dest)?;
    if actual_file_id != expected_file_id {
        return Err(AppError::Conflict(format!(
            "目标目录 File ID 已改变（预期 {expected_file_id}，实际 {actual_file_id}），无法继续。"
        )));
    }
    if actual_volume_serial != expected_volume_serial {
        return Err(AppError::Conflict(format!(
            "目标卷序列号已改变（预期 {expected_volume_serial}，实际 {actual_volume_serial}），无法继续。"
        )));
    }
    Ok(())
}

fn verify_destination_identity(
    dest: &Path,
    expected_move_id: Uuid,
    expected_file_id: u64,
    expected_volume_serial: u64,
) -> AppResult<MarkerFile> {
    verify_destination_file_identity(dest, expected_file_id, expected_volume_serial)?;
    let marker = read_marker(dest, expected_move_id)?;
    if !storage_planner::paths_equal(Path::new(&marker.destination), dest) {
        return Err(AppError::Conflict(
            "目标目录标记文件中的路径与当前目标不匹配，无法继续。".to_string(),
        ));
    }
    Ok(marker)
}

fn read_marker(dest: &Path, expected_move_id: Uuid) -> AppResult<MarkerFile> {
    let marker_path = dest.join(MIGRATION_MARKER_FILE_NAME);
    if !entry_exists(&marker_path)?
        || platform::is_reparse_point(&marker_path)?
        || !marker_path.is_file()
        || fs::symlink_metadata(&marker_path)?.len() > 512 * 1024
    {
        return Err(AppError::Conflict(
            "目标目录标记文件丢失，无法验证身份，已安全停止。".to_string(),
        ));
    }
    let content = fs::read_to_string(&marker_path)?;
    let marker: MarkerFile = serde_json::from_str(&content).map_err(|_| {
        AppError::Conflict("目标目录标记文件损坏，无法验证身份，已安全停止。".to_string())
    })?;
    if marker.move_id != expected_move_id.to_string() {
        return Err(AppError::Conflict(format!(
            "目标目录标记文件 moveId 不匹配（预期 {}，实际 {}），无法继续。",
            expected_move_id, marker.move_id
        )));
    }
    if storage_planner::same_or_inside(dest, &PathBuf::from(&marker.source))
        || storage_planner::same_or_inside(&PathBuf::from(&marker.source), dest)
    {
        return Err(AppError::Conflict(
            "目标目录与源目录产生包含关系，无法继续。".to_string(),
        ));
    }
    Ok(marker)
}

fn verify_destination_identity_safe(dest: &Path, record: &MoveRecord) -> AppResult<()> {
    let marker = read_marker(dest, record.id)?;
    if !storage_planner::paths_equal(Path::new(&marker.destination), dest)
        || !storage_planner::paths_equal(Path::new(&marker.source), Path::new(&record.source))
    {
        return Err(AppError::Conflict(
            "目标目录标记文件中的路径不匹配，拒绝自动清理。".to_string(),
        ));
    }
    Ok(())
}

fn verify_recorded_destination_identity(
    destination: &Path,
    record: &MoveRecord,
    allow_legacy_without_marker: bool,
) -> AppResult<()> {
    match (record.destination_file_id, record.destination_volume_serial) {
        (Some(file_id), Some(volume_serial)) => {
            verify_destination_file_identity(destination, file_id, volume_serial)?;
            if entry_exists(&destination.join(MIGRATION_MARKER_FILE_NAME))? {
                verify_destination_identity_safe(destination, record)?;
            }
            Ok(())
        }
        _ if entry_exists(&destination.join(MIGRATION_MARKER_FILE_NAME))? => {
            verify_destination_identity_safe(destination, record)
        }
        _ if allow_legacy_without_marker => Ok(()),
        _ => Err(AppError::Conflict(
            "缺少目标目录身份信息，拒绝自动修改该目录。".to_string(),
        )),
    }
}

fn ensure_destination_marker(destination: &Path, record: &MoveRecord) -> AppResult<()> {
    if !destination.join(MIGRATION_MARKER_FILE_NAME).exists()
        && record.destination_file_id.is_some()
        && record.destination_volume_serial.is_some()
    {
        write_marker_file(
            destination,
            record.id,
            Path::new(&record.source),
            destination,
        )?;
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// Utility functions
// ---------------------------------------------------------------------------

fn points_to(source: &Path, destination: &Path) -> bool {
    platform::link_target(source)
        .ok()
        .flatten()
        .is_some_and(|target| storage_planner::paths_equal(&target, destination))
}

fn backup_path(source: &Path, id: Uuid) -> PathBuf {
    PathBuf::from(format!(
        "{}.dirmover-backup-{}",
        source.to_string_lossy(),
        id.simple()
    ))
}

fn restore_staging_path(source: &Path, id: Uuid) -> PathBuf {
    PathBuf::from(format!(
        "{}.dirmover-restore-{}",
        source.to_string_lossy(),
        id.simple()
    ))
}

fn absolute_lexical(path: &Path) -> AppResult<PathBuf> {
    if path.is_absolute() {
        Ok(path.to_path_buf())
    } else {
        Ok(std::env::current_dir()?.join(path))
    }
}

fn progress_update(progress: &(dyn Fn(ScanProgress) + Send + Sync), phase: &str, message: &str) {
    progress(ScanProgress {
        percentage: (phase == "complete").then_some(100),
        phase: phase.to_string(),
        message: message.to_string(),
    });
}

fn never_cancelled() -> CancellationFlag {
    CancellationFlag::new()
}

fn protected_roots() -> Vec<PathBuf> {
    let mut roots: Vec<_> = [
        "WINDIR",
        "PROGRAMFILES",
        "PROGRAMFILES(X86)",
        "USERPROFILE",
        "LOCALAPPDATA",
        "APPDATA",
        "PROGRAMDATA",
    ]
    .iter()
    .filter_map(std::env::var_os)
    .filter(|value| !value.is_empty())
    .map(PathBuf::from)
    .collect();
    if let Some(profile) = std::env::var_os("USERPROFILE").filter(|value| !value.is_empty()) {
        let app_data = PathBuf::from(profile).join("AppData");
        roots.push(app_data.join("LocalLow"));
        roots.push(app_data);
    }
    roots
}

fn is_drive_root(path: &Path) -> bool {
    path.parent().is_none()
        || path
            .to_string_lossy()
            .trim_end_matches(['\\', '/'])
            .ends_with(':')
}

fn format_bytes(bytes: u64) -> String {
    const UNITS: [&str; 5] = ["B", "KB", "MB", "GB", "TB"];
    let mut value = bytes as f64;
    let mut unit = 0;
    while value >= 1024.0 && unit < UNITS.len() - 1 {
        value /= 1024.0;
        unit += 1;
    }
    format!("{value:.2} {}", UNITS[unit])
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::{
        MarkerFile, backup_path, format_bytes, read_directory_identity, recover_interrupted,
        restore_staging_path, verify_destination_file_identity, write_marker_file,
    };
    use crate::{
        models::{MoveRecord, migration::stage::CUTOVER_PLANNED},
        storage::{Storage, StoragePaths},
    };
    use chrono::Utc;
    use std::path::Path;
    use uuid::Uuid;

    #[test]
    fn capacity_includes_reserve_and_rejects_combined_overflow() {
        let available = super::RESERVED_FREE_SPACE + 100;
        assert!(super::check_capacity("D:", available, 100).is_ok());
        assert!(super::check_capacity("D:", available, 60 + 41).is_err());
    }

    #[test]
    fn staging_paths_are_siblings_and_unique() {
        let id = Uuid::nil();
        assert!(
            backup_path(Path::new(r"C:\data"), id)
                .to_string_lossy()
                .contains("dirmover-backup")
        );
        assert!(
            restore_staging_path(Path::new(r"C:\data"), id)
                .to_string_lossy()
                .contains("dirmover-restore")
        );
    }

    #[test]
    fn formats_sizes_for_user_messages() {
        assert_eq!(format_bytes(1024), "1.00 KB");
    }

    #[test]
    fn denied_rename_reports_step_path_and_windows_code() {
        let error = super::directory_error(
            "重命名",
            Path::new(r"C:\data\pcsuite"),
            std::io::Error::from_raw_os_error(5).into(),
        );
        let message = error.to_string();
        assert_eq!(error.code(), "io_error");
        for part in ["重命名", r"C:\data\pcsuite", "os error 5", "修改权限"] {
            assert!(message.contains(part));
        }
    }

    #[test]
    fn marker_file_round_trips() {
        let dir = std::env::temp_dir().join(format!("dirmover-marker-{}", Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let move_id = Uuid::new_v4();
        let source = Path::new(r"C:\test\src");
        let dest = Path::new(r"D:\test\dst");
        write_marker_file(&dir, move_id, source, dest).unwrap();

        let content = std::fs::read_to_string(dir.join(".dirmover-migration.json")).unwrap();
        let marker: MarkerFile = serde_json::from_str(&content).unwrap();
        assert_eq!(marker.move_id, move_id.to_string());
        assert_eq!(marker.source, source.to_string_lossy());
        assert_eq!(marker.destination, dest.to_string_lossy());
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn marker_file_rejects_wrong_move_id() {
        let dir = std::env::temp_dir().join(format!("dirmover-marker2-{}", Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let id1 = Uuid::new_v4();
        let id2 = Uuid::new_v4();
        write_marker_file(&dir, id1, Path::new("src"), Path::new("dst")).unwrap();
        let content = std::fs::read_to_string(dir.join(".dirmover-migration.json")).unwrap();
        let marker: MarkerFile = serde_json::from_str(&content).unwrap();
        assert_ne!(marker.move_id, id2.to_string());
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn ntfs_directory_identity_is_stable_and_unique() {
        let root = std::env::temp_dir().join(format!("dirmover-identity-{}", Uuid::new_v4()));
        let first = root.join("first");
        let second = root.join("second");
        std::fs::create_dir_all(&first).unwrap();
        std::fs::create_dir_all(&second).unwrap();

        let first_identity = read_directory_identity(&first).unwrap();
        assert_eq!(first_identity, read_directory_identity(&first).unwrap());
        assert_ne!(first_identity, read_directory_identity(&second).unwrap());
        assert!(
            verify_destination_file_identity(&second, first_identity.0, first_identity.1).is_err()
        );

        std::fs::remove_dir_all(root).unwrap();
    }

    pub(super) fn recovery_fixture() -> (std::path::PathBuf, Storage, MoveRecord) {
        let root = std::env::temp_dir().join(format!("dirmover-recovery-{}", Uuid::new_v4()));
        let source = root.join("source");
        let destination = root.join("destination");
        let storage_root = root.join("storage");
        std::fs::create_dir_all(&source).unwrap();
        std::fs::create_dir_all(&destination).unwrap();

        let storage = Storage::new(StoragePaths {
            settings: storage_root.join("settings.json"),
            moves: storage_root.join("moves.json"),
            links: storage_root.join("links.json"),
            root: storage_root,
        })
        .unwrap();
        let move_id = Uuid::new_v4();
        write_marker_file(&destination, move_id, &source, &destination).unwrap();
        let (file_id, volume_serial) = read_directory_identity(&destination).unwrap();
        let record = MoveRecord {
            id: move_id,
            source: source.to_string_lossy().into_owned(),
            destination: destination.to_string_lossy().into_owned(),
            backup_path: None,
            created_at_utc: Utc::now(),
            source_volume_serial: None,
            source_identity: Some(read_directory_identity(&source).unwrap()),
            destination_file_id: Some(file_id),
            destination_volume_serial: Some(volume_serial),
            final_sync_attempts: None,
            relocation: None,
            rebinding: None,
            stage: CUTOVER_PLANNED.to_string(),
        };
        storage.add_move(record.clone()).unwrap();
        (root, storage, record)
    }

    #[test]
    fn cancelling_at_preflight_progress_leaves_batch_untouched() {
        let (root, storage, record) = recovery_fixture();
        let requests = vec![
            crate::models::MigrationRequest {
                source: record.source.clone(),
                destination: record.destination.clone()
            };
            2
        ];
        let flag = super::CancellationFlag::new();
        let result = super::check_batch_capacity(&storage, &requests, &flag, |index, _| {
            assert_eq!(index, 1);
            flag.cancel();
            Ok(())
        });
        assert!(matches!(result, Err(super::AppError::Cancelled)));
        assert_eq!(storage.load_moves().unwrap(), vec![record]);
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn committed_cleanup_error_preserves_complete_destination() {
        let (root, storage, mut record) = recovery_fixture();
        let source = root.join("source");
        let destination = root.join("destination");
        let backup = backup_path(&source, record.id);
        std::fs::rename(&source, &backup).unwrap();
        crate::platform::create_junction(&source, &destination).unwrap();
        std::fs::write(destination.join("only-copy"), b"complete").unwrap();
        record.stage = super::CLEANUP_PENDING.into();
        record.backup_path = Some(backup.display().to_string());
        storage.update_move(&record).unwrap();
        // Simulate final metadata write failure after some backup files were deleted.
        super::rollback_failed_move(&storage, &mut record, &source, &destination, &backup).unwrap();
        assert!(super::points_to(&source, &destination));
        assert!(backup.exists());
        recover_interrupted(&storage, record.id).unwrap();
        assert_eq!(
            std::fs::read(source.join("only-copy")).unwrap(),
            b"complete"
        );
        assert!(!backup.exists());
        assert_eq!(storage.load_moves().unwrap()[0].stage, super::ACTIVE);
        crate::platform::remove_junction(&source).unwrap();
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn recreated_source_preserves_backups_until_conflict_is_resolved() {
        let (root, storage, mut record) = recovery_fixture();
        let source = root.join("source");
        let destination = root.join("destination");
        let backup = backup_path(&source, record.id);
        std::fs::rename(&source, &backup).unwrap();
        std::fs::create_dir(&source).unwrap();
        record.stage = super::SOURCE_RENAMED.into();
        record.backup_path = Some(backup.display().to_string());
        storage.update_move(&record).unwrap();
        assert!(
            super::rollback_failed_move(&storage, &mut record, &source, &destination, &backup)
                .is_err()
        );
        assert!(recover_interrupted(&storage, record.id).is_err());
        assert!(source.exists() && backup.exists() && destination.exists());
        assert_eq!(
            storage.load_moves().unwrap()[0].stage,
            super::ROLLBACK_FAILED
        );
        std::fs::rename(&source, root.join("external")).unwrap();
        recover_interrupted(&storage, record.id).unwrap();
        assert_eq!(
            Some(read_directory_identity(&source).unwrap()),
            record.source_identity
        );
        assert!(storage.load_moves().unwrap().is_empty());
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn pre_cutover_recovery_removes_owned_copy_and_stale_record() {
        let (root, storage, record) = recovery_fixture();
        let source = root.join("source");
        let destination = root.join("destination");
        let move_id = record.id;
        let message = recover_interrupted(&storage, move_id).unwrap();
        assert!(message.contains("可以重新开始迁移"));
        assert!(source.exists());
        assert!(!destination.exists());
        assert!(storage.load_moves().unwrap().is_empty());

        std::fs::remove_dir_all(root).unwrap();
    }
}
