//! Repair a committed migration. Interrupted transfers have their own recovery path.
use super::relocation::{old_identity, require_junction, verify_owned};
use super::*;
use crate::models::migration::{Relocation, stage::REBINDING};
use serde::{Deserialize, Serialize};
use std::os::windows::fs::MetadataExt;
use storage_planner::{paths_equal, same_or_inside};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Action {
    Relink,
    KeepDestination,
    ReplaceLink,
    Archive,
    Disconnect,
    Locate,
    Unarchive,
}

#[derive(Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
enum Entry {
    Missing,
    Junction(String),
    Directory(String),
}

#[derive(Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Snapshot {
    source: String,
    destination: String,
    original: Entry,
    target: Entry,
    candidate: Option<String>,
    different_volume: bool,
    preserved: Option<PathBuf>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Request {
    record_id: Uuid,
    action: Action,
    expected: Option<Snapshot>,
    #[serde(default)]
    confirm_volume: bool,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Preview {
    check: Snapshot,
    status: &'static str,
    actions: Vec<Action>,
    original_info: Option<DirectoryInfo>,
    target_info: Option<DirectoryInfo>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct DirectoryInfo {
    files: u64,
    bytes: u64,
    skipped: u64,
    modified: chrono::DateTime<Utc>,
    marker: &'static str,
}

pub(super) fn require_valid(record: &MoveRecord) -> AppResult<()> {
    let check = inspect(record)?;
    if !matches!(check.target, Entry::Directory(_))
        || !matches!(check.original, Entry::Junction(ref link) if paths_equal(Path::new(link), Path::new(&record.destination)))
    {
        return Err(AppError::Conflict(
            "原位置与迁移记录不一致，请先检查异常。".into(),
        ));
    }
    Ok(())
}

fn details(path: &Path, record: &MoveRecord) -> AppResult<DirectoryInfo> {
    let metadata = fs::symlink_metadata(path)?;
    if !metadata.is_dir() || platform::is_reparse_point_from_attributes(metadata.file_attributes())
    {
        return Err(changed());
    }
    let marker = if !entry_exists(&path.join(MIGRATION_MARKER_FILE_NAME))? {
        "无标记"
    } else if read_marker(path, record.id).is_ok_and(|m| {
        paths_equal(Path::new(&m.source), Path::new(&record.source))
            && paths_equal(Path::new(&m.destination), Path::new(&record.destination))
    }) {
        "标记匹配"
    } else {
        "标记不匹配"
    };
    let stats = scanner::measure_data(path, &never_cancelled());
    Ok(DirectoryInfo {
        bytes: stats.bytes,
        files: stats.files,
        skipped: stats.links + stats.errors,
        modified: metadata.modified()?.into(),
        marker,
    })
}

fn changed() -> AppError {
    AppError::Conflict("路径、目录身份或迁移记录已变化，请重新检查。".into())
}

fn check_path(path: &Path, serial: Option<u64>) -> AppResult<()> {
    validate_local_path(path)?;
    let drive = platform::drive_info(path)?;
    if !drive.ready {
        return Err(AppError::NotFound(format!(
            "磁盘 {} 不可用，请接入或解锁后重新检查。",
            drive.root
        )));
    }
    if !drive.fixed || !drive.file_system.eq_ignore_ascii_case("NTFS") || is_drive_root(path) {
        return Err(AppError::InvalidInput(
            "仅支持固定 NTFS 磁盘上的普通目录。".into(),
        ));
    }
    if let Some(expected) = serial
        && read_directory_identity(Path::new(&drive.root))?.1 != expected
    {
        return Err(AppError::Conflict(format!(
            "{} 对应的卷已改变，请检查盘符。",
            drive.root
        )));
    }
    // Inspect parents first: even a missing leaf may be behind a redirected ancestor.
    for dir in path
        .ancestors()
        .skip(1)
        .collect::<Vec<_>>()
        .into_iter()
        .rev()
    {
        if entry_exists(dir)? && (platform::is_reparse_point(dir)? || !dir.is_dir()) {
            return Err(AppError::InvalidInput(format!(
                "父路径不是普通目录：{}",
                dir.display()
            )));
        }
    }
    Ok(())
}

fn entry(path: &Path) -> AppResult<Entry> {
    let metadata = match fs::symlink_metadata(path) {
        Ok(value) => value,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Entry::Missing),
        Err(e) => return Err(e.into()),
    };
    if platform::is_reparse_point_from_attributes(metadata.file_attributes()) {
        let target = junction::get_target(path).map_err(|e| {
            if e.kind() == std::io::ErrorKind::PermissionDenied {
                return AppError::Io(e);
            }
            AppError::InvalidInput(format!("不是可识别的目录联接：{}", path.display()))
        })?;
        return Ok(Entry::Junction(target.display().to_string()));
    }
    if !metadata.is_dir() {
        return Err(AppError::InvalidInput(format!(
            "路径被文件占用：{}",
            path.display()
        )));
    }
    let (id, volume) = read_directory_identity(path)?;
    // NTFS file IDs exceed the integer precision of the webview.
    Ok(Entry::Directory(format!("{volume:x}-{id:x}")))
}

fn require_idle(record: &MoveRecord) -> AppResult<()> {
    let source = Path::new(&record.source);
    if record.relocation.is_some()
        || record.backup_path.is_some()
        || entry_exists(&backup_path(source, record.id))?
        || entry_exists(&backup_path(Path::new(&record.destination), record.id))?
        || entry_exists(&restore_staging_path(source, record.id))?
    {
        return Err(AppError::Task(
            "存在备份、暂存目录或未完成的操作，请先核对迁移记录。".into(),
        ));
    }
    Ok(())
}

fn inspect(record: &MoveRecord) -> AppResult<Snapshot> {
    if record.stage != ACTIVE || record.rebinding.is_some() {
        return Err(AppError::Conflict("请先恢复中断操作。".into()));
    }
    let source = Path::new(&record.source);
    let dest = Path::new(&record.destination);
    check_path(source, record.source_volume_serial)?;
    check_path(dest, record.destination_volume_serial)?;
    require_idle(record)?;
    let original = entry(source)?;
    let target = entry(dest)?;
    match target {
        Entry::Junction(_) => {
            return Err(AppError::InvalidInput(
                "目标已变成联接，已停止修复。".into(),
            ));
        }
        Entry::Directory(_) => {
            if record.destination_file_id.is_none()
                && record.destination_volume_serial.is_none()
                && matches!(&original, Entry::Junction(link) if paths_equal(Path::new(link), dest))
            {
                verify_recorded_destination_identity(dest, record, true)?;
            } else {
                verify_owned(dest, record, old_identity(record)?)?;
            }
        }
        Entry::Missing => {}
    }
    Ok(Snapshot {
        source: record.source.clone(),
        destination: record.destination.clone(),
        original,
        target,
        candidate: None,
        different_volume: false,
        preserved: None,
    })
}

impl Snapshot {
    fn diagnosis(&self) -> (&'static str, &'static [Action]) {
        use Action::*;
        use Entry::*;
        if self.candidate.is_some() {
            return ("已核对新位置", &[Locate]);
        }
        match (&self.original, &self.target) {
            (Missing, Directory(_)) => ("原链接丢失", &[Relink, Archive]),
            (Missing, Missing) => ("两处均不存在", &[Locate, Archive]),
            (Directory(_), Missing) => ("仅原目录存在", &[Archive]),
            (Directory(_), Directory(_)) => ("两处均有目录", &[KeepDestination, Archive]),
            (Junction(link), target)
                if !paths_equal(Path::new(link), Path::new(&self.destination)) =>
            {
                if *target == Missing {
                    ("指向异常且目标丢失", &[Archive])
                } else {
                    ("链接指向已改变", &[ReplaceLink, Archive])
                }
            }
            (Junction(_), Missing) => ("目标丢失（断链）", &[Locate, Disconnect]),
            (Junction(_), Directory(_)) => ("有效", &[]),
            (_, Junction(_)) => ("目标是链接", &[]),
        }
    }
}

pub(super) fn status(record: &MoveRecord) -> (String, Option<&'static str>) {
    let (label, button) = match inspect(record) {
        Ok(snapshot) => {
            let (label, actions) = snapshot.diagnosis();
            let button = match actions {
                [] => None,
                [Action::Archive] => Some("移除记录"),
                [Action::KeepDestination, ..] => Some("处理冲突"),
                _ => Some("修复异常"),
            };
            return (label.into(), button);
        }
        Err(AppError::NotFound(_)) => ("磁盘不可用", "查看原因"),
        Err(AppError::Io(error)) if error.kind() == std::io::ErrorKind::PermissionDenied => {
            ("无权访问", "查看原因")
        }
        Err(AppError::InvalidInput(_)) => ("路径异常", "查看原因"),
        Err(AppError::Task(_)) => ("有待核对备份", "查看原因"),
        Err(AppError::Conflict(_)) => ("身份校验失败", "查看原因"),
        Err(_) => ("无法检查", "查看原因"),
    };
    (label.into(), Some(button))
}

fn load(storage: &Storage, id: Uuid) -> AppResult<MoveRecord> {
    storage
        .load_moves()?
        .into_iter()
        .find(|r| r.id == id)
        .ok_or_else(|| AppError::NotFound("迁移记录不存在。".into()))
}

fn check_paths(storage: &Storage, record: &MoveRecord, dest: &Path) -> AppResult<()> {
    let source = Path::new(&record.source);
    check_protected(storage, source)?;
    check_protected(storage, dest)?;
    if same_or_inside(source, dest) || same_or_inside(dest, source) {
        return Err(AppError::Conflict("原位置与目标位置不能互相包含。".into()));
    }
    check_reserved(
        storage
            .load_moves()?
            .into_iter()
            .filter(|r| r.id != record.id),
        source,
        dest,
        None,
    )
}

fn candidate_identity(
    storage: &Storage,
    record: &MoveRecord,
    path: &Path,
    resume: bool,
) -> AppResult<(u64, u64)> {
    check_path(path, None)?;
    check_paths(storage, record, path)?;
    if !matches!(entry(path)?, Entry::Directory(_)) {
        return Err(AppError::InvalidInput(
            "请指定实际存放数据的普通目录。".into(),
        ));
    }
    let identity = read_directory_identity(path)?;
    let old = old_identity(record)?;
    if identity.1 == old.1 && identity.0 != old.0 {
        return Err(AppError::Conflict(
            "同一卷内目录 File ID 不匹配，拒绝接管副本。".into(),
        ));
    }
    let marker = read_marker(path, record.id)?;
    if !paths_equal(Path::new(&marker.source), Path::new(&record.source))
        || !(paths_equal(
            Path::new(&marker.destination),
            Path::new(&record.destination),
        ) || resume && paths_equal(Path::new(&marker.destination), path))
    {
        return Err(AppError::Conflict(
            "迁移标记中的原位置或目标位置不匹配。".into(),
        ));
    }
    Ok(identity)
}

fn plan(storage: &Storage, record: &MoveRecord, candidate: Option<String>) -> AppResult<Snapshot> {
    let mut check = inspect(record)?;
    check_paths(storage, record, Path::new(&record.destination))?;
    if let Some(path) = candidate {
        if !check.diagnosis().1.contains(&Action::Locate) {
            return Err(changed());
        }
        let identity = candidate_identity(storage, record, Path::new(&path), false)?;
        check.different_volume = identity.1 != old_identity(record)?.1;
        check.target = Entry::Directory(format!("{:x}-{:x}", identity.1, identity.0));
        check.candidate = Some(path);
    } else if check
        .diagnosis()
        .1
        .iter()
        .any(|a| matches!(a, Action::KeepDestination | Action::ReplaceLink))
    {
        let base = format!("{}.dirmover-preserved-{}", check.source, record.id.simple());
        let mut path = PathBuf::from(&base);
        let mut index = 1;
        while entry_exists(&path)? {
            path = PathBuf::from(format!("{base}-{index}"));
            index += 1;
        }
        check.preserved = Some(path);
    }
    Ok(check)
}

pub fn preview(storage: &Storage, id: Uuid, candidate: Option<String>) -> AppResult<Preview> {
    let record = load(storage, id)?;
    let check = plan(storage, &record, candidate)?;
    let (status, actions) = check.diagnosis();
    let original_info = matches!(check.original, Entry::Directory(_))
        .then(|| details(Path::new(&record.source), &record))
        .transpose()?;
    let target_info = matches!(check.target, Entry::Directory(_))
        .then(|| {
            details(
                Path::new(check.candidate.as_ref().unwrap_or(&record.destination)),
                &record,
            )
        })
        .transpose()?;
    Ok(Preview {
        check,
        status,
        actions: actions.to_vec(),
        original_info,
        target_info,
    })
}

fn rename_new(from: &Path, to: &Path) -> AppResult<()> {
    use windows::{Win32::Storage::FileSystem::MoveFileW, core::HSTRING};
    // std::fs::rename can replace an existing entry. Never replace a racing application.
    unsafe {
        MoveFileW(
            &HSTRING::from(from.as_os_str()),
            &HSTRING::from(to.as_os_str()),
        )
    }
    .map_err(|error| {
        AppError::Conflict(format!(
            "无法将 {} 改名为 {}：{error}",
            from.display(),
            to.display()
        ))
    })
}

fn install(source: &Path, dest: &Path, record: &MoveRecord) -> AppResult<()> {
    verify_owned(dest, record, old_identity(record)?)?;
    if entry_exists(source)? {
        return Err(changed());
    }
    platform::create_junction(source, dest)?;
    require_junction(source, dest)
}

fn relink(storage: &Storage, record: &MoveRecord, check: &Snapshot) -> AppResult<String> {
    let source = Path::new(&record.source);
    let dest = Path::new(&record.destination);
    if writable_parent(source)? != source.parent().ok_or_else(changed)? {
        return Err(AppError::NotFound(
            "原位置的父目录不存在，请先核对并恢复父目录。".into(),
        ));
    }
    if check.original == Entry::Missing {
        install(source, dest, record)?;
        return Ok("已重建并验证原位置联接，目标数据保持原位。".into());
    }
    let preserved = check.preserved.as_deref().ok_or_else(changed)?;
    check_paths(storage, record, preserved)?;
    if same_or_inside(dest, preserved) || entry_exists(preserved)? {
        return Err(AppError::Conflict(format!(
            "保留位置已占用，请先核对：{}",
            preserved.display()
        )));
    }
    if let Entry::Junction(target) = &check.original {
        validate_local_path(Path::new(target))?;
        require_junction(source, Path::new(target))?;
    }
    rename_new(source, preserved)?;
    let result = (|| {
        if entry(preserved)? != check.original {
            return Err(changed());
        }
        install(source, dest, record)
    })();
    if let Err(error) = result {
        if let Err(rollback) = rename_new(preserved, source) {
            return Err(AppError::Conflict(format!(
                "{error} 原内容仍保留在 {}。回退未完成：{rollback}",
                preserved.display()
            )));
        }
        return Err(error);
    }
    Ok(format!(
        "已恢复原位置联接。原有内容已单独保留，未合并或删除：{}",
        preserved.display()
    ))
}

// Persist the selected identity before changing the marker. Recovery may only finish
// this binding; it must never treat a pre-existing directory as a disposable copy.
pub(super) fn resume(storage: &Storage, record: &MoveRecord) -> AppResult<String> {
    let pending = record.rebinding.as_ref().ok_or_else(changed)?;
    if record.stage != REBINDING {
        return Err(changed());
    }
    let source = Path::new(&record.source);
    let old = Path::new(&record.destination);
    let dest = Path::new(&pending.path);
    check_path(source, record.source_volume_serial)?;
    check_path(old, record.destination_volume_serial)?;
    require_idle(record)?;
    if entry_exists(old)? {
        return Err(changed());
    }
    let identity = candidate_identity(storage, record, dest, true)?;
    if pending.identity != Some(identity) {
        return Err(changed());
    }
    let original = entry(source)?;
    match &original {
        Entry::Junction(link)
            if paths_equal(Path::new(link), dest) || paths_equal(Path::new(link), old) => {}
        Entry::Missing => {}
        _ => return Err(changed()),
    }
    if writable_parent(source)? != source.parent().ok_or_else(changed)? {
        return Err(AppError::Conflict("请先恢复原位置的父目录。".into()));
    }
    let mut next = record.clone();
    next.stage = ACTIVE.into();
    next.rebinding = None;
    next.destination = pending.path.clone();
    next.destination_file_id = Some(identity.0);
    next.destination_volume_serial = Some(identity.1);
    let mut marker = read_marker(dest, record.id)?;
    if !paths_equal(Path::new(&marker.destination), dest) {
        marker.destination = next.destination.clone();
        crate::storage::replace_json(&dest.join(MIGRATION_MARKER_FILE_NAME), &marker)?;
    }
    verify_owned(dest, &next, identity)?;
    if !matches!(&original, Entry::Junction(link) if paths_equal(Path::new(link), dest)) {
        if matches!(original, Entry::Junction(_)) {
            require_junction(source, old)?;
            if entry_exists(old)? {
                return Err(changed());
            }
            platform::remove_junction(source)?;
        }
        install(source, dest, &next)?;
    }
    require_junction(source, dest)?;
    storage.update_move(&next)?;
    Ok(format!(
        "已更新记录和原位置联接，数据保留在 {}。",
        dest.display()
    ))
}

fn rebind(storage: &Storage, record: &MoveRecord, check: &Snapshot) -> AppResult<String> {
    let path = check.candidate.as_ref().ok_or_else(changed)?;
    let source = Path::new(&record.source);
    if writable_parent(source)? != source.parent().ok_or_else(changed)? {
        return Err(AppError::Conflict("请先恢复原位置的父目录。".into()));
    }
    let identity = candidate_identity(storage, record, Path::new(path), false)?;
    if check.target != Entry::Directory(format!("{:x}-{:x}", identity.1, identity.0)) {
        return Err(changed());
    }
    let mut pending = record.clone();
    pending.stage = REBINDING.into();
    pending.rebinding = Some(Relocation {
        path: path.clone(),
        identity: Some(identity),
    });
    storage.update_move(&pending)?;
    match resume(storage, &pending) {
        Ok(message) => Ok(message),
        Err(error) => {
            // Before publishing a new link we can undo the marker and the pending record.
            let dest = Path::new(path);
            let rollback = (|| -> AppResult<()> {
                if points_to(source, dest)
                    || candidate_identity(storage, record, dest, true)? != identity
                {
                    return Err(changed());
                }
                let mut marker = read_marker(dest, record.id)?;
                if paths_equal(Path::new(&marker.destination), dest) {
                    marker.destination = record.destination.clone();
                    crate::storage::replace_json(&dest.join(MIGRATION_MARKER_FILE_NAME), &marker)?;
                }
                if matches!(check.original, Entry::Junction(_)) && !entry_exists(source)? {
                    platform::create_junction(source, Path::new(&record.destination))?;
                }
                storage.update_move(record)
            })();
            match rollback {
                Ok(()) => Err(error),
                Err(reason) => Err(AppError::Conflict(format!(
                    "{error} 未能回退：{reason} 已保留数据和进度，请核对路径后使用“恢复中断操作”。"
                ))),
            }
        }
    }
}

fn apply(storage: &Storage, request: Request) -> AppResult<String> {
    let _operation = storage.try_operation_lock()?;
    let id = request.record_id;
    if request.action == Action::Unarchive {
        let record = storage
            .archived_moves()?
            .into_iter()
            .find(|r| r.id == id)
            .ok_or_else(changed)?;
        if record.stage != ACTIVE
            || record.rebinding.is_some()
            || record.relocation.is_some()
            || record.backup_path.is_some()
        {
            return Err(changed());
        }
        validate_local_path(Path::new(&record.source))?;
        validate_local_path(Path::new(&record.destination))?;
        check_paths(storage, &record, Path::new(&record.destination))?;
        storage.set_archived(&record, false)?;
        return Ok("已恢复迁移记录并重新检查，未改动联接和数据。".into());
    }
    let record = load(storage, id)?;
    let expected = request.expected.ok_or_else(changed)?;
    let check = plan(storage, &record, expected.candidate.clone())?;
    if check != expected
        || !check.diagnosis().1.contains(&request.action)
        || (check.different_volume && !request.confirm_volume)
    {
        return Err(changed());
    }
    match request.action {
        Action::Relink | Action::KeepDestination | Action::ReplaceLink => {
            relink(storage, &record, &check)
        }
        Action::Locate => rebind(storage, &record, &check),
        Action::Disconnect => {
            let source = Path::new(&record.source);
            let dest = Path::new(&record.destination);
            require_junction(source, dest)?;
            if entry_exists(dest)? {
                return Err(changed());
            }
            platform::remove_junction(source)?;
            storage
                .set_archived(&record, true)
                .map_err(|e| AppError::Conflict(format!("失效联接已移除，记录尚未归档：{e}")))?;
            Ok("仅移除了失效联接并归档记录，没有删除数据目录。".into())
        }
        Action::Archive => {
            storage.set_archived(&record, true)?;
            Ok("已移至“已归档”，未改变目录、文件或联接。".into())
        }
        Action::Unarchive => unreachable!(),
    }
}

pub fn execute(storage: &Storage, request: Request) -> AppResult<String> {
    let trace = OperationTrace::new(
        &storage.paths().root,
        "repair",
        serde_json::json!({"recordId":request.record_id, "action":request.action, "check":request.expected}),
    );
    trace.phase("recheck_and_repair");
    let result = apply(storage, request);
    trace.finish(&result);
    result
}

pub fn archived(storage: &Storage) -> AppResult<Vec<MoveRow>> {
    Ok(storage
        .archived_moves()?
        .into_iter()
        .rev()
        .map(|record| MoveRow {
            id: record.id,
            source: record.source,
            destination: record.destination,
            stage: record.stage,
            created_at_utc: record.created_at_utc,
            recovery_available: false,
            repair_label: None,
            status: "已归档".into(),
        })
        .collect())
}

#[cfg(test)]
mod tests;
