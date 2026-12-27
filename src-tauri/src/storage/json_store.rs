use super::{ProcessFileLock, scan_history::ScanHistory};
use crate::{
    error::{AppError, AppResult},
    models::{AppSettings, FolderUsagePoint, LinkRecord, LinkRow, MoveRecord},
    platform,
};
use serde::{Serialize, de::DeserializeOwned};
use std::time::Duration;
use std::{
    ffi::OsString,
    fs::{self, File, OpenOptions},
    io::{BufReader, BufWriter, Write},
    path::{Path, PathBuf},
    sync::{Arc, Mutex, MutexGuard},
};
use uuid::Uuid;

struct StorageGuard<'a> {
    _process: ProcessFileLock,
    _local: MutexGuard<'a, ()>,
}

#[derive(Clone, Debug)]
pub struct StoragePaths {
    pub root: PathBuf,
    pub settings: PathBuf,
    pub moves: PathBuf,
    pub links: PathBuf,
}

impl StoragePaths {
    pub fn discover() -> AppResult<Self> {
        let root = if let Some(override_path) = std::env::var_os("DIRMOVER_DATA_DIR") {
            PathBuf::from(override_path)
        } else {
            let home = std::env::var_os("USERPROFILE")
                .or_else(|| std::env::var_os("HOME"))
                .ok_or_else(|| AppError::Platform("无法确定当前用户的数据目录。".to_string()))?;
            PathBuf::from(home).join(".dirmover")
        };
        Ok(Self {
            settings: root.join("settings.json"),
            moves: root.join("moves.json"),
            links: root.join("links.json"),
            root,
        })
    }
}

#[derive(Clone)]
pub struct Storage {
    paths: StoragePaths,
    gate: Arc<Mutex<()>>,
}

impl Storage {
    pub fn new(paths: StoragePaths) -> AppResult<Self> {
        let storage = Self {
            paths,
            gate: Arc::new(Mutex::new(())),
        };
        storage.ensure_exists()?;
        Ok(storage)
    }

    pub fn discover() -> AppResult<Self> {
        Self::new(StoragePaths::discover()?)
    }

    pub fn paths(&self) -> &StoragePaths {
        &self.paths
    }

    pub fn ensure_exists(&self) -> AppResult<()> {
        fs::create_dir_all(&self.paths.root)?;
        platform::mark_hidden(&self.paths.root)?;
        let _guard = self.lock()?;
        if !self.paths.settings.exists() {
            write_json_atomic(&self.paths.settings, &AppSettings::default())?;
        }
        Ok(())
    }

    pub fn load_settings(&self) -> AppResult<AppSettings> {
        let _guard = self.lock()?;
        read_json_or_default(&self.paths.settings, "设置")
    }

    pub fn save_settings(&self, settings: &AppSettings) -> AppResult<()> {
        let _guard = self.lock()?;
        write_json_atomic(&self.paths.settings, settings)
    }

    pub fn track_usage(&self, snapshot: &mut crate::models::ScanSnapshot) -> AppResult<()> {
        let capacity = volume_capacity(Path::new(&snapshot.root));
        let _guard = self.lock()?;
        let path = self.paths.root.join("scan-history.json");
        let mut history: ScanHistory = read_json_or_default(&path, "扫描历史")?;
        history.record(snapshot, capacity);
        write_json_atomic(&path, &history)
    }

    pub fn folder_usage_history(&self, path: &Path) -> AppResult<Vec<FolderUsagePoint>> {
        if !path.is_absolute() {
            return Err(AppError::InvalidInput("请选择要查看的文件夹。".into()));
        }
        let capacity = volume_capacity(path);
        let _guard = self.lock()?;
        let history: ScanHistory =
            read_json_or_default(&self.paths.root.join("scan-history.json"), "扫描历史")?;
        Ok(history.points(path, capacity))
    }

    pub fn load_moves(&self) -> AppResult<Vec<MoveRecord>> {
        let _guard = self.lock()?;
        read_json_or_default(&self.paths.moves, "迁移记录")
    }

