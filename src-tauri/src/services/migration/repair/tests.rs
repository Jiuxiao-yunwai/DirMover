use super::*;
use crate::test_support::TestDir;

fn fixture() -> (TestDir, Storage, MoveRecord, PathBuf, PathBuf) {
    let (root, storage, mut record) = super::super::tests::recovery_fixture();
    record.stage = ACTIVE.into();
    record.source_identity = None;
    storage.update_move(&record).unwrap();
    let source = PathBuf::from(&record.source);
    let dest = PathBuf::from(&record.destination);
    fs::write(dest.join("data"), b"original").unwrap();
    (TestDir(root), storage, record, source, dest)
}

fn request(id: Uuid, action: Action, preview: Preview) -> Request {
    let json = serde_json::json!({"recordId":id,"action":action,"expected":preview.check});
    serde_json::from_value(json).unwrap()
}

fn restore_record(storage: &Storage, record_id: Uuid) -> AppResult<String> {
    execute(
        storage,
        Request {
            record_id,
            action: Action::Unarchive,
            expected: None,
            confirm_volume: false,
        },
    )
}

#[test]
fn legacy_backup_identity_never_identifies_the_junction_volume() {
    let (_root, _storage, mut record, source, dest) = fixture();
    fs::remove_dir(&source).unwrap();
    platform::create_junction(&source, &dest).unwrap();
    record.source_identity = Some((1, u64::MAX));
    assert_eq!(status(&record), ("有效".into(), None));
    record.source_volume_serial = Some(u64::MAX);
    assert!(require_valid(&record).is_err());
}

#[test]
fn lost_link_can_be_rebuilt_but_not_over_an_application_that_recreated_the_directory() {
    let (_root, storage, record, source, dest) = fixture();
    fs::remove_dir(&source).unwrap();
    let info = preview(&storage, record.id, None).unwrap();
    assert_eq!(info.status, "原链接丢失");
    assert_eq!(info.target_info.as_ref().unwrap().files, 1);
    assert_eq!(info.actions, [Action::Relink, Action::Archive]);
    fs::create_dir(&source).unwrap();
    assert!(execute(&storage, request(record.id, Action::Relink, info)).is_err());
    assert!(!platform::is_reparse_point(&source).unwrap());
    fs::remove_dir(&source).unwrap();
    let info = preview(&storage, record.id, None).unwrap();
    execute(&storage, request(record.id, Action::Relink, info)).unwrap();
    require_junction(&source, &dest).unwrap();
    assert_eq!(fs::read(source.join("data")).unwrap(), b"original");
    assert_eq!(status(&record), ("有效".into(), None));
    let info = preview(&storage, record.id, None).unwrap();
    assert!(execute(&storage, request(record.id, Action::Disconnect, info)).is_err());
    require_junction(&source, &dest).unwrap();
}

#[test]
fn source_only_or_both_missing_archive_and_undo_only_change_metadata() {
    let (root, storage, record, source, dest) = fixture();
    let moved = root.0.join("saved");
    fs::rename(&dest, &moved).unwrap();
    fs::write(source.join("new"), b"keep").unwrap();
    let info = preview(&storage, record.id, None).unwrap();
    assert_eq!(info.actions, [Action::Archive]);
    execute(&storage, request(record.id, Action::Archive, info)).unwrap();
    assert!(storage.load_moves().unwrap().is_empty());
    assert_eq!(archived(&storage).unwrap()[0].id, record.id);
    assert_eq!(fs::read(source.join("new")).unwrap(), b"keep");
    let mut newer = record.clone();
    newer.id = Uuid::new_v4();
    storage.add_move(newer.clone()).unwrap();
    assert!(restore_record(&storage, record.id).is_err());
    storage.remove_move(newer.id).unwrap();
    restore_record(&storage, record.id).unwrap();
    assert_eq!(storage.load_moves().unwrap(), std::slice::from_ref(&record));
    fs::rename(&source, root.0.join("original")).unwrap();
    let info = preview(&storage, record.id, None).unwrap();
    assert_eq!(info.actions, [Action::Locate, Action::Archive]);
    execute(&storage, request(record.id, Action::Archive, info)).unwrap();
    restore_record(&storage, record.id).unwrap();
    assert!(!entry_exists(&source).unwrap() && !entry_exists(&dest).unwrap());
    assert_eq!(fs::read(moved.join("data")).unwrap(), b"original");
}

