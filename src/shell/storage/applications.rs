//! General application discovery from installed-app records and conventional
//! install directories. App names are display metadata, never a whitelist.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

use windows::Win32::System::Registry::{
    HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE, KEY_WOW64_32KEY, KEY_WOW64_64KEY, RRF_RT_REG_DWORD, RegEnumKeyExW,
    RegGetValueW,
};
use windows::core::{HSTRING, PCWSTR, PWSTR};

use super::uninstall::UninstallCommand;
use super::{
    APPS, StorageFinding, StorageKind, confirmed_c_location, install_dir, is_c_path, match_app, merge_named_location,
    open_key, reg_string, registry_path,
};

const UNINSTALL: &str = r"Software\Microsoft\Windows\CurrentVersion\Uninstall";

#[derive(Default)]
struct AppRecord {
    name: String,
    location: Option<String>,
    icon: Option<String>,
    uninstaller: Option<String>,
    no_remove: bool,
    msi: bool,
    system_component: bool,
    parent: Option<String>,
    release_type: Option<String>,
}

impl AppRecord {
    fn read(key: windows::Win32::System::Registry::HKEY) -> Self {
        Self {
            name: reg_string(key, "DisplayName").unwrap_or_default(),
            location: reg_string(key, "InstallLocation"),
            icon: reg_string(key, "DisplayIcon"),
            uninstaller: reg_string(key, "UninstallString"),
            no_remove: reg_flag(key, "NoRemove"),
            msi: reg_flag(key, "WindowsInstaller"),
            system_component: reg_flag(key, "SystemComponent"),
            parent: reg_string(key, "ParentKeyName"),
            release_type: reg_string(key, "ReleaseType"),
        }
    }

    fn uninstall_search_name(&self) -> Option<&str> {
        if self.no_remove || self.uninstaller.as_deref().is_none_or(|command| command.trim().is_empty()) {
            return None;
        }
        Some(self.name.trim())
    }
}

#[derive(Clone, Debug)]
pub(crate) struct UninstallEntry {
    pub name: String,
    pub direct: Option<RegisteredUninstall>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct RegisteredUninstall {
    machine: bool,
    registry_64: bool,
    key_name: String,
    display_name: String,
    directory: PathBuf,
    command: UninstallCommand,
}

impl RegisteredUninstall {
    #[cfg(test)]
    pub(crate) fn fixture() -> Self {
        Self {
            machine: false,
            registry_64: true,
            key_name: "lumen-test-not-registered-78df3fb3".into(),
            display_name: "示例软件".into(),
            directory: r"C:\Apps\Example".into(),
            command: UninstallCommand::Executable {
                path: r"C:\Apps\Example\uninstall.exe".into(),
                parameters: String::new(),
            },
        }
    }

