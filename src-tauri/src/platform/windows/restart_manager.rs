//! Restart Manager is used only to query registered files, never to close applications.
use crate::error::{AppError, AppResult};
use std::path::Path;
use windows::{
    Win32::{
        Foundation::{ERROR_MORE_DATA, ERROR_SUCCESS, WIN32_ERROR},
        System::RestartManager::{
            CCH_RM_SESSION_KEY, RM_PROCESS_INFO, RmEndSession, RmGetList, RmRegisterResources,
            RmStartSession,
        },
    },
    core::{HSTRING, PCWSTR, PWSTR},
};

#[derive(serde::Serialize, Debug)]
pub struct FileUser {
    pub pid: u32,
    pub name: String,
}

pub struct Session {
    handle: u32,
    paths: Vec<HSTRING>,
}

fn check(result: WIN32_ERROR) -> AppResult<()> {
    if result != ERROR_SUCCESS {
        return Err(AppError::Platform(format!(
            "Windows 占用检测失败：{}",
            std::io::Error::from_raw_os_error(result.0 as i32)
        )));
    }
    Ok(())
}

impl Session {
    pub fn start() -> AppResult<Self> {
        let mut key = [0u16; CCH_RM_SESSION_KEY as usize + 1];
        let mut handle = 0;
        unsafe { check(RmStartSession(&mut handle, None, PWSTR(key.as_mut_ptr())))? };
        Ok(Self {
            handle,
            paths: Vec::new(),
        })
    }

    pub fn register(&mut self, path: &Path) -> AppResult<()> {
        self.paths.push(HSTRING::from(path.as_os_str()));
        if self.paths.len() >= 512 {
            self.flush()?;
        }
        Ok(())
    }

    fn flush(&mut self) -> AppResult<()> {
        if !self.paths.is_empty() {
            let files: Vec<_> = self.paths.iter().map(|s| PCWSTR(s.as_ptr())).collect();
            // The backing UTF-16 strings stay alive for the entire registration.
            unsafe { check(RmRegisterResources(self.handle, Some(&files), None, None))? };
            self.paths.clear();
        }
        Ok(())
    }

    pub fn users(mut self) -> AppResult<Vec<FileUser>> {
        self.flush()?;
        let mut apps = Vec::new();
        for _ in 0..5 {
            let mut count = apps.len() as u32;
            let mut needed = 0;
            let mut reasons = 0;
            let result = unsafe {
                RmGetList(
                    self.handle,
                    &mut needed,
                    &mut count,
                    (!apps.is_empty()).then_some(apps.as_mut_ptr()),
                    &mut reasons,
                )
            };
            // New users may appear between the size query and the read.
            if result == ERROR_MORE_DATA {
                apps.resize(needed as usize, RM_PROCESS_INFO::default());
                continue;
            }
            check(result)?;
            let mut users: Vec<_> = apps
                .iter()
                .take(count as usize)
                .map(|app| {
                    let name = String::from_utf16_lossy(&app.strAppName);
                    let name = name.trim_end_matches('\0');
                    FileUser {
                        pid: app.Process.dwProcessId,
                        name: if name.is_empty() {
                            "未知程序".to_string()
                        } else {
                            name.to_string()
                        },
                    }
                })
                .collect();
            users.sort_by_key(|app| app.pid);
            users.dedup_by_key(|app| app.pid);
            return Ok(users);
        }
        Err(AppError::Task("占用进程持续变化，请重新检测。".into()))
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        unsafe {
            let _ = RmEndSession(self.handle);
        }
    }
}
