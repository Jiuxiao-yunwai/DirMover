//! Directory preview, filesystem fallback scanning, and NTFS MFT scanning.

mod enumeration;

use crate::{
    error::{AppError, AppResult},
    models::{FolderRow, LinkRow, MoveRecord, ScanProgress, ScanSnapshot},
    platform,
    services::{migration, storage_planner},
    tasks::CancellationFlag,
};
use chrono::Utc;
use std::{
    fs,
    os::windows::fs::MetadataExt,
    path::{Component, Path},
    time::{Duration, Instant},
};
use uuid::Uuid;

const SMALL_TREE_MAX_ENTRIES: usize = 1024;
const SMALL_TREE_PROBE_TIME: Duration = Duration::from_millis(20);

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct FolderStats {
    pub bytes: u64,
    pub allocated_bytes: u64,
    pub files: u64,
    pub links: u64,
    pub errors: u64,
}

/// Logical totals and estimated allocation on the destination volume.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct MigrationStats {
    pub estimated_bytes: u64,
    pub bytes: u64,
    pub files: u64,
    pub links: u64,
    pub errors: u64,
}

pub fn list_child_folders(
    root: &Path,
    cancellation: &CancellationFlag,
) -> AppResult<Vec<FolderRow>> {
    validate_directory(root)?;
    let mut rows = Vec::new();
    for entry in fs::read_dir(root)? {
        cancellation.check()?;
        let entry = match entry {
            Ok(entry) => entry,
            Err(_) => continue,
        };
        let metadata = match entry.metadata() {
            Ok(metadata) => metadata,
            Err(_) => continue,
        };
        let is_link = platform::is_reparse_point_from_attributes(metadata.file_attributes());
        let is_directory = metadata.is_dir() || is_link;
        if !is_directory {
            continue;
        }
        let path = entry.path();
        let target = if is_link {
            platform::link_target(&path)
                .ok()
                .flatten()
                .map(|path| path.to_string_lossy().into_owned())
        } else {
            None
        };
        rows.push(FolderRow {
            name: entry.file_name().to_string_lossy().into_owned(),
            full_path: path.to_string_lossy().into_owned(),
            bytes: 0,
            allocated_bytes: 0,
            file_count: 0,
            link_count: u64::from(is_link),
            error_count: 0,
            is_link,
            link_target: target,
            note: if is_link {
                "目录链接".to_string()
            } else {
                "未扫描".to_string()
            },
            change_bytes: None,
            measured: false,
        });
    }
    rows.sort_by_cached_key(|row| row.name.to_lowercase());
    Ok(rows)
}

pub fn label_links(rows: &mut [FolderRow], moves: &[MoveRecord]) {
    for row in rows.iter_mut().filter(|row| row.is_link) {
        let source = Path::new(&row.full_path);
        let record = moves
            .iter()
            .find(|record| storage_planner::paths_equal(source, Path::new(&record.source)));
        row.note = match record {
            Some(record) if migration::is_active(record) => {
                if record.stage == crate::models::migration::stage::CLEANUP_PENDING {
                    "备份待清理"
                } else {
                    "已迁移"
                }
            }
            Some(record) if !Path::new(&record.destination).exists() => "目标丢失",
            Some(_) => "链接异常",
            None if matches!(source.try_exists(), Ok(false)) => "目标丢失",
            None => "普通链接",
        }
        .into();
    }
}