    pub fn add_move(&self, record: MoveRecord) -> AppResult<()> {
        let _guard = self.lock()?;
        let mut records: Vec<MoveRecord> = read_json_or_default(&self.paths.moves, "迁移记录")?;
        records.push(record);
        write_json_atomic(&self.paths.moves, &records)
    }

    pub fn update_move(&self, record: &MoveRecord) -> AppResult<()> {
        let _guard = self.lock()?;
        let mut records: Vec<MoveRecord> = read_json_or_default(&self.paths.moves, "迁移记录")?;
        if let Some(existing) = records.iter_mut().find(|item| item.id == record.id) {
            *existing = record.clone();
        } else {
            records.push(record.clone());
        }
        write_json_atomic(&self.paths.moves, &records)
    }

    pub fn remove_move(&self, id: Uuid) -> AppResult<()> {
        let _guard = self.lock()?;
        let mut records: Vec<MoveRecord> = read_json_or_default(&self.paths.moves, "迁移记录")?;
        records.retain(|record| record.id != id);
        write_json_atomic(&self.paths.moves, &records)
    }

    pub fn archived_moves(&self) -> AppResult<Vec<MoveRecord>> {
        let _guard = self.lock()?;
        let active: Vec<MoveRecord> = read_json_or_default(&self.paths.moves, "迁移记录")?;
        let mut archived: Vec<MoveRecord> =
            read_json_or_default(&self.paths.root.join("moves-archive.json"), "归档记录")?;
        archived.retain(|item| !active.iter().any(|record| record.id == item.id));
        Ok(archived)
    }

    pub fn set_archived(&self, record: &MoveRecord, archive: bool) -> AppResult<()> {
        let _guard = self.lock()?;
        let history = self.paths.root.join("moves-archive.json");
        let (from, to) = if archive {
            (&self.paths.moves, &history)
        } else {
            (&history, &self.paths.moves)
        };
        let mut records: Vec<MoveRecord> = read_json_or_default(from, "迁移记录")?;
        let mut target: Vec<MoveRecord> = read_json_or_default(to, "迁移记录")?;
        if !records.contains(record) || (!archive && target.iter().any(|item| item.id == record.id))
        {
            return Err(AppError::Conflict("记录已变化，请重新检查。".into()));
        }
        records.retain(|item| item.id != record.id);
        target.retain(|item| item.id != record.id);
        target.push(record.clone());
        // A crash between writes leaves two copies. The active copy always wins.
        write_json_atomic(to, &target)?;
        write_json_atomic(from, &records)
    }

    pub fn load_links(&self) -> AppResult<Vec<LinkRow>> {
        let _guard = self.lock()?;
        let records: Vec<LinkRecord> = read_json_or_default(&self.paths.links, "链接记录")?;
        Ok(records.into_iter().map(LinkRow::from).collect())
    }

    pub fn replace_links_for_root(&self, root: &Path, links: &[LinkRow]) -> AppResult<()> {
        let _guard = self.lock()?;
        let mut records: Vec<LinkRecord> = read_json_or_default(&self.paths.links, "链接记录")?;
        let root = normalized_path(root);
        records.retain(|link| normalized_text(&link.scan_root) != root);
        records.extend(links.iter().cloned().map(LinkRecord::from));
        write_json_atomic(&self.paths.links, &records)
    }

    pub fn try_operation_lock(&self) -> AppResult<ProcessFileLock> {
        ProcessFileLock::acquire(&self.paths.root.join("operation.lock"), Duration::ZERO).map_err(
            |error| {
                if error.kind() == std::io::ErrorKind::WouldBlock {
                    AppError::Conflict(
                        "另一个 DirMover 实例正在迁移、还原或恢复，请等待其完成。".to_string(),
                    )
                } else {
                    AppError::Io(error)
                }
            },
        )
    }

    fn lock(&self) -> AppResult<StorageGuard<'_>> {
        let local = self
            .gate
            .lock()
            .map_err(|_| AppError::Task("本地数据存储锁已损坏，请重新启动应用。".to_string()))?;
        let process = ProcessFileLock::acquire(
            &self.paths.root.join("storage.lock"),
            Duration::from_secs(5),
        )?;
        Ok(StorageGuard {
            _process: process,
            _local: local,
        })
    }
}