#[test]
fn dead_junction_is_not_a_missing_source_and_disconnect_never_touches_the_data() {
    let (root, storage, record, source, dest) = fixture();
    fs::remove_dir(&source).unwrap();
    platform::create_junction(&source, &dest).unwrap();
    let moved = root.0.join("saved");
    fs::rename(&dest, &moved).unwrap();
    let info = preview(&storage, record.id, None).unwrap();
    assert_eq!(info.actions, [Action::Locate, Action::Disconnect]);
    fs::rename(&moved, &dest).unwrap();
    assert!(execute(&storage, request(record.id, Action::Disconnect, info)).is_err());
    require_junction(&source, &dest).unwrap();
    fs::rename(&dest, &moved).unwrap();
    let info = preview(&storage, record.id, None).unwrap();
    execute(&storage, request(record.id, Action::Disconnect, info)).unwrap();
    assert!(!entry_exists(&source).unwrap());
    assert_eq!(storage.archived_moves().unwrap(), [record]);
    assert_eq!(fs::read(moved.join("data")).unwrap(), b"original");
}

#[test]
fn conflicting_directories_and_changed_links_are_preserved_without_merging() {
    for wrong_link in [false, true] {
        let (root, storage, record, source, dest) = fixture();
        let foreign = root.0.join("another");
        fs::create_dir(&foreign).unwrap();
        if wrong_link {
            fs::remove_dir(&source).unwrap();
            platform::create_junction(&source, &foreign).unwrap();
        } else {
            platform::create_junction(&source.join("skip"), &dest).unwrap();
        }
        fs::write(source.join("new"), b"keep").unwrap();
        let info = preview(&storage, record.id, None).unwrap();
        let preserved = info.check.preserved.clone().unwrap();
        let action = if wrong_link {
            Action::ReplaceLink
        } else {
            Action::KeepDestination
        };
        assert_eq!(info.actions, [action, Action::Archive]);
        if !wrong_link {
            assert_eq!(info.original_info.as_ref().unwrap().files, 1);
            assert_eq!(info.original_info.as_ref().unwrap().skipped, 1);
        }
        execute(&storage, request(record.id, action, info)).unwrap();
        require_junction(&source, &dest).unwrap();
        assert_eq!(fs::read(preserved.join("new")).unwrap(), b"keep");
        assert_eq!(fs::read(source.join("data")).unwrap(), b"original");
        assert!(!dest.join("new").exists());
        if wrong_link {
            require_junction(&preserved, &foreign).unwrap();
        }
    }
}

#[test]
fn rejects_replaced_or_unowned_data_pending_operations_and_redirected_ancestors() {
    let (root, storage, mut record, source, dest) = fixture();
    let info = preview(&storage, record.id, None).unwrap();
    fs::rename(&source, root.0.join("saved")).unwrap();
    fs::create_dir(&source).unwrap();
    assert!(execute(&storage, request(record.id, Action::KeepDestination, info)).is_err());
    let backup = backup_path(&source, record.id);
    fs::create_dir(&backup).unwrap();
    assert!(preview(&storage, record.id, None).is_err());
    fs::remove_dir(backup).unwrap();
    write_marker_file(&dest, record.id, &root.0.join("unrelated"), &dest).unwrap();
    assert!(preview(&storage, record.id, None).is_err());
    write_marker_file(&dest, record.id, &source, &dest).unwrap();
    let parent = root.0.join("redirect");
    platform::create_junction(&parent, &root.0).unwrap();
    let mut altered = record.clone();
    altered.source = parent.join("folder").display().to_string();
    assert!(inspect(&altered).is_err());
    record.stage = RESTORING.into();
    storage.update_move(&record).unwrap();
    assert!(preview(&storage, record.id, None).is_err());
    record.stage = ACTIVE.into();
    record.destination_volume_serial = Some(u64::MAX);
    assert!(inspect(&record).is_err());
    assert_eq!(fs::read(dest.join("data")).unwrap(), b"original");
}

#[test]
fn locating_a_moved_directory_requires_matching_marker_and_same_volume_identity() {
    let (root, storage, record, source, dest) = fixture();
    fs::remove_dir(&source).unwrap();
    platform::create_junction(&source, &dest).unwrap();
    let moved = root.0.join("moved");
    fs::rename(&dest, &moved).unwrap();
    let copy = root.0.join("copy");
    fs::create_dir(&copy).unwrap();
    write_marker_file(&copy, record.id, &source, &dest).unwrap();
    assert!(preview(&storage, record.id, Some(copy.display().to_string())).is_err());
    let path = Some(moved.display().to_string());
    write_marker_file(&moved, Uuid::new_v4(), &source, &dest).unwrap();
    assert!(preview(&storage, record.id, path.clone()).is_err());
    write_marker_file(&moved, record.id, &source, &dest).unwrap();
    let info = preview(&storage, record.id, path).unwrap();
    assert!(!info.check.different_volume);
    execute(&storage, request(record.id, Action::Locate, info)).unwrap();
    require_junction(&source, &moved).unwrap();
    let saved = load(&storage, record.id).unwrap();
    assert_eq!(Path::new(&saved.destination), moved);
    assert_eq!(status(&saved), ("有效".into(), None));
    verify_owned(&moved, &saved, old_identity(&record).unwrap()).unwrap();
    assert_eq!(fs::read(source.join("data")).unwrap(), b"original");
}