pub fn scan_children(
    root: &Path,
    moves: &[MoveRecord],
    cancellation: &CancellationFlag,
    progress: &(dyn Fn(ScanProgress) + Send + Sync),
) -> AppResult<ScanSnapshot> {
    let local_progress = |update: ScanProgress| {
        if update.phase != "complete" {
            progress(update);
        }
    };
    let mut snapshot =
        scan_children_with_probe(root, cancellation, &local_progress, SMALL_TREE_PROBE_TIME)?;
    label_links(&mut snapshot.folders, moves);
    let mut volumes = std::collections::BTreeMap::<String, Vec<(usize, &Path)>>::new();
    for record in moves {
        cancellation.check()?;
        let source = Path::new(&record.source);
        if !storage_planner::same_or_inside(source, root) {
            continue;
        }
        let Some(name) = source.components().nth(root.components().count()) else {
            continue;
        };
        let Some(row) = snapshot.folders.iter().position(|row| {
            row.name
                .eq_ignore_ascii_case(&name.as_os_str().to_string_lossy())
        }) else {
            continue;
        };
        let target = Path::new(&record.destination);
        if !migration::is_active(record) || platform::is_reparse_point(target).unwrap_or(true) {
            continue;
        }
        let volume = target
            .components()
            .next()
            .map(|part| part.as_os_str().to_string_lossy().to_uppercase())
            .unwrap_or_default();
        volumes.entry(volume).or_default().push((row, target));
    }
    // Avoid concurrent MFT reads on partitions sharing a disk. Cap peak memory at two indexes.
    let mut disks = std::collections::BTreeMap::new();
    for batch in volumes.into_values() {
        let disk = platform::physical_disk_location(batch[0].1)
            .ok()
            .map(|location| location.0);
        disks.entry(disk).or_insert_with(Vec::new).push(batch);
    }
    let groups = disks.into_values().collect::<Vec<_>>();
    for pair in groups.chunks(2) {
        let scan_disk =
            |batches: &Vec<Vec<(usize, &Path)>>| -> AppResult<Vec<(usize, FolderStats)>> {
                let mut results = Vec::new();
                for batch in batches {
                    cancellation.check()?;
                    let paths = batch.iter().map(|(_, path)| *path).collect::<Vec<_>>();
                    let stats = measure_targets(&paths, cancellation, progress)?;
                    results.extend(batch.iter().map(|(row, _)| *row).zip(stats));
                }
                Ok(results)
            };
        let results = std::thread::scope(|scope| -> AppResult<_> {
            let other = pair
                .get(1)
                .map(|group| scope.spawn(move || scan_disk(group)));
            let mut results = scan_disk(&pair[0])?;
            if let Some(worker) = other {
                results.extend(
                    worker
                        .join()
                        .map_err(|_| AppError::Task("迁移目录统计线程异常结束。".into()))??,
                );
            }
            Ok(results)
        })?;
        for (index, stats) in results {
            let row = &mut snapshot.folders[index];
            row.bytes = row.bytes.saturating_add(stats.bytes);
            row.file_count = row.file_count.saturating_add(stats.files);
            row.error_count = row.error_count.saturating_add(stats.errors);
        }
    }
    cancellation.check()?;
    progress(ScanProgress {
        percentage: Some(100),
        phase: "complete".into(),
        message: "扫描完成".into(),
    });
    Ok(snapshot)
}

fn measure_targets(
    paths: &[&Path],
    cancellation: &CancellationFlag,
    progress: &(dyn Fn(ScanProgress) + Send + Sync),
) -> AppResult<Vec<FolderStats>> {
    cancellation.check()?;
    let Some(first) = paths.first() else {
        return Ok(Vec::new());
    };
    let mut small = paths.len() <= 3;
    if small {
        for path in paths {
            if !has_small_tree(
                path,
                cancellation,
                SMALL_TREE_MAX_ENTRIES / paths.len(),
                SMALL_TREE_PROBE_TIME,
            )? {
                small = false;
                break;
            }
        }
    }
    if !small {
        let label = first
            .components()
            .next()
            .map(|part| part.as_os_str().to_string_lossy())
            .unwrap_or_default();
        let report = |mut update: ScanProgress| {
            update.message = format!(
                "{} 已迁移目录（{} 项） · {}",
                label,
                paths.len(),
                update.message
            );
            progress(update);
        };
        match platform::scan_mft_targets(
            paths,
            migration::MIGRATION_MARKER_FILE_NAME,
            cancellation,
            &report,
        ) {
            Ok(totals) => {
                return Ok(totals
                    .into_iter()
                    .map(|(bytes, files)| FolderStats {
                        bytes,
                        files,
                        ..Default::default()
                    })
                    .collect());
            }
            Err(AppError::Cancelled) => return Err(AppError::Cancelled),
            Err(_) => progress(ScanProgress {
                percentage: None,
                phase: "fallback".into(),
                message: format!("{label} 迁移目录 MFT 统计不可用，切换到兼容扫描…"),
            }),
        }
    }
    paths
        .iter()
        .map(|target| {
            cancellation.check()?;
            progress(ScanProgress {
                percentage: None,
                phase: "migration-size".into(),
                message: format!("正在统计已迁移目录的逻辑占用：{}", target.display()),
            });
            let stats = measure_data(target, cancellation);
            cancellation.check()?;
            Ok(stats)
        })
        .collect()
}

