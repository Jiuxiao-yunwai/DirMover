use crate::{
    error::{AppError, AppResult},
    models::{AppSettings, DriveInfo, ManagedCategory, ManagedCategoryRow, ScanPreset},
    platform,
};
use std::path::{Component, Path, PathBuf};

pub const MANAGED_FOLDER_NAME: &str = "DirMoverData";

pub fn categories() -> Vec<ManagedCategory> {
    let profile = environment_path("USERPROFILE");
    vec![
        ManagedCategory {
            key: "Local",
            label: "AppData Local",
            source_root: environment_path("LOCALAPPDATA"),
            default_relative_root: r"AppData\Local",
        },
        ManagedCategory {
            key: "LocalLow",
            label: "AppData LocalLow",
            source_root: profile.as_ref().map(|path| {
                Path::new(path)
                    .join("AppData")
                    .join("LocalLow")
                    .to_string_lossy()
                    .into_owned()
            }),
            default_relative_root: r"AppData\LocalLow",
        },
        ManagedCategory {
            key: "Roaming",
            label: "AppData Roaming",
            source_root: environment_path("APPDATA"),
            default_relative_root: r"AppData\Roaming",
        },
        ManagedCategory {
            key: "ProgramFilesX86",
            label: "Program Files (x86)",
            source_root: environment_path("PROGRAMFILES(X86)"),
            default_relative_root: "Program Files (x86)",
        },
        ManagedCategory {
            key: "ProgramFiles",
            label: "Program Files",
            source_root: environment_path("PROGRAMFILES"),
            default_relative_root: "Program Files",
        },
        ManagedCategory {
            key: "ProgramData",
            label: "ProgramData",
            source_root: environment_path("PROGRAMDATA"),
            default_relative_root: "ProgramData",
        },
        ManagedCategory {
            key: "Other",
            label: "其他目录",
            source_root: None,
            default_relative_root: "Other",
        },
    ]
}

pub fn default_scan_root() -> String {
    environment_path("LOCALAPPDATA")
        .or_else(|| environment_path("USERPROFILE"))
        .unwrap_or_default()
}

pub fn scan_presets() -> Vec<ScanPreset> {
    [
        ("local", "AppData Local", environment_path("LOCALAPPDATA")),
        (
            "programData",
            "ProgramData",
            environment_path("PROGRAMDATA"),
        ),
        ("roaming", "AppData Roaming", environment_path("APPDATA")),
        (
            "localLow",
            "AppData LocalLow",
            environment_path("USERPROFILE").map(|profile| {
                Path::new(&profile)
                    .join("AppData")
                    .join("LocalLow")
                    .to_string_lossy()
                    .into_owned()
            }),
        ),
        (
            "programFiles",
            "Program Files",
            environment_path("PROGRAMFILES"),
        ),
        (
            "programFilesX86",
            "Program Files (x86)",
            environment_path("PROGRAMFILES(X86)"),
        ),
    ]
    .into_iter()
    .filter_map(|(key, label, path)| {
        path.map(|path| ScanPreset {
            key: key.to_string(),
            label: label.to_string(),
            path,
        })
    })
    .collect()
}

pub fn automatic_managed_root() -> Option<PathBuf> {
    let drives = platform::fixed_ntfs_drives();
    automatic_managed_root_for(&drives)
}

pub fn automatic_managed_root_for(drives: &[DriveInfo]) -> Option<PathBuf> {
    let system_root = system_drive_root();
    let system_disk = platform::physical_disk_location(Path::new(&system_root))
        .ok()
        .map(|(disk, _)| disk);
    select_automatic_drive(drives, system_disk, |root| {
        platform::physical_disk_location(Path::new(root)).ok()
    })
    .map(|drive| Path::new(&drive.root).join(MANAGED_FOLDER_NAME))
}

