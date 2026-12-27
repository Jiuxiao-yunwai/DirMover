//! The original junction always points directly to the current data directory.
use super::*;
use crate::models::migration::{
    Relocation,
    stage::{RELOCATING, RELOCATION_SWITCH, RELOCATION_VERIFIED},
};

pub(super) fn old_identity(record: &MoveRecord) -> AppResult<(u64, u64)> {
    record
        .destination_file_id
        .zip(record.destination_volume_serial)
        .ok_or_else(|| AppError::Conflict("旧记录缺少目标目录身份，无法安全验证。".into()))
}

pub(super) fn require_junction(source: &Path, target: &Path) -> AppResult<()> {
    // During cutover the old directory has already been renamed.
    if !junction::get_target(source).is_ok_and(|path| storage_planner::paths_equal(&path, target)) {
        return Err(AppError::Conflict(format!(
            "原位置的联接已改变：{}。已保留现有数据。",
            source.display()
        )));
    }
    Ok(())
}

pub(super) fn verify_owned(
    path: &Path,
    record: &MoveRecord,
    identity: (u64, u64),
) -> AppResult<()> {
    let marker = verify_destination_identity(path, record.id, identity.0, identity.1)?;
    if !storage_planner::paths_equal(Path::new(&marker.source), Path::new(&record.source)) {
        return Err(AppError::Conflict("迁移标记与原路径不匹配。".into()));
    }
    Ok(())
}

pub fn validate_relocation(
    storage: &Storage,
    id: Uuid,
    current: &Path,
    target: &Path,
) -> AppResult<MoveRecord> {
    let record = storage
        .load_moves()?
        .into_iter()
        .find(|r| r.id == id)
        .ok_or_else(|| AppError::NotFound("迁移记录不存在。".into()))?;
    let source = Path::new(&record.source);
    if record.stage != ACTIVE
        || record.relocation.is_some()
        || record.rebinding.is_some()
        || record.backup_path.is_some()
        || !storage_planner::paths_equal(current, Path::new(&record.destination))
        || entry_exists(&backup_path(current, id))?
        || entry_exists(&backup_path(source, id))?
        || entry_exists(&restore_staging_path(source, id))?
    {
        return Err(AppError::Conflict(
            "当前数据位置已变化，或有未完成的操作，请先重新检查迁移记录。".into(),
        ));
    }
    require_junction(source, current)?;
    verify_owned(current, &record, old_identity(&record)?)?;
    validate_transfer(storage, current, target, Some(id))?;
    check_switch_access(source)?;
    Ok(record)
}