fn scan_children_with_probe(
    root: &Path,
    cancellation: &CancellationFlag,
    progress: &(dyn Fn(ScanProgress) + Send + Sync),
    probe_time: Duration,
) -> AppResult<ScanSnapshot> {
    validate_directory(root)?;
    cancellation.check()?;
    if has_small_tree(root, cancellation, SMALL_TREE_MAX_ENTRIES, probe_time)? {
        let mut snapshot = scan_children_by_enumeration(root, cancellation, progress)?;
        snapshot.engine = "快速遍历".to_string();
        return Ok(snapshot);
    }
    #[cfg(windows)]
    {
        match crate::platform::scan_mft_children(root, cancellation, progress) {
            Ok(mft) => {
                let links = mft
                    .links
                    .iter()
                    .map(|(path, is_directory)| create_link_row(path, *is_directory, root))
                    .collect::<Vec<_>>();
                let folders = mft
                    .folders
                    .into_iter()
                    .map(|folder| {
                        let path = root.join(&folder.name);
                        let target = if folder.is_reparse {
                            platform::link_target(&path)
                                .ok()
                                .flatten()
                                .map(|target| target.to_string_lossy().into_owned())
                        } else {
                            None
                        };
                        FolderRow {
                            name: folder.name,
                            full_path: path.to_string_lossy().into_owned(),
                            bytes: folder.logical_bytes,
                            allocated_bytes: folder.allocated_bytes,
                            file_count: folder.files,
                            link_count: u64::from(folder.is_reparse),
                            error_count: 0,
                            is_link: folder.is_reparse,
                            link_target: target,
                            note: if folder.is_reparse {
                                "MFT：目录链接".to_string()
                            } else {
                                "MFT 极速扫描".to_string()
                            },
                            change_bytes: None,
                            measured: true,
                        }
                    })
                    .collect();
                return Ok(ScanSnapshot {
                    id: Uuid::new_v4(),
                    root: root.to_string_lossy().into_owned(),
                    folders,
                    links,
                    root_bytes: mft.root_logical_bytes,
                    root_allocated_bytes: mft.root_allocated_bytes,
                    root_files: mft.root_files,
                    root_errors: 0,
                    engine: "NTFS MFT".to_string(),
                    created_at_utc: Utc::now(),
                });
            }
            Err(AppError::Cancelled) => return Err(AppError::Cancelled),
            Err(_) => {
                progress(ScanProgress {
                    percentage: None,
                    phase: "fallback".to_string(),
                    message: "MFT 扫描不可用，正在切换到兼容扫描…".to_string(),
                });
            }
        }
    }
    scan_children_by_enumeration(root, cancellation, progress)
}

pub fn scan_children_by_enumeration(
    root: &Path,
    cancellation: &CancellationFlag,
    progress: &(dyn Fn(ScanProgress) + Send + Sync),
) -> AppResult<ScanSnapshot> {
    enumeration::scan(root, cancellation, progress)
}

/// A bounded metadata-only probe avoids reading an entire volume's MFT for a
/// small subtree. It never queries allocated sizes or follows reparse points.
/// Large/erroring trees retain the existing MFT-then-enumeration path.
fn has_small_tree(
    root: &Path,
    cancellation: &CancellationFlag,
    max_entries: usize,
    time_limit: Duration,
) -> AppResult<bool> {
    if !root
        .components()
        .any(|part| matches!(part, Component::Normal(_)))
    {
        return Ok(false);
    }
    let started = Instant::now();
    let mut seen = 0;
    let mut pending = vec![root.to_path_buf()];
    while let Some(path) = pending.pop() {
        cancellation.check()?;
        if started.elapsed() >= time_limit {
            return Ok(false);
        }
        let entries = match fs::read_dir(path) {
            Ok(entries) => entries,
            Err(_) => return Ok(false),
        };
        for entry in entries {
            cancellation.check()?;
            if seen >= max_entries || started.elapsed() >= time_limit {
                return Ok(false);
            }
            seen += 1;
            let entry = match entry {
                Ok(entry) => entry,
                Err(_) => return Ok(false),
            };
            let metadata = match entry.metadata() {
                Ok(metadata) => metadata,
                Err(_) => return Ok(false),
            };
            let attributes = metadata.file_attributes();
            if (metadata.is_dir() || attributes & 0x10 != 0)
                && !platform::is_reparse_point_from_attributes(attributes)
            {
                pending.push(entry.path());
            }
        }
    }
    cancellation.check()?;
    Ok(started.elapsed() < time_limit)
}

