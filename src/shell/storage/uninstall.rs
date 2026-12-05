//! Launch an interactive uninstaller for a verified installation.

use std::os::windows::io::{FromRawHandle, OwnedHandle};
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, ensure};
use windows::Win32::System::SystemInformation::GetSystemDirectoryW;
use windows::Win32::UI::Shell::{SEE_MASK_FLAG_NO_UI, SEE_MASK_NOCLOSEPROCESS, SHELLEXECUTEINFOW, ShellExecuteExW};
use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;
use windows::core::{GUID, HSTRING, PCWSTR};

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum UninstallCommand {
    Msi(String),
    Executable { path: PathBuf, parameters: String },
}

impl UninstallCommand {
    pub fn from_registration(key: &str, msi: bool, command: &str, install_dir: &Path) -> Option<Self> {
        if msi {
            let code = key.strip_prefix('{')?.strip_suffix('}')?;
            return GUID::try_from(code).ok().map(|_| Self::Msi(key.to_ascii_uppercase()));
        }

        let (file, parameters) = split_executable(command)?;
        let candidate = super::registry_path(file)?;
        let path = std::fs::canonicalize(candidate).ok()?;
        let root = std::fs::canonicalize(install_dir).ok()?;
        if !path.is_file() || !path.starts_with(&root) || !interactive_executable(&path, parameters) {
            return None;
        }
        let path = path.to_string_lossy();
        Some(Self::Executable {
            path: PathBuf::from(path.strip_prefix(r"\\?\").unwrap_or(&path)),
            parameters: parameters.into(),
        })
    }

    pub fn launch(&self) -> Result<Option<OwnedHandle>> {
        let (path, parameters) = match self {
            Self::Msi(code) => {
                let mut buffer = [0u16; 260];
                let length = unsafe { GetSystemDirectoryW(Some(&mut buffer)) } as usize;
                ensure!((1..buffer.len()).contains(&length), "无法找到 Windows Installer");
                let system = String::from_utf16_lossy(&buffer[..length]);
                (PathBuf::from(system).join("msiexec.exe"), format!("/x {code} /norestart"))
            }
            Self::Executable { path, parameters } => (path.clone(), parameters.clone()),
        };
        let wide_path = HSTRING::from(path.as_os_str());
        let directory = HSTRING::from(path.parent().context("无法定位卸载程序目录")?.as_os_str());
        let parameters = HSTRING::from(parameters);
        let verb = HSTRING::from("open");
        let mut info = SHELLEXECUTEINFOW {
            cbSize: std::mem::size_of::<SHELLEXECUTEINFOW>() as u32,
            fMask: SEE_MASK_NOCLOSEPROCESS | SEE_MASK_FLAG_NO_UI,
            hwnd: crate::platform::hwnd(),
            lpVerb: PCWSTR(verb.as_ptr()),
            lpFile: PCWSTR(wide_path.as_ptr()),
            lpParameters: PCWSTR(parameters.as_ptr()),
            lpDirectory: PCWSTR(directory.as_ptr()),
            nShow: SW_SHOWNORMAL.0,
            ..Default::default()
        };
        unsafe { ShellExecuteExW(&mut info) }.context("无法启动卸载程序")?;
        Ok((!info.hProcess.is_invalid()).then(|| unsafe { OwnedHandle::from_raw_handle(info.hProcess.0) }))
    }
}

fn split_executable(command: &str) -> Option<(&str, &str)> {
    let command = command.trim();
    if let Some(quoted) = command.strip_prefix('"') {
        let (file, parameters) = quoted.split_once('"')?;
        return (parameters.is_empty() || parameters.starts_with(char::is_whitespace))
            .then_some((file, parameters.trim()));
    }
    let lower = command.to_ascii_lowercase();
    let mut ends = lower
        .match_indices(".exe")
        .map(|(start, extension)| start + extension.len())
        .filter(|&end| end == command.len() || command[end..].starts_with(char::is_whitespace));
    let end = ends.next()?;
    let (file, parameters) = command.split_at(end);
    Some((file, parameters.trim()))
}

fn interactive_executable(path: &Path, parameters: &str) -> bool {
    let file = path.file_name().unwrap_or_default().to_string_lossy().to_ascii_lowercase();
    if !file.ends_with(".exe")
        || [
            "cmd.exe",
            "powershell.exe",
            "pwsh.exe",
            "wscript.exe",
            "cscript.exe",
            "rundll32.exe",
            "regsvr32.exe",
            "mshta.exe",
            "msiexec.exe",
            "winget.exe",
            "control.exe",
        ]
        .contains(&file.as_str())
    {
        return false;
    }
    // A registry entry may be configured for unattended removal even when
    // it is stored under UninstallString rather than QuietUninstallString.
    !parameters.to_ascii_lowercase().split(|c: char| c.is_whitespace() || matches!(c, '"' | '\'' | '=')).any(|arg| {
        let flag = arg.trim_start_matches(['/', '-']);
        arg != flag
            && matches!(
                flag,
                "s" | "silent"
                    | "verysilent"
                    | "quiet"
                    | "q"
                    | "qn"
                    | "qb"
                    | "qr"
                    | "passive"
                    | "unattended"
                    | "suppressmsgboxes"
                    | "force-uninstall"
            )
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn msi_uses_its_registered_product_code_and_ignores_unattended_parameters() {
        let code = "{2c5f58b0-1bf6-4bd3-a665-c1b5206bdc17}";
        assert_eq!(
            UninstallCommand::from_registration(code, true, "msiexec /i ... /qn", Path::new("")),
            Some(UninstallCommand::Msi(code.to_ascii_uppercase()))
        );
        assert!(UninstallCommand::from_registration("{other}", true, "", Path::new("")).is_none());
    }

    #[test]
    fn desktop_uninstaller_preserves_parameters_and_rejects_silent_or_unrelated_executables() {
        let root = std::env::temp_dir().join(format!("lumen-uninstall-fixture-{}", std::process::id()));
        let install = root.join("Example App");
        std::fs::create_dir_all(&install).unwrap();
        let app = install.join("Uninstall Example.exe");
        let other = root.join("uninstall.exe");
        std::fs::write(&app, []).unwrap();
        std::fs::write(&other, []).unwrap();
        let command = |value: &str| UninstallCommand::from_registration("Example", false, value, &install);
        assert!(matches!(command(&format!(r#""{}" /currentuser"#, app.display())),
            Some(UninstallCommand::Executable { parameters, .. }) if parameters == "/currentuser"));
        assert!(command(&format!(r#""{}" "/VERYSILENT""#, app.display())).is_none());
        assert!(command(&format!(r#""{}""#, other.display())).is_none());
        assert!(!interactive_executable(Path::new("cmd.exe"), "/c uninstall"));
        std::fs::remove_file(&app).unwrap();
        std::fs::remove_file(&other).unwrap();
        std::fs::remove_dir(&install).unwrap();
        std::fs::remove_dir(&root).unwrap();
    }
}