pub fn relocate_directory(
    storage: &Storage,
    id: Uuid,
    current: &Path,
    target: &Path,
    cancellation: &CancellationFlag,
    progress: &(dyn Fn(ScanProgress) + Send + Sync),
) -> AppResult<MigrationOutcome> {
    let trace = OperationTrace::new(
        &storage.paths().root,
        "relocate_directory",
        serde_json::json!({"recordId":id, "from":current, "to":target}),
    );
    let result = (|| {
        let _operation = storage.try_operation_lock()?;
        cancellation.check()?;
        let mut record = validate_relocation(storage, id, current, target)?;
        let report = |phase: &str, message: &str| {
            trace.phase(phase);
            progress_update(progress, phase, message);
        };
        report("measure", "正在检查当前数据、联接和目标空间…");
        let stats =
            scanner::measure_for_volume(current, cancellation, platform::allocation_unit(target)?);
        cancellation.check()?;
        if stats.errors > 0 || stats.links > 0 {
            return Err(AppError::Conflict(
                "当前数据含有链接或不可读项目，已停止二次迁移。".into(),
            ));
        }
        let drive = platform::drive_info(target)?;
        check_capacity(&drive.root, drive.free_bytes, stats.estimated_bytes)?;
        record.stage = RELOCATING.into();
        record.relocation = Some(Relocation {
            path: target.to_string_lossy().into_owned(),
            identity: None,
        });
        storage.update_move(&record)?;

        let transfer = (|| {
            let source = Path::new(&record.source);
            let old_id = old_identity(&record)?;
            let backup = backup_path(current, id);
            fs::create_dir_all(
                target
                    .parent()
                    .ok_or_else(|| AppError::InvalidInput("目标缺少父目录。".into()))?,
            )?;
            writable_parent(target)?;
            fs::create_dir(target)?;
            let identity = read_directory_identity(target)?;
            write_marker_file(target, id, source, target)?;
            record.relocation.as_mut().unwrap().identity = Some(identity);
            storage.update_move(&record)?;
            report("copy", "正在直接复制到新分区…");
            verify_owned(current, &record, old_id)?;
            verify_owned(target, &record, identity)?;
            let copy = robocopy::run_initial_copy(current, target, cancellation, &trace, true)?;
            cancellation.check()?;
            if !copy.is_success() {
                return Err(AppError::Task(format!(
                    "二次迁移复制失败（Robocopy 退出码 {}）。",
                    copy.exit_code
                )));
            }

            cancellation.begin_commit()?;
            record.stage = RELOCATION_SWITCH.into();
            storage.update_move(&record)?;
            report("cutover", "正在暂停旧位置写入…");
            require_junction(source, current)?;
            verify_owned(current, &record, old_id)?;
            verify_owned(target, &record, identity)?;
            if entry_exists(&backup)? {
                return Err(rollback_conflict(source, &backup, target));
            }
            fs::rename(current, &backup)
                .map_err(|e| directory_error("暂存当前数据", current, e.into()))?;
            report("sync", "正在同步并校验二次迁移数据…");
            for attempt in 1..=MAX_FINAL_SYNC_ATTEMPTS {
                verify_destination_file_identity(&backup, old_id.0, old_id.1)?;
                verify_owned(target, &record, identity)?;
                let sync =
                    robocopy::run_mirror_sync(&backup, target, &never_cancelled(), &trace, true)?;
                if !sync.is_success() {
                    return Err(AppError::Task(format!(
                        "二次迁移同步失败（Robocopy 退出码 {}）。",
                        sync.exit_code
                    )));
                }
                if robocopy::run_dry_run_verify(&backup, target, &never_cancelled(), &trace, true)?
                    .is_converged()
                {
                    record.final_sync_attempts = Some(attempt as u32);
                    break;
                }
                if attempt == MAX_FINAL_SYNC_ATTEMPTS {
                    return Err(AppError::Task("旧数据仍在变化，已停止二次迁移。".into()));
                }
            }
            report("junction", "正在将原目录联接切换到新位置…");
            verify_owned(target, &record, identity)?;
            require_junction(source, current)?;
            record.stage = RELOCATION_VERIFIED.into();
            storage.update_move(&record)?;
            platform::remove_junction(source)?;
            if entry_exists(source)? {
                return Err(rollback_conflict(source, &backup, target));
            }
            platform::create_junction(source, target)?;
            report("cleanup", "正在核对新联接并清理旧副本…");
            finish(storage, &record, target, identity)
        })();

        let summary = match transfer {
            Ok(summary) => summary,
            Err(error) => {
                // Use durable state even if a metadata write failed at the switch.
                let saved = storage
                    .load_moves()?
                    .into_iter()
                    .find(|r| r.id == id)
                    .ok_or_else(|| {
                        AppError::Conflict("二次迁移记录丢失，请保留所有副本。".into())
                    })?;
                if saved.relocation.is_none() {
                    return Err(error);
                }
                let switched = points_to(Path::new(&saved.source), target);
                let message = recover(storage, &saved).map_err(|recovery| AppError::Task(format!(
                    "{error}\n自动恢复未完成：{recovery}\n请保留所有副本，在迁移记录中执行“恢复中断操作”。"
                )))?;
                if !switched {
                    return Err(error);
                }
                message
            }
        };
        report("complete", "二次迁移完成");
        Ok(MigrationOutcome {
            summary,
            record_id: Some(id),
        })
    })();
    trace.finish(&result);
    result
}