fn read_json_or_default<T>(path: &Path, label: &str) -> AppResult<T>
where
    T: DeserializeOwned + Default,
{
    if !path.try_exists()? {
        return Ok(T::default());
    }
    let file = File::open(path)?;
    serde_json::from_reader(BufReader::new(file)).map_err(|_| {
        AppError::Json(serde_json::Error::io(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            format!("{label}文件格式无效，请先备份数据后再修复。"),
        )))
    })
}

fn write_json_atomic<T>(path: &Path, value: &T) -> AppResult<()>
where
    T: Serialize + ?Sized,
{
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    replace_json(path, value)
}

pub(crate) fn replace_json<T: Serialize + ?Sized>(path: &Path, value: &T) -> AppResult<()> {
    let temporary = temporary_path(path);
    let file = OpenOptions::new()
        .create_new(true)
        .write(true)
        .open(&temporary)?;
    let result = (|| -> AppResult<()> {
        let mut writer = BufWriter::new(file);
        serde_json::to_writer_pretty(&mut writer, value)?;
        writer.write_all(b"\n")?;
        writer.flush()?;
        writer.get_ref().sync_all()?;
        drop(writer);
        platform::replace_file(&temporary, path)
    })();
    if let Err(error) = result {
        let _ = fs::remove_file(&temporary);
        return Err(error);
    }
    if let Some(parent) = path.parent() {
        let directory = File::open(parent);
        if let Ok(directory) = directory {
            let _ = directory.sync_all();
        }
    }
    Ok(())
}

fn temporary_path(path: &Path) -> PathBuf {
    let mut name = path
        .file_name()
        .map(OsString::from)
        .unwrap_or_else(|| OsString::from("dirmover"));
    name.push(format!(".{}.tmp", Uuid::new_v4().simple()));
    path.with_file_name(name)
}

// Older MFT scans could store a size larger than the entire volume.
fn volume_capacity(root: &Path) -> u64 {
    platform::drive_info(root)
        .ok()
        .filter(|drive| drive.ready && drive.total_bytes > 0)
        .map_or(u64::MAX, |drive| drive.total_bytes)
}

fn normalized_path(path: &Path) -> String {
    normalized_text(path.to_string_lossy().as_ref())
}

pub(super) fn normalized_text(path: &str) -> String {
    path.trim_end_matches(['\\', '/'])
        .replace('/', "\\")
        .to_lowercase()
}

#[cfg(test)]
mod tests {
    use super::{Storage, StoragePaths};
    use crate::{
        models::{AppSettings, MoveRecord, ScanSnapshot},
        test_support::TestDir,
    };
    use chrono::Utc;
    use std::{collections::BTreeMap, fs};
    use uuid::Uuid;

    fn history_fixture() -> (TestDir, StoragePaths, ScanSnapshot) {
        let dir = TestDir::new("history");
        let paths = StoragePaths {
            settings: dir.0.join("settings.json"),
            moves: dir.0.join("moves.json"),
            links: dir.0.join("links.json"),
            root: dir.0.clone(),
        };
        let root = dir.0.join("scan");
        fs::create_dir_all(root.join("child")).unwrap();
        let snapshot = crate::services::scanner::scan_children_by_enumeration(
            &root,
            &crate::tasks::CancellationFlag::new(),
            &|_| {},
        )
        .unwrap();
        (dir, paths, snapshot)
    }

    #[test]
    fn scan_history_keeps_legacy_baselines_and_more_than_eight_locations() {
        let (dir, paths, mut snapshot) = history_fixture();
        let root = snapshot.root.clone();
        let path = paths.root.join("scan-history.json");
        super::write_json_atomic(
            &path,
            &[(
                super::normalized_text(&root),
                BTreeMap::from([("child", 100)]),
            )],
        )
        .unwrap();

        let storage = Storage::new(paths.clone()).unwrap();
        for i in 0..10 {
            snapshot.root = dir
                .0
                .join(format!("other-{i}"))
                .to_string_lossy()
                .into_owned();
            storage.track_usage(&mut snapshot).unwrap();
            assert_eq!(snapshot.folders[0].change_bytes, None);
        }

        snapshot.root = root.to_uppercase() + "/";
        snapshot.folders[0].allocated_bytes = 120;
        Storage::new(paths)
            .unwrap()
            .track_usage(&mut snapshot)
            .unwrap();
        assert_eq!(snapshot.folders[0].change_bytes, Some(20));
    }

