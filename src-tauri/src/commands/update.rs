use crate::{
    error::{AppError, AppResult},
    state::AppState,
};
use semver::Version;
use serde::Deserialize;
use sha2::{Digest, Sha256};
use std::{fs, io::Write, os::windows::process::CommandExt, path::PathBuf, process::Command};
use tauri::State;

const REPOSITORY: &str = "Jiuxiao-yunwai/DirMover";
const MAX_PACKAGE: usize = 128 * 1024 * 1024;

#[derive(Deserialize)]
struct Release {
    tag_name: String,
    draft: bool,
    prerelease: bool,
    assets: Vec<Asset>,
}

#[derive(Deserialize)]
struct Asset {
    name: String,
    digest: Option<String>,
}

fn system_tool(name: &str) -> AppResult<Command> {
    let root = std::env::var_os("SystemRoot")
        .ok_or_else(|| AppError::Platform("找不到 Windows 系统目录。".into()))?;
    Ok(Command::new(
        PathBuf::from(root).join("System32").join(name),
    ))
}

fn fetch(url: &str, limit: usize, timeout: &str) -> AppResult<Vec<u8>> {
    let output = system_tool("curl.exe")?
        .creation_flags(0x08000000)
        .args([
            "-q",
            "--fail",
            "--silent",
            "--show-error",
            "--location",
            "--proto",
            "=https",
            "--proto-redir",
            "=https",
            "--connect-timeout",
            "10",
            "--max-time",
            timeout,
            "--max-filesize",
            &limit.to_string(),
            "--user-agent",
            "DirMover-Updater",
            url,
        ])
        .output()?;
    if !output.status.success() || output.stdout.len() > limit {
        return Err(AppError::Task(format!(
            "无法从 GitHub 获取更新，请稍后重试。{}",
            String::from_utf8_lossy(&output.stderr).trim()
        )));
    }
    Ok(output.stdout)
}

struct Package {
    version: Version,
    name: String,
    digest: String,
}

fn select_update(release: Release, current: &Version) -> AppResult<Option<Package>> {
    let version = Version::parse(release.tag_name.trim_start_matches('v'))
        .map_err(|_| AppError::Task("发布版本号无效。".into()))?;
    if release.draft || release.prerelease || !version.pre.is_empty() || version <= *current {
        return Ok(None);
    }
    let name = format!("DirMover_{version}_x64_zh-CN.msi");
    let digest = release
        .assets
        .into_iter()
        .find(|asset| asset.name == name)
        .and_then(|asset| asset.digest)
        .and_then(|digest| digest.strip_prefix("sha256:").map(str::to_owned))
        .filter(|hash| hash.len() == 64 && hash.bytes().all(|b| b.is_ascii_hexdigit()))
        .ok_or_else(|| AppError::Task("发布页缺少可校验的 Windows x64 安装包。".into()))?;
    Ok(Some(Package {
        version,
        name,
        digest,
    }))
}

fn latest() -> AppResult<Option<Package>> {
    let url = format!("https://api.github.com/repos/{REPOSITORY}/releases/latest");
    let release = serde_json::from_slice(&fetch(&url, 2 * 1024 * 1024, "30")?)?;
    select_update(
        release,
        &Version::parse(env!("CARGO_PKG_VERSION")).expect("Cargo version"),
    )
}

#[tauri::command]
pub async fn check_update() -> AppResult<Option<String>> {
    tauri::async_runtime::spawn_blocking(|| Ok(latest()?.map(|p| p.version.to_string())))
        .await
        .map_err(|e| AppError::Task(e.to_string()))?
}

fn verify(bytes: &[u8], expected: &str) -> AppResult<()> {
    if !format!("{:x}", Sha256::digest(bytes)).eq_ignore_ascii_case(expected) {
        return Err(AppError::Conflict(
            "安装包 SHA-256 校验失败，请重新下载。".into(),
        ));
    }
    Ok(())
}

#[tauri::command]
pub async fn install_update(
    version: String,
    app: tauri::AppHandle,
    state: State<'_, AppState>,
) -> AppResult<()> {
    let state = state.inner().clone();
    tauri::async_runtime::spawn_blocking(move || {
        let package = latest()?
            .filter(|p| p.version.to_string() == version)
            .ok_or_else(|| AppError::Conflict("可用版本已变化，请重新检查。".into()))?;
        let url = format!(
            "https://github.com/{REPOSITORY}/releases/download/v{}/{}",
            package.version, package.name
        );
        let bytes = fetch(&url, MAX_PACKAGE, "300")?;
        verify(&bytes, &package.digest)?;
        let _operation = state.storage().try_operation_lock()?;
        if state.tasks().has_active_tasks()? {
            return Err(AppError::Conflict(
                "请等待后台任务完成后再安装更新。".into(),
            ));
        }
        let directory = state.storage().paths().root.join("updates");
        fs::create_dir_all(&directory)?;
        let path = directory.join(package.name);
        let mut file = fs::File::create(&path)?;
        file.write_all(&bytes)?;
        file.sync_all()?;
        drop(file);
        system_tool("msiexec.exe")?
            .arg("/i")
            .arg(&path)
            .args(["/passive", "/norestart"])
            .spawn()?;
        app.exit(0);
        Ok(())
    })
    .await
    .map_err(|e| AppError::Task(e.to_string()))?
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stable_msi_requires_a_newer_version_and_digest() {
        let release = || Release {
            tag_name: "v2.3.0".into(),
            draft: false,
            prerelease: false,
            assets: vec![Asset {
                name: "DirMover_2.3.0_x64_zh-CN.msi".into(),
                digest: Some(format!("sha256:{}", "a".repeat(64))),
            }],
        };
        assert!(
            select_update(release(), &Version::new(2, 3, 0))
                .unwrap()
                .is_none()
        );
        assert!(
            select_update(release(), &Version::parse("2.3.0-dev.1").unwrap())
                .unwrap()
                .is_some()
        );
        let mut missing = release();
        missing.assets[0].digest = None;
        assert!(select_update(missing, &Version::new(2, 2, 2)).is_err());
        assert!(verify(b"changed", &"a".repeat(64)).is_err());
    }
}