fn finish(
    storage: &Storage,
    record: &MoveRecord,
    target: &Path,
    identity: (u64, u64),
) -> AppResult<String> {
    let backup = backup_path(Path::new(&record.destination), record.id);
    let source = Path::new(&record.source);
    let old_id = old_identity(record)?;
    require_junction(source, target)?;
    verify_owned(target, record, identity)?;
    verify_destination_file_identity(&backup, old_id.0, old_id.1)?;
    let mut next = record.clone();
    next.destination = target.to_string_lossy().into_owned();
    next.destination_file_id = Some(identity.0);
    next.destination_volume_serial = Some(identity.1);
    next.source_identity = Some(old_id);
    next.backup_path = Some(backup.to_string_lossy().into_owned());
    next.relocation = None;
    next.stage = CLEANUP_PENDING.into();
    storage.update_move(&next)?;
    // After commit, failure means pending cleanup, never a rollback of live data.
    let cleanup = (|| -> AppResult<()> {
        require_junction(source, target)?;
        verify_owned(target, &next, identity)?;
        verify_original_directory(&backup, &next)?;
        fs::remove_dir_all(&backup)?;
        next.backup_path = None;
        next.stage = ACTIVE.into();
        storage.update_move(&next)
    })();
    match cleanup {
        Ok(()) => Ok(format!(
            "二次迁移完成，原位置已直接指向 {}。",
            target.display()
        )),
        Err(error) => Ok(format!(
            "二次迁移已生效，旧备份待清理：{}。{error}",
            backup.display()
        )),
    }
}