#[derive(serde::Serialize)]
pub struct FileUsage {
    pub processes: Vec<platform::restart_manager::FileUser>,
    pub files: u64,
    pub skipped: u64,
}

pub fn file_usage(root: &Path) -> AppResult<FileUsage> {
    validate_directory(root)?;
    if !root.is_absolute() || platform::is_reparse_point(root)? || root.parent().is_none() {
        return Err(AppError::InvalidInput("请选择普通文件夹检测占用。".into()));
    }
    let mut session = platform::restart_manager::Session::start()?;
    let flag = CancellationFlag::new();
    let mut failure = None;
    let mut files = 0;
    let stats = measure_with(root, &flag, None, |entry| {
        let item = classify_entry(&entry.metadata()?, || 0);
        if let MeasureEntry::File { is_link: false, .. } = item {
            if let Err(error) = session.register(&entry.path()) {
                failure = Some(error);
                flag.cancel();
            } else {
                files += 1;
            }
        }
        Ok(item)
    });
    if let Some(error) = failure {
        return Err(error);
    }
    Ok(FileUsage {
        processes: if files == 0 {
            Vec::new()
        } else {
            session.users()?
        },
        files,
        skipped: stats.links + stats.errors,
    })
}

/// Estimate source allocation and target cluster usage in a single walk.
pub fn estimate_space(root: &Path, target_unit: u64) -> AppResult<(u64, u64)> {
    let mut target_bytes = 0_u64;
    let mut unreadable = None;
    let stats = measure_with(root, &CancellationFlag::new(), None, |entry| {
        let item = measure_cached_entry(entry)?;
        if let MeasureEntry::File {
            bytes,
            is_link: false,
            ..
        } = item
        {
            // Readable metadata alone does not mean Robocopy can open a locked file.
            if let Err(error) = fs::File::open(entry.path()) {
                unreadable.get_or_insert_with(|| format!("{}：{error}", entry.path().display()));
                return Err(error.into());
            }
            target_bytes = target_bytes
                .saturating_add(bytes.div_ceil(target_unit).saturating_mul(target_unit));
        }
        Ok(item)
    });
    if stats.errors > 0 || stats.links > 0 {
        return Err(AppError::Conflict(format!(
            "{} 内有 {} 个链接、{} 项无法读取，无法安全迁移。{}",
            root.display(),
            stats.links,
            stats.errors,
            unreadable.unwrap_or_default()
        )));
    }
    Ok((stats.allocated_bytes, target_bytes))
}

/// Reuse the metadata returned by Windows directory enumeration. This avoids
/// opening every entry again and querying allocation information that migration
/// never consumes. Reparse points are still classified without following them;
/// Robocopy remains responsible for reporting file-content access failures.
pub fn measure_for_migration(root: &Path, cancellation: &CancellationFlag) -> MigrationStats {
    measure_for_volume(root, cancellation, 1)
}

pub fn measure_for_volume(
    root: &Path,
    cancellation: &CancellationFlag,
    unit: u64,
) -> MigrationStats {
    let stats = measure_with(root, cancellation, None, |entry| {
        let metadata = entry.metadata()?;
        Ok(classify_entry(&metadata, || {
            metadata.len().div_ceil(unit).saturating_mul(unit)
        }))
    });
    MigrationStats {
        estimated_bytes: stats.allocated_bytes,
        bytes: stats.bytes,
        files: stats.files,
        links: stats.links,
        errors: stats.errors,
    }
}

pub(super) fn measure_data(root: &Path, cancellation: &CancellationFlag) -> FolderStats {
    measure_with(
        root,
        cancellation,
        Some(migration::MIGRATION_MARKER_FILE_NAME),
        |entry| Ok(classify_entry(&entry.metadata()?, || 0)),
    )
}