    #[test]
    fn direct_scan_history_includes_root_files_and_skips_incomplete_totals() {
        let (_dir, paths, original) = history_fixture();
        let root = std::path::Path::new(&original.root);
        fs::write(root.join("direct.bin"), [1; 1200]).unwrap();
        fs::write(root.join("child").join("nested.bin"), [2; 2400]).unwrap();
        let mut snapshot = crate::services::scanner::scan_children_by_enumeration(
            root,
            &crate::tasks::CancellationFlag::new(),
            &|_| {},
        )
        .unwrap();
        let total = snapshot.total_allocated_bytes();
        assert!(total > snapshot.folders[0].allocated_bytes);
        assert!(total > snapshot.root_allocated_bytes);
        let storage = Storage::new(paths.clone()).unwrap();
        storage.track_usage(&mut snapshot).unwrap();
        for (root_errors, child_errors, measured) in [(1, 0, true), (0, 1, true), (0, 0, false)] {
            snapshot.created_at_utc += chrono::TimeDelta::seconds(1);
            snapshot.root_errors = root_errors;
            snapshot.folders[0].error_count = child_errors;
            snapshot.folders[0].measured = measured;
            storage.track_usage(&mut snapshot).unwrap();
        }
        snapshot.created_at_utc += chrono::TimeDelta::seconds(1);
        snapshot.folders.clear();
        snapshot.root_allocated_bytes = 0;
        snapshot.root_files = 0;
        storage.track_usage(&mut snapshot).unwrap();
        let points = Storage::new(paths)
            .unwrap()
            .folder_usage_history(root)
            .unwrap();
        assert_eq!(points.len(), 2);
        assert_eq!(points[0].allocated_bytes, total);
        assert_eq!(points[1].allocated_bytes, 0);
    }

    #[test]
    fn folder_history_is_read_only_and_returns_only_dated_measurements_in_time_order() {
        let (_dir, paths, mut snapshot) = history_fixture();
        let folder = paths.root.join("SCAN").join("Child");
        let file = paths.root.join("scan-history.json");
        let storage = Storage::new(paths).unwrap();
        assert!(storage.folder_usage_history(&folder).unwrap().is_empty());
        assert!(!file.exists());
        let old = BTreeMap::from([("child", 64)]);
        super::write_json_atomic(&file, &[(super::normalized_text(&snapshot.root), old)]).unwrap();
        assert!(storage.folder_usage_history(&folder).unwrap().is_empty());
        let start = snapshot.created_at_utc;
        for (day, bytes, errors) in [(0, 90, 0), (1, 23, 1), (2, 0, 0)] {
            snapshot.created_at_utc = start + chrono::TimeDelta::days(day);
            snapshot.folders[0].allocated_bytes = bytes;
            snapshot.folders[0].error_count = errors;
            storage.track_usage(&mut snapshot).unwrap();
        }
        let before = fs::read(&file).unwrap();
        let points = storage.folder_usage_history(&folder).unwrap();
        assert_eq!(points.len(), 2);
        assert_eq!(points[0].created_at_utc, start);
        assert_eq!(points[0].allocated_bytes, 90);
        assert_eq!(points[1].created_at_utc, snapshot.created_at_utc);
        assert_eq!(points[1].allocated_bytes, 0);
        assert!(
            storage
                .folder_usage_history(&folder.with_file_name("other"))
                .unwrap()
                .is_empty()
        );
        assert_eq!(fs::read(&file).unwrap(), before);
        snapshot.folders.clear();
        storage.track_usage(&mut snapshot).unwrap();
        assert!(storage.folder_usage_history(&folder).unwrap().is_empty());
    }