pub(super) fn recover(storage: &Storage, record: &MoveRecord) -> AppResult<String> {
    let pending = record
        .relocation
        .as_ref()
        .ok_or_else(|| AppError::Conflict("缺少二次迁移记录。".into()))?;
    let source = Path::new(&record.source);
    let current = Path::new(&record.destination);
    let target = Path::new(&pending.path);
    let backup = backup_path(current, record.id);
    let old_id = old_identity(record)?;
    if [source, current, target]
        .iter()
        .any(|path| !path.is_absolute() || is_drive_root(path))
        || pending.identity == Some(old_id)
        || [source, current, &backup].iter().any(|path| {
            storage_planner::same_or_inside(path, target)
                || storage_planner::same_or_inside(target, path)
        })
    {
        return Err(AppError::Conflict(
            "二次迁移路径或身份冲突，已保留全部副本。".into(),
        ));
    }
    let switching = matches!(
        record.stage.as_str(),
        RELOCATION_SWITCH | RELOCATION_VERIFIED
    );
    if !switching && record.stage != RELOCATING {
        return Err(AppError::Conflict(
            "二次迁移阶段异常，已保留全部副本。".into(),
        ));
    }
    if record.stage == RELOCATION_VERIFIED && points_to(source, target) {
        return finish(
            storage,
            record,
            target,
            pending
                .identity
                .ok_or_else(|| AppError::Conflict("缺少新目标身份。".into()))?,
        );
    }
    if entry_exists(source)? {
        require_junction(source, current)?;
    } else if !switching {
        return Err(rollback_conflict(source, &backup, target));
    }
    if switching && entry_exists(&backup)? {
        if entry_exists(current)? {
            return Err(rollback_conflict(current, &backup, target));
        }
        verify_destination_file_identity(&backup, old_id.0, old_id.1)?;
        fs::rename(&backup, current)?;
    }
    verify_owned(current, record, old_id)?;
    if !entry_exists(source)? {
        platform::create_junction(source, current)?;
    }
    require_junction(source, current)?;
    if entry_exists(target)? {
        let identity = pending.identity.ok_or_else(|| {
            AppError::Conflict(format!("无法确认新副本身份，已保留 {}。", target.display()))
        })?;
        verify_owned(target, record, identity)?;
        fs::remove_dir_all(target)?;
    }
    let mut restored = record.clone();
    restored.stage = ACTIVE.into();
    restored.relocation = None;
    storage.update_move(&restored)?;
    Ok("已撤销未完成的二次迁移，原联接和旧数据保持有效。".into())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{storage::StoragePaths, test_support::TestDir};

    fn storage(root: &Path) -> Storage {
        let state = root.join("state");
        Storage::new(StoragePaths {
            moves: state.join("moves.json"),
            settings: state.join("settings.json"),
            links: state.join("links.json"),
            root: state,
        })
        .unwrap()
    }

    fn interrupted() -> (TestDir, Storage, MoveRecord, PathBuf) {
        let temp = TestDir::new("relocation-recovery");
        let storage = storage(&temp.0);
        let source = temp.0.join("original");
        let old = temp.0.join("old");
        let new = temp.0.join("new");
        let id = Uuid::new_v4();
        for path in [&old, &new] {
            fs::create_dir(path).unwrap();
            fs::write(path.join("data"), b"original").unwrap();
            write_marker_file(path, id, &source, path).unwrap();
        }
        let (file_id, serial) = read_directory_identity(&old).unwrap();
        let record = MoveRecord {
            id,
            source: source.display().to_string(),
            destination: old.display().to_string(),
            source_volume_serial: None,
            source_identity: None,
            destination_file_id: Some(file_id),
            destination_volume_serial: Some(serial),
            backup_path: None,
            created_at_utc: Utc::now(),
            final_sync_attempts: Some(1),
            stage: RELOCATION_VERIFIED.into(),
            rebinding: None,
            relocation: Some(Relocation {
                path: new.display().to_string(),
                identity: Some(read_directory_identity(&new).unwrap()),
            }),
        };
        storage.add_move(record.clone()).unwrap();
        fs::rename(&old, backup_path(&old, id)).unwrap();
        (temp, storage, record, new)
    }

    #[test]
    fn interrupted_switch_recovers_old_data_and_missing_or_dangling_junction() {
        for dangling in [true, false] {
            let (_dir, storage, record, new) = interrupted();
            let source = Path::new(&record.source);
            let old = Path::new(&record.destination);
            if dangling {
                platform::create_junction(source, old).unwrap();
            }
            assert!(move_rows(&storage).unwrap()[0].recovery_available);
            recover_interrupted(&storage, record.id).unwrap();
            require_junction(source, old).unwrap();
            assert_eq!(fs::read(source.join("data")).unwrap(), b"original");
            assert!(!new.exists());
            assert_eq!(storage.load_moves().unwrap()[0].stage, ACTIVE);
        }
    }

    #[test]
    fn verified_switch_preserves_new_writes_when_recovered() {
        let (_dir, storage, record, new) = interrupted();
        let source = Path::new(&record.source);
        platform::create_junction(source, &new).unwrap();
        fs::write(source.join("new-data"), b"live").unwrap();
        recover_interrupted(&storage, record.id).unwrap();
        let saved = storage.load_moves().unwrap().pop().unwrap();
        assert_eq!(Path::new(&saved.destination), new);
        assert_eq!(saved.id, record.id);
        assert_eq!(saved.stage, ACTIVE);
        assert_eq!(fs::read(source.join("new-data")).unwrap(), b"live");
        assert!(!backup_path(Path::new(&record.destination), record.id).exists());
    }

    #[test]
    fn unverified_switch_or_replaced_destination_never_removes_the_old_copy() {
        let (temp, storage, mut record, new) = interrupted();
        let source = Path::new(&record.source);
        let backup = backup_path(Path::new(&record.destination), record.id);
        platform::create_junction(source, &new).unwrap();
        record.stage = RELOCATION_SWITCH.into();
        storage.update_move(&record).unwrap();
        assert!(recover_interrupted(&storage, record.id).is_err());
        assert!(backup.is_dir());
        record.stage = RELOCATION_VERIFIED.into();
        storage.update_move(&record).unwrap();
        fs::rename(&new, temp.0.join("real")).unwrap();
        fs::create_dir(&new).unwrap();
        fs::write(new.join("foreign"), b"keep").unwrap();
        assert!(recover_interrupted(&storage, record.id).is_err());
        assert_eq!(fs::read(backup.join("data")).unwrap(), b"original");
        assert_eq!(fs::read(new.join("foreign")).unwrap(), b"keep");
    }

    #[test]
    fn foreign_junction_or_recreated_source_keeps_both_copies() {
        let (temp, storage, record, new) = interrupted();
        let source = Path::new(&record.source);
        let foreign = temp.0.join("foreign");
        fs::create_dir(&foreign).unwrap();
        platform::create_junction(source, &foreign).unwrap();
        assert!(recover_interrupted(&storage, record.id).is_err());
        require_junction(source, &foreign).unwrap();
        platform::remove_junction(source).unwrap();
        fs::create_dir(source).unwrap();
        assert!(recover_interrupted(&storage, record.id).is_err());
        assert!(new.is_dir());
        assert!(backup_path(Path::new(&record.destination), record.id).is_dir());
    }

    #[test]
    #[ignore = "requires TEMP and the project on different writable NTFS volumes"]
    fn cross_volume_move_relocate_and_restore() {
        let temp = TestDir::new("relocation");
        let storage = storage(&temp.0);
        let source = temp.0.join("原位置");
        let target = temp.0.join("新位置");
        let current = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("target")
            .join(format!("relocation-{}", Uuid::new_v4()));
        fs::create_dir_all(source.join("nested")).unwrap();
        fs::write(source.join("data.bin"), [3; 4000]).unwrap();
        let nested = Path::new("nested").join(MIGRATION_MARKER_FILE_NAME);
        fs::write(source.join(&nested), b"user file").unwrap();
        assert!(validate_move(&storage, &source, &target).is_err());
        assert!(validate_move(&storage, &source, &current.join("..").join("unsafe")).is_err());
        validate_move(&storage, &source, &current).unwrap();
        assert!(!current.exists());
        assert!(storage.load_moves().unwrap().is_empty());
        let id = move_directory(
            &storage,
            &source,
            &current,
            &CancellationFlag::new(),
            &|_| {},
        )
        .unwrap()
        .record_id
        .unwrap();
        require_junction(&source, &current).unwrap();
        assert!(validate_relocation(&storage, id, &source, &target).is_err());
        assert!(validate_relocation(&storage, id, &current, &current.join("nested")).is_err());
        fs::create_dir(&target).unwrap();
        assert!(validate_relocation(&storage, id, &current, &target).is_err());
        fs::remove_dir(&target).unwrap();
        let cancelled = CancellationFlag::new();
        let cancel = |event: ScanProgress| {
            if event.phase == "copy" {
                cancelled.cancel();
            }
        };
        let result = relocate_directory(&storage, id, &current, &target, &cancelled, &cancel);
        assert!(matches!(result, Err(AppError::Cancelled)), "{result:?}");
        assert!(!target.exists());
        require_junction(&source, &current).unwrap();
        let change = |event: ScanProgress| {
            if event.phase == "cutover" {
                fs::write(source.join("last.txt"), b"last write").unwrap();
            }
        };
        relocate_directory(
            &storage,
            id,
            &current,
            &target,
            &CancellationFlag::new(),
            &change,
        )
        .unwrap();
        require_junction(&source, &target).unwrap();
        assert!(!current.exists());
        assert_eq!(fs::read(source.join("last.txt")).unwrap(), b"last write");
        assert_eq!(fs::read(source.join(&nested)).unwrap(), b"user file");
        let rows = storage.load_moves().unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].id, id);
        assert_eq!(rows[0].stage, ACTIVE);
        assert!(rows[0].relocation.is_none());
        assert_eq!(
            rows[0].source_volume_serial,
            Some(read_directory_identity(&temp.0).unwrap().1)
        );
        assert_eq!(move_rows(&storage).unwrap()[0].status, "有效");
        restore_directory(&storage, id, &CancellationFlag::new(), &|_| {}).unwrap();
        assert!(storage.load_moves().unwrap().is_empty());
        assert!(!platform::is_reparse_point(&source).unwrap());
        assert!(!source.join(MIGRATION_MARKER_FILE_NAME).exists());
        assert_eq!(fs::read(source.join("data.bin")).unwrap(), [3; 4000]);
        assert_eq!(fs::read(source.join(nested)).unwrap(), b"user file");
        assert!(!target.exists());
    }
}