#[test]
fn repeating_conflicts_keeps_every_previous_backup_and_rejects_stale_paths() {
    let (_root, storage, record, source, dest) = fixture();
    let first = preview(&storage, record.id, None).unwrap();
    let saved = first.check.preserved.clone().unwrap();
    fs::create_dir(&saved).unwrap();
    fs::write(saved.join("file"), b"prior").unwrap();
    assert!(execute(&storage, request(record.id, Action::KeepDestination, first)).is_err());
    let next = preview(&storage, record.id, None).unwrap();
    let other = next.check.preserved.clone().unwrap();
    assert_ne!(other, saved);
    execute(&storage, request(record.id, Action::KeepDestination, next)).unwrap();
    require_junction(&source, &dest).unwrap();
    assert_eq!(fs::read(saved.join("file")).unwrap(), b"prior");
    assert!(other.is_dir());
}

#[test]
fn locked_marker_rolls_back_without_changing_the_old_link_or_leaving_temporary_files() {
    use std::os::windows::fs::OpenOptionsExt;
    let (root, storage, record, source, dest) = fixture();
    fs::remove_dir(&source).unwrap();
    platform::create_junction(&source, &dest).unwrap();
    let moved = root.0.join("locked");
    fs::rename(&dest, &moved).unwrap();
    let marker = moved.join(MIGRATION_MARKER_FILE_NAME);
    let _held = fs::OpenOptions::new()
        .read(true)
        .share_mode(1)
        .open(&marker)
        .unwrap();
    let info = preview(&storage, record.id, Some(moved.display().to_string())).unwrap();
    assert!(execute(&storage, request(record.id, Action::Locate, info)).is_err());
    assert_eq!(load(&storage, record.id).unwrap(), record);
    require_junction(&source, &dest).unwrap();
    assert_eq!(fs::read_dir(&moved).unwrap().count(), 2);
    assert_eq!(
        read_marker(&moved, record.id).unwrap().destination,
        record.destination
    );
}

#[test]
fn interrupted_rebinding_can_resume_after_marker_update_without_copy_cleanup() {
    let (root, storage, mut record, source, dest) = fixture();
    fs::remove_dir(&source).unwrap();
    let moved = root.0.join("moved");
    fs::rename(&dest, &moved).unwrap();
    record.stage = REBINDING.into();
    record.rebinding = Some(Relocation {
        path: moved.display().to_string(),
        identity: Some(read_directory_identity(&moved).unwrap()),
    });
    storage.update_move(&record).unwrap();
    write_marker_file(&moved, record.id, &source, &moved).unwrap();
    fs::create_dir(&source).unwrap();
    assert!(recover_interrupted(&storage, record.id).is_err());
    assert!(moved.join("data").is_file());
    fs::remove_dir(&source).unwrap();
    recover_interrupted(&storage, record.id).unwrap();
    require_junction(&source, &moved).unwrap();
    assert!(load(&storage, record.id).unwrap().rebinding.is_none());
    assert_eq!(fs::read(source.join("data")).unwrap(), b"original");
}

#[test]
#[ignore = "requires TEMP and the project on different writable NTFS volumes"]
fn cross_volume_locate_requires_confirmation_then_relink_and_restore() {
    let (root, storage, record, source, dest) = fixture();
    fs::remove_dir(&source).unwrap();
    fs::rename(&dest, root.0.join("saved")).unwrap();
    let moved = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("target")
        .join(format!("repair-{}", record.id));
    fs::create_dir(&moved).unwrap();
    fs::write(moved.join("data"), b"relocated").unwrap();
    write_marker_file(&moved, record.id, &source, &dest).unwrap();
    let make_request = || {
        let info = preview(&storage, record.id, Some(moved.display().to_string())).unwrap();
        assert!(info.check.different_volume);
        request(record.id, Action::Locate, info)
    };
    assert!(execute(&storage, make_request()).is_err());
    assert!(!entry_exists(&source).unwrap());
    let mut confirmed = make_request();
    confirmed.confirm_volume = true;
    execute(&storage, confirmed).unwrap();
    require_junction(&source, &moved).unwrap();
    assert_eq!(move_rows(&storage).unwrap()[0].status, "有效");
    platform::remove_junction(&source).unwrap();
    let info = preview(&storage, record.id, None).unwrap();
    execute(&storage, request(record.id, Action::Relink, info)).unwrap();
    restore_directory(&storage, record.id, &never_cancelled(), &|_| {}).unwrap();
    assert_eq!(fs::read(source.join("data")).unwrap(), b"relocated");
    assert!(!entry_exists(&moved).unwrap());
    assert!(storage.load_moves().unwrap().is_empty());
}