    #[test]
    fn usage_history_survives_restart_and_skips_incomplete_measurements() {
        let (_dir, paths, mut snapshot) = history_fixture();
        // A v2.4.0 MFT scan could persist run-list bytes as a folder size.
        let old = BTreeMap::from([("child", 0x7f21_00ec_ffd9_b041_u64)]);
        super::write_json_atomic(
            &paths.root.join("scan-history.json"),
            &[(super::normalized_text(&snapshot.root), old)],
        )
        .unwrap();
        for (bytes, errors, expected) in [
            (200, 0, None),
            (0, 1, None),
            (150, 0, Some(-50)),
            (160, 0, Some(10)),
        ] {
            snapshot.folders[0].allocated_bytes = bytes;
            snapshot.folders[0].error_count = errors;
            Storage::new(paths.clone())
                .unwrap()
                .track_usage(&mut snapshot)
                .unwrap();
            assert_eq!(snapshot.folders[0].change_bytes, expected);
        }
    }

    #[test]
    fn separate_storage_instances_serialize_writes_but_allow_startup_during_operations() {
        let dir = crate::test_support::TestDir::new("storage");
        let paths = StoragePaths {
            settings: dir.0.join("settings.json"),
            moves: dir.0.join("moves.json"),
            links: dir.0.join("links.json"),
            root: dir.0.clone(),
        };
        let first = Storage::new(paths.clone()).unwrap();
        let operation = first.try_operation_lock().unwrap();
        let second = Storage::new(paths).unwrap();
        assert!(matches!(
            second.try_operation_lock(),
            Err(crate::error::AppError::Conflict(_))
        ));
        assert!(second.load_settings().is_ok());
        let write_records = |storage: Storage| {
            for _ in 0..16 {
                storage
                    .add_move(MoveRecord {
                        id: Uuid::new_v4(),
                        source: "source".into(),
                        destination: "target".into(),
                        backup_path: None,
                        created_at_utc: Utc::now(),
                        source_identity: None,
                        destination_file_id: None,
                        destination_volume_serial: None,
                        final_sync_attempts: None,
                        relocation: None,
                        rebinding: None,
                        source_volume_serial: None,
                        stage: "Preparing".into(),
                    })
                    .unwrap();
            }
        };
        std::thread::scope(|scope| {
            scope.spawn(|| write_records(first.clone()));
            scope.spawn(|| write_records(second.clone()));
        });
        assert_eq!(first.load_moves().unwrap().len(), 32);
        drop(operation);
        drop(second.try_operation_lock().unwrap());
    }

    #[test]
    fn storage_round_trips_legacy_shapes_atomically() {
        let root = std::env::temp_dir().join(format!("dirmover-storage-{}", Uuid::new_v4()));
        let paths = StoragePaths {
            settings: root.join("settings.json"),
            moves: root.join("moves.json"),
            links: root.join("links.json"),
            root: root.clone(),
        };
        let storage = Storage::new(paths).expect("storage should initialize");
        let settings = AppSettings {
            managed_root: Some(r"D:\DirMoverData".to_string()),
            category_roots: BTreeMap::new(),
        };
        storage
            .save_settings(&settings)
            .expect("settings should save");
        assert_eq!(
            storage
                .load_settings()
                .expect("settings should load")
                .managed_root,
            settings.managed_root
        );

        let record = MoveRecord {
            id: Uuid::new_v4(),
            source: r"C:\source".to_string(),
            destination: r"D:\target".to_string(),
            backup_path: None,
            created_at_utc: Utc::now(),
            source_identity: None,
            destination_file_id: None,
            destination_volume_serial: None,
            final_sync_attempts: None,
            relocation: None,
            rebinding: None,
            source_volume_serial: None,
            stage: "Preparing".to_string(),
        };
        storage.add_move(record.clone()).expect("move should save");
        assert_eq!(
            storage.load_moves().expect("moves should load")[0].id,
            record.id
        );

        fs::remove_dir_all(root).expect("temporary storage should be removable");
    }
}