fn select_automatic_drive(
    drives: &[DriveInfo],
    system_disk: Option<u32>,
    disk_location: impl Fn(&str) -> Option<(u32, u32)>,
) -> Option<&DriveInfo> {
    system_disk
        .and_then(|number| {
            drives
                .iter()
                .filter_map(|drive| {
                    let (disk, partition) = disk_location(&drive.root)?;
                    (disk == number).then_some((drive, partition))
                })
                .max_by_key(|(_, partition)| *partition)
                .map(|(drive, _)| drive)
        })
        .or_else(|| {
            drives
                .iter()
                .find(|drive| path_text_equal(&drive.root, r"D:\"))
        })
        .or_else(|| {
            drives
                .iter()
                .find(|drive| path_text_equal(&drive.root, r"C:\"))
        })
}

pub fn category_for_source(source: &Path) -> ManagedCategory {
    let categories = categories();
    categories
        .iter()
        .find(|category| {
            category
                .source_root
                .as_ref()
                .is_some_and(|root| same_or_inside(source, Path::new(root)))
        })
        .cloned()
        .unwrap_or_else(|| {
            categories
                .last()
                .expect("the Other category is always present")
                .clone()
        })
}

pub fn category_root(settings: &AppSettings, category: &ManagedCategory) -> Option<PathBuf> {
    category_root_with(settings, category, automatic_managed_root)
}

fn category_root_with(
    settings: &AppSettings,
    category: &ManagedCategory,
    automatic: impl FnOnce() -> Option<PathBuf>,
) -> Option<PathBuf> {
    if let Some(overridden) = settings.category_roots.get(category.key)
        && !overridden.trim().is_empty()
    {
        return Some(PathBuf::from(overridden));
    }
    let base = settings
        .managed_root
        .as_deref()
        .filter(|value| !value.trim().is_empty())
        .map(PathBuf::from)
        .or_else(automatic)?;
    Some(base.join(category.default_relative_root))
}

pub fn managed_locations(
    settings: &AppSettings,
    automatic_root: Option<&Path>,
) -> Vec<ManagedCategoryRow> {
    categories()
        .into_iter()
        .map(|category| ManagedCategoryRow {
            key: category.key.to_string(),
            label: category.label.to_string(),
            path: category_root_with(settings, &category, || {
                automatic_root.map(Path::to_path_buf)
            })
            .map(|path| path.to_string_lossy().into_owned()),
            overridden: settings.category_roots.contains_key(category.key),
        })
        .collect()
}

pub fn destination_under_base(base: &Path, source: &Path) -> AppResult<PathBuf> {
    let category = category_for_source(source);
    destination_under_category(
        &base.join(category.default_relative_root),
        source,
        &category,
    )
}

pub fn destination_under_category(
    category_root: &Path,
    source: &Path,
    category: &ManagedCategory,
) -> AppResult<PathBuf> {
    if let Some(source_root) = &category.source_root {
        let relative = relative_path_case_insensitive(source, Path::new(source_root))?;
        return Ok(category_root.join(relative));
    }

    let root = drive_root(source)?;
    let drive_label = root
        .to_string_lossy()
        .trim_end_matches(['\\', '/'])
        .replace(':', "");
    let relative = relative_path_case_insensitive(source, &root)?;
    Ok(category_root.join(drive_label).join(relative))
}

pub fn validate_managed_root(root: &Path, source: Option<&Path>) -> AppResult<()> {
    let target_drive = platform::drive_info(root)?;
    if !target_drive.ready
        || !target_drive.fixed
        || !target_drive.file_system.eq_ignore_ascii_case("NTFS")
    {
        return Err(AppError::InvalidInput(
            "托管位置必须位于可用的固定 NTFS 分区。".to_string(),
        ));
    }
    if let Some(source) = source {
        let source_drive = platform::drive_info(source)?;
        if path_text_equal(&source_drive.root, &target_drive.root) {
            return Err(AppError::InvalidInput(
                "托管位置与源目录在同一分区，无法释放源磁盘空间。".to_string(),
            ));
        }
    }
    Ok(())
}

pub fn same_or_inside(path: &Path, parent: &Path) -> bool {
    let path = normalized_components(path);
    let parent = normalized_components(parent);
    path.len() >= parent.len()
        && path
            .iter()
            .zip(parent.iter())
            .all(|(left, right)| left.eq_ignore_ascii_case(right))
}

pub fn paths_equal(left: &Path, right: &Path) -> bool {
    let left = normalized_components(left);
    let right = normalized_components(right);
    left.len() == right.len()
        && left
            .iter()
            .zip(right.iter())
            .all(|(left, right)| left.eq_ignore_ascii_case(right))
}

fn normalized_components(path: &Path) -> Vec<String> {
    path.components()
        .filter_map(|component| match component {
            Component::Prefix(prefix) => Some(prefix.as_os_str().to_string_lossy().into_owned()),
            Component::RootDir => Some("\\".to_string()),
            Component::CurDir => None,
            Component::ParentDir => Some("..".to_string()),
            Component::Normal(value) => Some(value.to_string_lossy().into_owned()),
        })
        .collect()
}

fn relative_path_case_insensitive(path: &Path, parent: &Path) -> AppResult<PathBuf> {
    let path_components = path.components().collect::<Vec<_>>();
    let parent_components = parent.components().collect::<Vec<_>>();
    if path_components.len() < parent_components.len()
        || !path_components
            .iter()
            .zip(parent_components.iter())
            .all(|(left, right)| {
                left.as_os_str()
                    .to_string_lossy()
                    .eq_ignore_ascii_case(&right.as_os_str().to_string_lossy())
            })
    {
        return Err(AppError::InvalidInput(
            "源目录不属于所选托管分类。".to_string(),
        ));
    }
    Ok(path_components[parent_components.len()..]
        .iter()
        .map(|component| component.as_os_str())
        .collect())
}

fn drive_root(path: &Path) -> AppResult<PathBuf> {
    let value = path.to_string_lossy();
    let bytes = value.as_bytes();
    if bytes.len() >= 2 && bytes[1] == b':' && bytes[0].is_ascii_alphabetic() {
        return Ok(PathBuf::from(format!(
            "{}:\\",
            char::from(bytes[0].to_ascii_uppercase())
        )));
    }
    Err(AppError::InvalidInput(
        "路径必须位于带盘符的本地磁盘。".to_string(),
    ))
}

fn system_drive_root() -> String {
    std::env::var("SystemDrive")
        .map(|value| format!("{}\\", value.trim_end_matches(['\\', '/'])))
        .unwrap_or_else(|_| "C:\\".to_string())
}

fn environment_path(name: &str) -> Option<String> {
    std::env::var_os(name)
        .filter(|value| !value.is_empty())
        .map(|value| PathBuf::from(value).to_string_lossy().into_owned())
}

fn path_text_equal(left: &str, right: &str) -> bool {
    left.trim_end_matches(['\\', '/'])
        .eq_ignore_ascii_case(right.trim_end_matches(['\\', '/']))
}

#[cfg(test)]
mod tests {
    use super::{
        categories, category_for_source, destination_under_category, paths_equal, same_or_inside,
        select_automatic_drive,
    };
    use crate::models::DriveInfo;
    use std::path::Path;

    #[test]
    fn managed_locations_reuse_the_supplied_root_and_preserve_overrides() {
        let mut settings = crate::models::AppSettings::default();
        let automatic = Path::new(r"D:\DirMoverData");
        let rows = super::managed_locations(&settings, Some(automatic));
        assert_eq!(rows.len(), categories().len());
        assert!(rows.iter().all(|row| {
            row.path
                .as_deref()
                .is_some_and(|path| Path::new(path).starts_with(automatic))
        }));
        settings.managed_root = Some(r"E:\Managed".into());
        settings
            .category_roots
            .insert("Other".into(), r"F:\Custom".into());
        let rows = super::managed_locations(&settings, Some(automatic));
        assert_eq!(
            rows.iter()
                .find(|row| row.key == "Other")
                .unwrap()
                .path
                .as_deref(),
            Some(r"F:\Custom")
        );
        assert!(
            rows.iter()
                .filter(|row| row.key != "Other")
                .all(|row| Path::new(row.path.as_ref().unwrap()).starts_with(r"E:\Managed"))
        );
        assert!(
            super::managed_locations(&crate::models::AppSettings::default(), None)
                .iter()
                .all(|row| row.path.is_none())
        );
    }

    #[test]
    fn detects_windows_path_boundaries_case_insensitively() {
        assert!(same_or_inside(
            Path::new(r"C:\Users\A\AppData\Local\Vendor"),
            Path::new(r"c:\users\a\AppData\Local")
        ));
        assert!(!same_or_inside(
            Path::new(r"C:\Users\A\AppData\LocalElse"),
            Path::new(r"C:\Users\A\AppData\Local")
        ));
        assert!(paths_equal(Path::new(r"C:\One\"), Path::new(r"c:\one")));
    }

    #[test]
    fn preserves_legacy_category_destination_shape() {
        let source = Path::new(r"C:\Users\A\AppData\Local\Vendor");
        let category = category_for_source(source);
        if category.key == "Other" {
            // Non-Windows CI may not expose the same user environment.
            return;
        }
        let destination = destination_under_category(
            Path::new(r"Z:\DirMoverData\AppData\Local"),
            source,
            &category,
        )
        .expect("destination should be planned");
        assert!(destination.ends_with("Vendor"));
        assert!(categories().iter().any(|item| item.key == "Other"));
    }

    #[test]
    fn selects_last_partition_on_system_disk_then_falls_back_to_d_or_c() {
        let drives = ["C:\\", "D:\\", "E:\\"]
            .into_iter()
            .map(|root| DriveInfo {
                root: root.to_string(),
                file_system: "NTFS".to_string(),
                total_bytes: 1,
                free_bytes: 1,
                fixed: true,
                ready: true,
            })
            .collect::<Vec<_>>();
        let same_disk = select_automatic_drive(&drives, Some(0), |root| match root {
            "C:\\" => Some((0, 3)),
            "D:\\" => Some((1, 2)),
            "E:\\" => Some((0, 5)),
            _ => None,
        });
        assert_eq!(same_disk.map(|drive| drive.root.as_str()), Some("E:\\"));

        let fallback_d = select_automatic_drive(&drives, None, |_| None);
        assert_eq!(fallback_d.map(|drive| drive.root.as_str()), Some("D:\\"));

        let only_c = select_automatic_drive(&drives[..1], None, |_| None);
        assert_eq!(only_c.map(|drive| drive.root.as_str()), Some("C:\\"));
    }
}