    pub fn launch(&self) -> anyhow::Result<Option<std::os::windows::io::OwnedHandle>> {
        use anyhow::{Context, ensure};
        let root = if self.machine { HKEY_LOCAL_MACHINE } else { HKEY_CURRENT_USER };
        let view = if self.registry_64 { KEY_WOW64_64KEY } else { KEY_WOW64_32KEY };
        let key =
            open_key(root, &format!(r"{UNINSTALL}\{}", self.key_name), view).context("卸载记录已变更，请重新检测")?;
        let record = AppRecord::read(key.0);
        let changed = "卸载记录已变更，请重新检测";
        ensure!(ordinary_app(&record) && record.uninstall_search_name() == Some(&self.display_name), "{changed}");
        let directory = registered_directory(&record, &AtomicBool::new(false)).context(changed)?;
        ensure!(path_key(&directory) == path_key(&self.directory), "{changed}");
        let command = UninstallCommand::from_registration(
            &self.key_name,
            record.msi,
            record.uninstaller.as_deref().unwrap_or_default(),
            &directory,
        )
        .context(changed)?;
        ensure!(command == self.command, "{changed}");
        command.launch()
    }
}

pub(super) fn uninstall_for(item: &StorageFinding, entries: Vec<UninstallEntry>) -> Option<UninstallEntry> {
    let mut locations = item.locations.iter().filter(|location| location.kind == StorageKind::Installation);
    let mut fallback = entries.first()?.clone();
    fallback.direct = None;
    let Some(location) = locations.next() else { return Some(fallback) };
    if locations.next().is_some() {
        return Some(fallback);
    }

    let mut matched = entries.into_iter().filter(|entry| {
        entry.direct.as_ref().is_some_and(|direct| path_key(&direct.directory) == path_key(&location.path))
    });
    let Some(entry) = matched.next() else { return Some(fallback) };
    // Both registry views can report the same executable/command.
    if matched.any(|other| {
        other.direct.as_ref().map(|direct| &direct.command) != entry.direct.as_ref().map(|direct| &direct.command)
    }) {
        return Some(fallback);
    }
    Some(entry)
}

fn ordinary_app(record: &AppRecord) -> bool {
    !record.name.trim().is_empty()
        && !record.system_component
        && record.parent.as_ref().is_none_or(|s| s.trim().is_empty())
        && record.release_type.as_ref().is_none_or(|s| {
            !["hotfix", "security update", "update rollup", "service pack"].contains(&s.to_ascii_lowercase().as_str())
        })
        && !component_name(&record.name)
}

fn component_name(name: &str) -> bool {
    let name = name.to_lowercase().replace(['®', '™'], "").replace("(r)", "");
    [
        "驱动程序",
        "驱动包",
        "运行库",
        " driver",
        "drivers",
        "redistributable",
        " runtime",
        "prerequisites",
        "windows software development kit",
        "windows sdk",
        "windows assessment",
        "windows kits",
        "windows desktop runtime",
        "microsoft .net",
        "microsoft windows",
        "windows operating system",
        "microsoft visual c++",
        "microsoft visual basic/c++",
        "webview2",
        "anticheatexpert",
        "vulkanrt",
        "directx",
        "visual studio installer",
        "microsoft update health",
        "windows pc health",
        "microsoft gameinput",
        "frameview sdk",
        "epic online services",
        "install helper",
        "internet software framework",
        "网页内核",
        "wpsprinter",
    ]
    .iter()
    .any(|word| name.contains(word))
        || name == "wsl"
        || name.ends_with(" module")
        || name.replace([' ', '-', '_'], "").contains("internetsoftwareframework")
        || name.starts_with("kb") && name[2..].chars().next().is_some_and(|c| c.is_ascii_digit())
}

fn reg_flag(key: windows::Win32::System::Registry::HKEY, name: &str) -> bool {
    let name = HSTRING::from(name);
    let mut value = 0u32;
    let mut size = 4u32;
    unsafe {
        RegGetValueW(
            key,
            PCWSTR::null(),
            PCWSTR(name.as_ptr()),
            RRF_RT_REG_DWORD,
            None,
            Some((&mut value as *mut u32).cast()),
            Some(&mut size),
        )
    }
    .is_ok()
        && value != 0
}

pub(super) fn scan_registered(
    items: &mut Vec<StorageFinding>,
    installations: &mut Vec<(usize, PathBuf)>,
    stop: &AtomicBool,
) -> HashMap<String, Vec<UninstallEntry>> {
    let mut uninstall_entries: HashMap<String, Vec<UninstallEntry>> = HashMap::new();
    for root in [HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE] {
        for view in [KEY_WOW64_64KEY, KEY_WOW64_32KEY] {
            let Some(key) = open_key(root, UNINSTALL, view) else { continue };
            for index in 0..4096 {
                if stop.load(Ordering::Relaxed) {
                    return uninstall_entries;
                }
                let mut name = [0u16; 512];
                let mut length = name.len() as u32;
                let status = unsafe {
                    RegEnumKeyExW(key.0, index, Some(PWSTR(name.as_mut_ptr())), &mut length, None, None, None, None)
                };
                if status.0 != 0 {
                    break;
                }
                let name = String::from_utf16_lossy(&name[..length as usize]);
                let Some(key) = open_key(key.0, &name, view) else { continue };
                let record = AppRecord::read(key.0);
                if !ordinary_app(&record) {
                    continue;
                }
                if let Some(known) = match_app(&record.name)
                    && let Some(dir) = install_dir(known, record.location.as_deref(), record.icon.as_deref())
                {
                    installations.push((known, dir));
                }
                let directory = registered_directory(&record, stop);
                if let Some(dir) = &directory {
                    add_installation(items, &record.name, dir);
                }
                if let Some(display_name) = record.uninstall_search_name() {
                    let direct = directory.and_then(|directory| {
                        let command = UninstallCommand::from_registration(
                            &name,
                            record.msi,
                            record.uninstaller.as_deref()?,
                            &directory,
                        )?;
                        Some(RegisteredUninstall {
                            machine: root == HKEY_LOCAL_MACHINE,
                            registry_64: view == KEY_WOW64_64KEY,
                            key_name: name,
                            display_name: display_name.into(),
                            directory,
                            command,
                        })
                    });
                    uninstall_entries
                        .entry(identity(display_name).0)
                        .or_default()
                        .push(UninstallEntry { name: display_name.into(), direct });
                }
            }
        }
    }
    uninstall_entries
}

fn file_path(value: &str) -> Option<PathBuf> {
    let value = value.trim().trim_start_matches('@');
    if let Some(quoted) = value.strip_prefix('"') {
        return registry_path(quoted.split_once('"')?.0);
    }
    let lower = value.to_ascii_lowercase();
    let end = [".exe", ".ico", ".dll"].iter().filter_map(|ext| lower.find(ext).map(|i| i + ext.len())).min()?;
    registry_path(&value[..end])
}

fn common_roots() -> Vec<PathBuf> {
    let mut roots = Vec::new();
    for variable in ["ProgramW6432", "ProgramFiles", "ProgramFiles(x86)"] {
        if let Some(value) = std::env::var_os(variable) {
            roots.push(PathBuf::from(value));
        }
    }
    if let Some(local) = std::env::var_os("LOCALAPPDATA").map(PathBuf::from) {
        roots.push(local.join("Programs"));
        roots.push(local);
    }
    if let Some(roaming) = std::env::var_os("APPDATA").map(PathBuf::from) {
        roots.push(roaming);
    }
    let mut seen = HashSet::new();
    roots.retain(|root| seen.insert(path_key(root)));
    roots
}

fn path_key(path: &Path) -> String {
    path.to_string_lossy().trim_end_matches(['\\', '/']).replace('/', "\\").to_lowercase()
}

fn nested_in(path: &Path, root: &Path) -> bool {
    let path = path_key(path);
    let root = path_key(root);
    path == root || path.strip_prefix(&root).is_some_and(|suffix| suffix.starts_with('\\'))
}

fn infrastructure_folder(name: &str) -> bool {
    let name = name.to_lowercase();
    [
        "common files",
        "windowsapps",
        "modifiablewindowsapps",
        "windows defender",
        "windows nt",
        "windows photo viewer",
        "windows portable devices",
        "windows media player",
        "windows security",
        "windows kits",
        "microsoft.net",
        "msbuild",
        "reference assemblies",
        "difx",
        "driverstore",
        "drivers",
        "driver",
        "redist",
        "redistributable",
        "package cache",
        "packages",
        "installer",
        "windows installer",
        "temp",
        "cache",
        "code cache",
        "gpucache",
        "crashpad",
        "crashreporter",
        "crashdumps",
        "diagnostics",
        "logs",
        "log",
        "resources",
        "plugins",
        "node_modules",
        "edgewebview",
        "vulkanrt",
        "shared",
        "nt_qq",
        "xwechat",
        "xwechat_files",
        "tencent files",
        "realtek",
        "nvidia corporation",
        "intel",
        "amd",
        "ati technologies",
        "internet explorer",
        "rempl",
        "windows mail",
        "windows sidebar",
        "microsoft gameinput",
        "edgeupdate",
        "agent-host",
        "extensions",
    ]
    .contains(&name.as_str())
        || name.starts_with('.')
        || component_name(&name)
}

fn protected_install_path(path: &Path) -> bool {
    if path.parent().is_none() || path.components().count() < 3 {
        return true;
    }
    for variable in ["SystemRoot", "WINDIR"] {
        if let Some(root) = std::env::var_os(variable)
            && nested_in(path, &PathBuf::from(root))
        {
            return true;
        }
    }
    if common_roots().iter().any(|root| path_key(path) == path_key(root)) {
        return true;
    }
    path.components().any(|part| {
        [
            "common files",
            "windowsapps",
            "modifiablewindowsapps",
            "windows kits",
            "windows defender",
            "windows nt",
            "windows security",
            "microsoft.net",
            "reference assemblies",
            "difx",
            "driverstore",
            "package cache",
            "temp",
            "cache",
            "edgewebview",
            "windows mail",
            "windows sidebar",
            "microsoft gameinput",
            "edgeupdate",
            "agent-host",
            "extensions",
        ]
        .contains(&part.as_os_str().to_string_lossy().to_lowercase().as_str())
    })
}

fn app_executable(path: &Path) -> bool {
    if !path.extension().is_some_and(|ext| ext.eq_ignore_ascii_case("exe")) {
        return false;
    }
    let name = path.file_stem().unwrap_or_default().to_string_lossy().to_lowercase();
    ![
        "unins",
        "uninst",
        "setup",
        "installer",
        "update",
        "updater",
        "crash",
        "elevat",
        "redist",
        "vcredist",
        "vc_redist",
        "msiexec",
        "dpinst",
        "notification_helper",
        "squirrel",
        "maintenancetool",
        "dumpui",
        "dumpup",
        "createdump",
        "rawinputproxy",
    ]
    .iter()
    .any(|s| name.contains(s))
}

fn directory_entries(dir: &Path) -> Vec<std::fs::DirEntry> {
    let mut entries: Vec<_> = std::fs::read_dir(dir).ok().into_iter().flatten().take(2048).flatten().collect();
    entries.sort_by_key(|entry| entry.file_name().to_string_lossy().to_lowercase());
    entries
}

/// Search only a few directory levels, with a shared directory budget.
fn find_executable(dir: &Path, depth: usize, budget: &mut usize, stop: &AtomicBool) -> Option<PathBuf> {
    if *budget == 0 || stop.load(Ordering::Relaxed) {
        return None;
    }
    *budget -= 1;
    let entries = directory_entries(dir);
    let folder = dir.file_name().unwrap_or_default().to_string_lossy().to_lowercase().replace([' ', '-', '_'], "");
    let mut executables: Vec<_> = entries
        .iter()
        .filter_map(|entry| {
            let path = entry.path();
            (entry.file_type().is_ok_and(|t| t.is_file()) && app_executable(&path)).then_some(path)
        })
        .collect();
    executables.sort_by_key(|path| {
        let exe = path.file_stem().unwrap_or_default().to_string_lossy().to_lowercase().replace([' ', '-', '_'], "");
        (!exe.contains(&folder), path_key(path))
    });
    if let Some(exe) = executables.first() {
        return Some(exe.clone());
    }
    if depth > 0 {
        for entry in entries {
            if entry.file_type().is_ok_and(|kind| kind.is_dir())
                && !infrastructure_folder(&entry.file_name().to_string_lossy())
                && let Some(exe) = find_executable(&entry.path(), depth - 1, budget, stop)
            {
                return Some(exe);
            }
        }
    }
    None
}

fn registered_directory(record: &AppRecord, stop: &AtomicBool) -> Option<PathBuf> {
    let mut candidates = Vec::new();
    if let Some(dir) = record.location.as_deref().and_then(registry_path) {
        candidates.push(dir);
    }
    for value in [record.icon.as_deref(), record.uninstaller.as_deref()].into_iter().flatten() {
        if let Some(file) = file_path(value)
            && file.is_file()
            && let Some(dir) = file.parent()
        {
            candidates.push(dir.to_path_buf());
        }
    }
    for candidate in candidates {
        if stop.load(Ordering::Relaxed) {
            return None;
        }
        let Some(dir) = confirmed_c_location(&candidate) else { continue };
        if protected_install_path(&dir) {
            continue;
        }
        if find_executable(&dir, 3, &mut 128, stop).is_some() {
            return Some(dir);
        }
    }
    None
}

fn identity(name: &str) -> (String, String) {
    if let Some(index) = match_app(name) {
        return (APPS[index].id.into(), APPS[index].name.into());
    }
    let name = name.trim().replace(['\r', '\n'], " ");
    // Keep identity stable across a version-only change in uninstall display names.
    let mut normalized = name.clone();
    for (offset, ch) in name.char_indices() {
        if ch.is_whitespace() {
            let tail = name[offset..].trim();
            let version = tail.split_whitespace().next().unwrap_or_default().trim_start_matches(['v', 'V']);
            if version.chars().next().is_some_and(|c| c.is_ascii_digit()) && version.contains('.') {
                normalized = name[..offset].trim().to_string();
                break;
            }
        }
    }
    (format!("installed:{}", normalized.to_lowercase()), normalized)
}

fn add_installation(items: &mut Vec<StorageFinding>, name: &str, dir: &Path) {
    let Some(path) = confirmed_c_location(dir) else { return };
    if protected_install_path(&path) || component_name(name) {
        return;
    }
    let (id, name) = identity(name);
    // A 32-/64-bit registration or alternate display name can point to the same app.
    if let Some(existing) = items.iter_mut().find(|item| {
        item.locations
            .iter()
            .any(|location| location.kind == StorageKind::Installation && path_key(&location.path) == path_key(&path))
    }) {
        if existing.id == id {
            return;
        }
        if existing.id.starts_with("installed:") && !id.starts_with("installed:") {
            existing.id = id;
            existing.name = name;
        }
        return;
    }
    merge_named_location(items, &id, &name, StorageKind::Installation, path);
}

fn covered_installation(items: &[StorageFinding], dir: &Path) -> bool {
    items.iter().flat_map(|item| &item.locations).any(|location| {
        location.kind == StorageKind::Installation && (nested_in(dir, &location.path) || nested_in(&location.path, dir))
    })
}

pub(super) fn scan_default_locations(items: &mut Vec<StorageFinding>, stop: &AtomicBool) {
    let mut seen = HashSet::new();
    for root in common_roots() {
        if stop.load(Ordering::Relaxed) {
            return;
        }
        let Some(root) = confirmed_c_location(&root) else { continue };
        if !seen.insert(path_key(&root)) {
            continue;
        }
        let mut budget = 1024;
        for entry in directory_entries(&root) {
            if stop.load(Ordering::Relaxed) || budget == 0 {
                break;
            }
            if entry.file_type().is_ok_and(|kind| kind.is_dir())
                && !infrastructure_folder(&entry.file_name().to_string_lossy())
            {
                scan_default_directory(items, &entry.path(), 4, &mut budget, stop);
            }
        }
    }
}

fn scan_default_directory(
    items: &mut Vec<StorageFinding>,
    dir: &Path,
    depth: usize,
    budget: &mut usize,
    stop: &AtomicBool,
) {
    if *budget == 0 || stop.load(Ordering::Relaxed) || protected_install_path(dir) {
        return;
    }
    *budget -= 1;
    let Some(actual) = confirmed_c_location(dir) else { return };
    if !is_c_path(&actual) || protected_install_path(&actual) {
        return;
    }
    // Descendants of an already registered app are helper programs, not new apps.
    if items
        .iter()
        .flat_map(|item| &item.locations)
        .any(|location| location.kind == StorageKind::Installation && nested_in(&actual, &location.path))
    {
        return;
    }
    let entries = directory_entries(&actual);
    let name = actual.file_name().unwrap_or_default().to_string_lossy();
    if !covered_installation(items, &actual) {
        let mut direct: Vec<_> = entries
            .iter()
            .filter_map(|entry| {
                let path = entry.path();
                (entry.file_type().is_ok_and(|t| t.is_file()) && app_executable(&path)).then_some(path)
            })
            .collect();
        let folder_key = name.to_lowercase().replace([' ', '-', '_'], "");
        direct.sort_by_key(|path| {
            let stem =
                path.file_stem().unwrap_or_default().to_string_lossy().to_lowercase().replace([' ', '-', '_'], "");
            (!stem.contains(&folder_key), path_key(path))
        });
        for exe in direct {
            let display =
                executable_product_name(&exe).filter(|name| !name.is_empty()).unwrap_or_else(|| name.to_string());
            if !component_name(&display) {
                add_installation(items, &display, &actual);
                return;
            }
        }
    }
    if depth > 0 {
        for entry in entries {
            if entry.file_type().is_ok_and(|kind| kind.is_dir())
                && !infrastructure_folder(&entry.file_name().to_string_lossy())
            {
                scan_default_directory(items, &entry.path(), depth - 1, budget, stop);
            }
        }
    }
}

fn executable_product_name(path: &Path) -> Option<String> {
    use windows::Win32::Storage::FileSystem::{GetFileVersionInfoSizeW, GetFileVersionInfoW, VerQueryValueW};
    let file = HSTRING::from(path.as_os_str());
    let size = unsafe { GetFileVersionInfoSizeW(PCWSTR(file.as_ptr()), None) };
    if size == 0 || size > 1024 * 1024 {
        return None;
    }
    let mut data = vec![0u8; size as usize];
    unsafe { GetFileVersionInfoW(PCWSTR(file.as_ptr()), None, size, data.as_mut_ptr().cast()) }.ok()?;
    let mut translations = std::ptr::null_mut();
    let mut length = 0u32;
    let key = HSTRING::from(r"\VarFileInfo\Translation");
    let mut pairs = vec![(0x0409u16, 0x04b0u16)];
    if unsafe { VerQueryValueW(data.as_ptr().cast(), PCWSTR(key.as_ptr()), &mut translations, &mut length) }.as_bool()
        && !translations.is_null()
        && length >= 4
    {
        let words = unsafe { std::slice::from_raw_parts(translations.cast::<u16>(), (length as usize / 2).min(128)) };
        pairs.extend(words.as_chunks::<2>().0.iter().map(|pair| (pair[0], pair[1])));
    }
    for (language, codepage) in pairs {
        let key = HSTRING::from(format!(r"\StringFileInfo\{language:04x}{codepage:04x}\ProductName"));
        let mut value = std::ptr::null_mut();
        let mut length = 0u32;
        if unsafe { VerQueryValueW(data.as_ptr().cast(), PCWSTR(key.as_ptr()), &mut value, &mut length) }.as_bool()
            && !value.is_null()
            && (1..=1024).contains(&length)
        {
            let chars = unsafe { std::slice::from_raw_parts(value.cast::<u16>(), length as usize) };
            let name = String::from_utf16_lossy(chars).trim_matches('\0').trim().to_string();
            if !name.is_empty() {
                return Some(name);
            }
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn general_apps_are_not_limited_to_known_names() {
        for name in ["GitHub Desktop", "Git", "Obsidian", "Foxit PDF Reader", "balenaEtcher 1.18.4", "未知厂商桌面软件"]
        {
            assert!(ordinary_app(&AppRecord { name: name.into(), ..Default::default() }));
        }
        assert_eq!(identity("balenaEtcher 1.18.4"), identity("balenaEtcher 2.1.0"));
        assert_eq!(identity("微信 4.2.1").0, "wechat");
    }

    #[test]
    fn filters_components_without_filtering_normal_development_tools() {
        for name in [
            "Windows 驱动程序包 - SEGGER USB",
            "Realtek Audio Driver",
            "Microsoft Visual C++ 2015 Redistributable",
            "Microsoft .NET Runtime",
            "Microsoft Edge WebView2 Runtime",
            "Microsoft® Windows® Operating System",
            "EOS Install Helper",
            "360BDoctor Module",
            "LenovoInternetSoftwareFramework",
            "wpsPrinter",
        ] {
            assert!(!ordinary_app(&AppRecord { name: name.into(), ..Default::default() }));
        }
        assert!(ordinary_app(&AppRecord { name: "Python 3.13.5".into(), ..Default::default() }));
        assert!(!ordinary_app(&AppRecord { name: "Component".into(), system_component: true, ..Default::default() }));
        assert!(!ordinary_app(&AppRecord {
            name: "Update".into(),
            parent: Some("Parent".into()),
            ..Default::default()
        }));
    }

    #[test]
    fn supports_icon_files_and_uninstall_commands() {
        assert_eq!(file_path(r#""C:\Apps\Anything\app.ico",0"#), Some(r"C:\Apps\Anything\app.ico".into()));
        assert_eq!(file_path(r#""C:\Apps\Anything\uninstall.exe" /S"#), Some(r"C:\Apps\Anything\uninstall.exe".into()));
        assert!(!app_executable(Path::new("unins000.exe")));
        assert!(!app_executable(Path::new("crashpad_handler.exe")));
        assert!(app_executable(Path::new("arbitrary-app.exe")));
    }

    #[test]
    fn offers_uninstall_only_for_apps_windows_can_remove() {
        let mut record = AppRecord { name: "Example App 1.2 (User)".into(), ..Default::default() };
        assert_eq!(record.uninstall_search_name(), None);
        record.uninstaller = Some(r#""C:\Apps\Example\uninstall.exe" /S"#.into());
        assert_eq!(record.uninstall_search_name(), Some("Example App 1.2 (User)"));
        record.no_remove = true;
        assert_eq!(record.uninstall_search_name(), None);
    }

    #[test]
    fn detects_unlisted_installs_and_default_folder_apps_without_duplicates() {
        let fixture = std::env::var_os("LOCALAPPDATA")
            .map(PathBuf::from)
            .unwrap_or_else(std::env::temp_dir)
            .join(format!("LumenTestFixtures/generic-apps-{}", std::process::id()));
        let registered = fixture.join("UnlistedDesktopApp");
        let portable = fixture.join("OtherVendor/PortableTool");
        std::fs::create_dir_all(registered.join("app-1.2.3")).unwrap();
        std::fs::create_dir_all(&portable).unwrap();
        std::fs::write(registered.join("app.ico"), []).unwrap();
        std::fs::write(registered.join("app-1.2.3/desktop.exe"), []).unwrap();
        std::fs::write(portable.join("portable.exe"), []).unwrap();
        let stop = AtomicBool::new(false);
        let record = AppRecord {
            name: "Unlisted Desktop App 1.2.3".into(),
            icon: Some(registered.join("app.ico").to_string_lossy().into_owned()),
            ..Default::default()
        };
        let on_c = confirmed_c_location(&registered).is_some();
        let dir = registered_directory(&record, &stop);
        assert_eq!(dir.is_some(), on_c);
        let mut items = Vec::new();
        if let Some(dir) = dir {
            add_installation(&mut items, &record.name, &dir);
        }
        scan_default_directory(&mut items, &registered, 3, &mut 128, &stop);
        scan_default_directory(&mut items, &portable, 3, &mut 128, &stop);
        assert_eq!(items.len(), if on_c { 2 } else { 0 });
        std::fs::remove_dir_all(&fixture).unwrap();
    }

    #[test]
    #[ignore = "read-only scan of this machine's installed applications; run explicitly for diagnostics"]
    fn diagnose_current_machine() {
        let mut items = Vec::new();
        let stop = AtomicBool::new(false);
        let mut entries = scan_registered(&mut items, &mut Vec::new(), &stop);
        scan_default_locations(&mut items, &stop);
        println!("C_DRIVE_APPLICATIONS={}", items.len());
        for item in items {
            let direct = entries
                .remove(&item.id)
                .and_then(|entries| uninstall_for(&item, entries))
                .is_some_and(|entry| entry.direct.is_some());
            println!("{}: {} (direct uninstall: {direct})", item.name, item.locations[0].path.display());
        }
    }
}