fn measure_with(
    root: &Path,
    cancellation: &CancellationFlag,
    excluded_root_file: Option<&str>,
    mut inspect: impl FnMut(&fs::DirEntry) -> AppResult<MeasureEntry>,
) -> FolderStats {
    let mut stats = FolderStats::default();
    let mut stack = vec![root.to_path_buf()];
    while let Some(current) = stack.pop() {
        if cancellation.is_cancelled() {
            break;
        }
        let excluded = excluded_root_file.filter(|_| current == root);
        let entries = match fs::read_dir(current) {
            Ok(entries) => entries,
            Err(_) => {
                stats.errors += 1;
                continue;
            }
        };
        for entry in entries {
            if cancellation.is_cancelled() {
                break;
            }
            let entry = match entry {
                Ok(entry) => entry,
                Err(_) => {
                    stats.errors += 1;
                    continue;
                }
            };
            if excluded.is_some_and(|name| entry.file_name() == name) {
                continue;
            }
            match inspect(&entry) {
                Ok(MeasureEntry::Link) => stats.links += 1,
                Ok(MeasureEntry::Directory) => stack.push(entry.path()),
                Ok(MeasureEntry::File {
                    bytes,
                    allocated_bytes,
                    is_link,
                }) => {
                    stats.bytes = stats.bytes.saturating_add(bytes);
                    stats.allocated_bytes = stats.allocated_bytes.saturating_add(allocated_bytes);
                    stats.files += 1;
                    stats.links = stats.links.saturating_add(u64::from(is_link));
                }
                Err(_) => stats.errors += 1,
            }
        }
    }
    stats
}

pub fn find_links(root: &Path, cancellation: &CancellationFlag) -> AppResult<Vec<LinkRow>> {
    validate_directory(root)?;
    let mut found = Vec::new();
    for entry in fs::read_dir(root)? {
        cancellation.check()?;
        let entry = match entry {
            Ok(entry) => entry,
            Err(_) => continue,
        };
        let metadata = match entry.metadata() {
            Ok(metadata) => metadata,
            Err(_) => continue,
        };
        let attributes = metadata.file_attributes();
        if platform::is_reparse_point_from_attributes(attributes) {
            let is_directory = metadata.is_dir() || attributes & 0x10 != 0;
            found.push(create_link_row(&entry.path(), is_directory, root));
        }
    }
    Ok(found)
}

pub fn create_link_row(path: &Path, is_directory: bool, scan_root: &Path) -> LinkRow {
    let target = platform::link_target(path).ok().flatten();
    let resolved = target.as_ref().map(|target| {
        if target.is_absolute() {
            target.clone()
        } else {
            path.parent().unwrap_or(scan_root).join(target)
        }
    });
    let valid = resolved.as_ref().is_some_and(|target| target.exists());
    LinkRow {
        kind: if is_directory {
            "目录链接".to_string()
        } else {
            "文件链接".to_string()
        },
        path: path.to_string_lossy().into_owned(),
        target: target
            .map(|target| target.to_string_lossy().into_owned())
            .unwrap_or_else(|| "无法解析".to_string()),
        state: if valid { "有效" } else { "失效" }.to_string(),
        scan_root: scan_root.to_string_lossy().into_owned(),
        detected_at_utc: Some(Utc::now()),
    }
}

enum MeasureEntry {
    Link,
    Directory,
    File {
        bytes: u64,
        allocated_bytes: u64,
        is_link: bool,
    },
}

fn measure_cached_entry(entry: &fs::DirEntry) -> AppResult<MeasureEntry> {
    let metadata = entry.metadata()?;
    Ok(classify_entry(&metadata, || {
        platform::allocated_size(&entry.path()).unwrap_or(metadata.len())
    }))
}

fn classify_entry(metadata: &fs::Metadata, allocated_bytes: impl FnOnce() -> u64) -> MeasureEntry {
    let attributes = metadata.file_attributes();
    let is_reparse = platform::is_reparse_point_from_attributes(attributes);
    let is_directory = metadata.is_dir() || attributes & 0x10 != 0;
    if is_directory {
        if is_reparse {
            MeasureEntry::Link
        } else {
            MeasureEntry::Directory
        }
    } else {
        MeasureEntry::File {
            bytes: metadata.len(),
            allocated_bytes: allocated_bytes(),
            is_link: is_reparse,
        }
    }
}

fn validate_directory(root: &Path) -> AppResult<()> {
    if root.as_os_str().is_empty() {
        return Err(AppError::InvalidInput("目录路径不能为空。".to_string()));
    }
    if !root.exists() {
        return Err(AppError::NotFound("所选目录不存在。".to_string()));
    }
    if !root.is_dir() {
        return Err(AppError::InvalidInput("所选路径不是一个目录。".to_string()));
    }
    Ok(())
}

#[cfg(test)]
mod tests;
