//! Bounded, read-only probes for desktop applications and chat data on C:.
//! No full-disk scan, message contents, registry writes or migration.

mod applications;
mod uninstall;

pub(crate) use applications::{RegisteredUninstall, UninstallEntry};

use std::os::windows::io::{AsRawHandle, OwnedHandle};
use std::path::{Component, Path, PathBuf, Prefix};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use windows::Win32::System::Registry::{
    HKEY, HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE, KEY_READ, KEY_WOW64_32KEY, KEY_WOW64_64KEY, RRF_RT_REG_EXPAND_SZ,
    RRF_RT_REG_SZ, RegCloseKey, RegGetValueW, RegOpenKeyExW,
};
use windows::core::{HSTRING, PCWSTR};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum StorageKind {
    Installation,
    ChatHistory,
}

impl StorageKind {
    pub fn label(self) -> &'static str {
        match self {
            Self::Installation => "安装目录",
            Self::ChatHistory => "聊天记录",
        }
    }
}

#[derive(Clone, Debug)]
pub(crate) struct StorageLocation {
    pub kind: StorageKind,
    pub path: PathBuf,
}

#[derive(Clone, Debug)]
pub(crate) struct StorageFinding {
    pub id: String,
    pub name: String,
    pub locations: Vec<StorageLocation>,
    pub uninstall: Option<UninstallEntry>,
}

impl StorageFinding {
    pub fn summary(&self) -> &'static str {
        let installed = self.locations.iter().any(|l| l.kind == StorageKind::Installation);
        let chats = self.has_chats();
        match (installed, chats) {
            (true, true) => "安装 · 聊天记录",
            (false, true) => "聊天记录",
            _ => "安装程序",
        }
    }

    fn has_chats(&self) -> bool {
        self.locations.iter().any(|l| l.kind == StorageKind::ChatHistory)
    }
}

struct ScanJob {
    rx: crossbeam_channel::Receiver<Vec<StorageFinding>>,
    cancelled: Arc<AtomicBool>,
}

impl Drop for ScanJob {
    fn drop(&mut self) {
        self.cancelled.store(true, Ordering::Relaxed);
    }
}

#[derive(Default)]
pub(crate) struct StorageScanner {
    pub items: Vec<StorageFinding>,
    job: Option<ScanJob>,
}

impl StorageScanner {
    pub fn refresh(&mut self, ctx: &egui::Context, ignored: &[String]) {
        self.start_scan(ctx, ignored, None);
    }

    pub fn refresh_after_uninstall(&mut self, ctx: &egui::Context, ignored: &[String], process: OwnedHandle) {
        self.start_scan(ctx, ignored, Some(process));
    }

    fn start_scan(&mut self, ctx: &egui::Context, ignored: &[String], process: Option<OwnedHandle>) {
        self.job = None; // Cancels any previous generation; stale results cannot be applied.
        let (tx, rx) = crossbeam_channel::bounded(1);
        let cancelled = Arc::new(AtomicBool::new(false));
        let stop = Arc::clone(&cancelled);
        let ctx = ctx.clone();
        let ignored = ignored.to_vec();
        let spawned = std::thread::Builder::new().name("lumen-storage".into()).spawn(move || {
            if let Some(process) = process {
                use windows::Win32::Foundation::{HANDLE, WAIT_TIMEOUT};
                use windows::Win32::System::Threading::WaitForSingleObject;
                let handle = HANDLE(process.as_raw_handle());
                while !stop.load(Ordering::Relaxed) && unsafe { WaitForSingleObject(handle, 250) } == WAIT_TIMEOUT {}
            }
            if stop.load(Ordering::Relaxed) {
                return;
            }
            use windows::Win32::System::Com::{COINIT_APARTMENTTHREADED, CoInitializeEx, CoUninitialize};
            let initialized = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) }.is_ok();
            let mut items = scan(&stop);
            if initialized {
                unsafe { CoUninitialize() };
            }
            items.retain(|item| !ignored.iter().any(|id| id == &item.id));
            if !stop.load(Ordering::Relaxed) {
                let _ = tx.try_send(items);
                ctx.request_repaint();
            }
        });
        if spawned.is_ok() {
            self.job = Some(ScanJob { rx, cancelled });
        }
    }

    pub fn poll(&mut self) {
        let Some(job) = &self.job else { return };
        match job.rx.try_recv() {
            Ok(items) => {
                self.items = items;
                self.job = None;
            }
            Err(crossbeam_channel::TryRecvError::Disconnected) => self.job = None,
            Err(crossbeam_channel::TryRecvError::Empty) => {}
        }
    }

    pub fn clear(&mut self) {
        self.job = None;
        self.items.clear();
    }
}

struct AppRule {
    id: &'static str,
    name: &'static str,
    aliases: &'static [&'static str],
    executables: &'static [&'static str],
}

// Known identities keep existing ignore preferences and merge chat findings.
// These names are NOT an allowlist: applications also detects arbitrary apps.
const APPS: &[AppRule] = &[
    AppRule {
        id: "wechat",
        name: "微信",
        aliases: &["微信", "wechat", "weixin"],
        executables: &["WeChat.exe", "Weixin.exe"],
    },
    AppRule { id: "qq", name: "QQ", aliases: &["qq", "腾讯qq"], executables: &["QQ.exe"] },
    AppRule {
        id: "jianying",
        name: "剪映",
        aliases: &["剪映", "剪映专业版", "jianying pro"],
        executables: &["JianyingPro.exe"],
    },
    AppRule {
        id: "netease_music",
        name: "网易云音乐",
        aliases: &["网易云音乐", "netease cloud music"],
        executables: &["cloudmusic.exe"],
    },
    AppRule {
        id: "tencent_meeting",
        name: "腾讯会议",
        aliases: &["腾讯会议", "tencent meeting", "voov meeting"],
        executables: &["wemeetapp.exe"],
    },
    AppRule { id: "steam", name: "Steam", aliases: &["steam"], executables: &["steam.exe"] },
    AppRule { id: "wegame", name: "WeGame", aliases: &["wegame", "腾讯wegame"], executables: &["wegame.exe"] },
    AppRule { id: "thunder", name: "迅雷", aliases: &["迅雷", "thunder"], executables: &["Thunder.exe"] },
    AppRule {
        id: "baidu_netdisk",
        name: "百度网盘",
        aliases: &["百度网盘", "baidunetdisk"],
        executables: &["BaiduNetdisk.exe"],
    },
    AppRule {
        id: "vscode",
        name: "Visual Studio Code",
        aliases: &["microsoft visual studio code", "visual studio code"],
        executables: &["Code.exe"],
    },
];

fn match_app(name: &str) -> Option<usize> {
    let name = name.trim().to_lowercase();
    APPS.iter().position(|rule| {
        rule.aliases.iter().any(|alias| {
            name.strip_prefix(alias).is_some_and(|suffix| {
                let suffix = suffix.trim();
                suffix.is_empty() || suffix.starts_with(|c: char| c.is_ascii_digit() || c == '(' || c == '（')
            })
        })
    })
}

struct RegKey(HKEY);

impl Drop for RegKey {
    fn drop(&mut self) {
        let _ = unsafe { RegCloseKey(self.0) };
    }
}

fn open_key(root: HKEY, path: &str, view: windows::Win32::System::Registry::REG_SAM_FLAGS) -> Option<RegKey> {
    let path = HSTRING::from(path);
    let mut handle = HKEY::default();
    unsafe { RegOpenKeyExW(root, PCWSTR(path.as_ptr()), Some(0), KEY_READ | view, &mut handle) }.ok().ok()?;
    Some(RegKey(handle))
}

fn reg_string(key: HKEY, value: &str) -> Option<String> {
    let value = HSTRING::from(value);
    let mut buffer = [0u16; 4096];
    let mut size = (buffer.len() * 2) as u32;
    unsafe {
        RegGetValueW(
            key,
            PCWSTR::null(),
            PCWSTR(value.as_ptr()),
            RRF_RT_REG_SZ | RRF_RT_REG_EXPAND_SZ,
            None,
            Some(buffer.as_mut_ptr().cast()),
            Some(&mut size),
        )
    }
    .ok()
    .ok()?;
    let end = buffer.iter().position(|&c| c == 0)?;
    Some(String::from_utf16_lossy(&buffer[..end]))
}

fn registry_path(value: &str) -> Option<PathBuf> {
    let value = value.trim().trim_matches('\0').trim();
    let path = PathBuf::from(super::location::expand_env(value.trim_matches('"')));
    matches!(path.components().next(), Some(Component::Prefix(prefix)) if matches!(prefix.kind(), Prefix::Disk(_) | Prefix::VerbatimDisk(_)))
        .then_some(path).filter(|p| p.is_absolute())
}

fn icon_executable(value: &str) -> Option<PathBuf> {
    let value = value.trim();
    let path = if let Some(quoted) = value.strip_prefix('"') {
        quoted.split_once('"')?.0
    } else {
        let end = value.to_ascii_lowercase().rfind(".exe")? + 4;
        &value[..end]
    };
    registry_path(path)
}

fn is_c_path(path: &Path) -> bool {
    matches!(path.components().next(), Some(Component::Prefix(prefix)) if
        matches!(prefix.kind(), Prefix::Disk(drive) | Prefix::VerbatimDisk(drive) if drive.eq_ignore_ascii_case(&b'C')))
        && path.is_absolute()
}

/// Canonicalization resolves junctions/symlinks, including C: paths moved to D:.
fn confirmed_c_location(path: &Path) -> Option<PathBuf> {
    let resolved = std::fs::canonicalize(path).ok()?;
    if !is_c_path(&resolved) {
        return None;
    }
    let resolved = if resolved.is_file() { resolved.parent()?.to_path_buf() } else { resolved };
    // Ordinary drive syntax is easier to read in the UI than \\?\C:\...
    Some(PathBuf::from(resolved.to_string_lossy().strip_prefix(r"\\?\").unwrap_or(&resolved.to_string_lossy())))
}

fn merge_location(items: &mut Vec<StorageFinding>, index: usize, kind: StorageKind, path: PathBuf) {
    let rule = &APPS[index];
    merge_named_location(items, rule.id, rule.name, kind, path);
}

fn merge_named_location(items: &mut Vec<StorageFinding>, id: &str, name: &str, kind: StorageKind, path: PathBuf) {
    let item = if let Some(pos) = items.iter().position(|item| item.id == id) {
        &mut items[pos]
    } else {
        items.push(StorageFinding { id: id.into(), name: name.into(), locations: Vec::new(), uninstall: None });
        items.last_mut().unwrap()
    };
    if !item.locations.iter().any(|l| l.kind == kind && l.path.as_os_str().eq_ignore_ascii_case(path.as_os_str())) {
        item.locations.push(StorageLocation { kind, path });
    }
}

fn add_location(items: &mut Vec<StorageFinding>, index: usize, kind: StorageKind, path: &Path) {
    if let Some(path) = confirmed_c_location(path) {
        merge_location(items, index, kind, path);
    }
}

fn install_dir(index: usize, location: Option<&str>, icon: Option<&str>) -> Option<PathBuf> {
    let rule = &APPS[index];
    if let Some(dir) = location.and_then(registry_path).filter(|dir| dir.is_dir())
        && rule.executables.iter().any(|exe| dir.join(exe).is_file())
    {
        return Some(dir);
    }
    let exe = icon.and_then(icon_executable)?;
    if exe.is_file() {
        let dir = exe.parent()?;
        if rule.executables.iter().any(|name| exe.file_name().is_some_and(|n| n.eq_ignore_ascii_case(name)))
            || rule.executables.iter().any(|name| dir.join(name).is_file())
        {
            return Some(dir.to_path_buf());
        }
    }
    None
}

fn scan(stop: &AtomicBool) -> Vec<StorageFinding> {
    let mut items = Vec::new();
    let mut installations = Vec::new();
    let mut uninstall_entries = applications::scan_registered(&mut items, &mut installations, stop);
    for root in [HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE] {
        for view in [KEY_WOW64_64KEY, KEY_WOW64_32KEY] {
            for (index, key_name) in [
                (0, r"Software\Tencent\WeChat"),
                (0, r"Software\Tencent\Weixin"),
                (1, r"Software\Tencent\QQ"),
                (1, r"Software\Tencent\QQ2009"),
            ] {
                if stop.load(Ordering::Relaxed) {
                    return Vec::new();
                }
                let Some(key) = open_key(root, key_name, view) else { continue };
                if let Some(dir) = install_dir(index, reg_string(key.0, "InstallPath").as_deref(), None) {
                    add_location(&mut items, index, StorageKind::Installation, &dir);
                    installations.push((index, dir));
                }
                for field in ["FileSavePath", "UserDataSavePath"] {
                    if let Some(path) = reg_string(key.0, field).as_deref().and_then(registry_path) {
                        probe_chat_root(&mut items, index, &path, stop);
                        probe_chat_root(
                            &mut items,
                            index,
                            &path.join(if index == 0 { "WeChat Files" } else { "Tencent Files" }),
                            stop,
                        );
                        if index == 0 {
                            probe_chat_root(&mut items, index, &path.join("xwechat_files"), stop);
                        }
                    }
                }
            }
        }
    }
    if stop.load(Ordering::Relaxed) {
        return Vec::new();
    }
    if let Some(documents) = super::location::known_path(&windows::Win32::UI::Shell::FOLDERID_Documents) {
        for (index, name) in [(0, "WeChat Files"), (0, "xwechat_files"), (1, "Tencent Files")] {
            probe_chat_root(&mut items, index, &documents.join(name), stop);
        }
    }
    if let Some(appdata) = std::env::var_os("APPDATA").map(PathBuf::from) {
        probe_chat_root(&mut items, 1, &appdata.join(r"Tencent\QQ\nt_qq"), stop);
        probe_chat_root(&mut items, 1, &appdata.join(r"QQ\nt_qq"), stop);
        probe_wechat_save_configs(&mut items, &appdata, stop);
    }
    for (index, dir) in installations {
        if stop.load(Ordering::Relaxed) {
            return Vec::new();
        }
        if index == 1
            && let Some(text) = small_text(&dir.join("UserDataInfo.ini"))
        {
            for line in text.lines() {
                if let Some((key, value)) = line.split_once('=')
                    && key.trim().eq_ignore_ascii_case("UserDataSavePath")
                    && let Some(base) = registry_path(value)
                {
                    probe_chat_root(&mut items, 1, &base, stop);
                    probe_chat_root(&mut items, 1, &base.join("Tencent Files"), stop);
                }
            }
        }
    }
    applications::scan_default_locations(&mut items, stop);
    for item in &mut items {
        if let Some(entries) = uninstall_entries.remove(&item.id) {
            item.uninstall = applications::uninstall_for(item, entries);
        }
    }
    items.sort_by(|a, b| b.has_chats().cmp(&a.has_chats()).then_with(|| a.name.cmp(&b.name)));
    items
}

fn probe_wechat_save_configs(items: &mut Vec<StorageFinding>, appdata: &Path, stop: &AtomicBool) {
    let mut files = vec![appdata.join(r"Tencent\WeChat\All Users\config\3ebffe94.ini")];
    // Weixin 4.x records custom save bases in path-only, hash-named INI files.
    // This reads configuration only, never login files or message databases.
    if let Ok(entries) = std::fs::read_dir(appdata.join(r"Tencent\xwechat\config")) {
        for entry in entries.take(64).flatten() {
            if stop.load(Ordering::Relaxed) {
                return;
            }
            let path = entry.path();
            let stem = path.file_stem().and_then(|s| s.to_str()).unwrap_or_default();
            if path.extension().is_some_and(|ext| ext.eq_ignore_ascii_case("ini"))
                && stem.len() == 32
                && stem.bytes().all(|c| c.is_ascii_hexdigit())
            {
                files.push(path);
            }
        }
    }
    for file in files {
        if stop.load(Ordering::Relaxed) {
            return;
        }
        if let Some(value) = small_text(&file)
            && let Some(base) = registry_path(&value)
        {
            for path in [base.clone(), base.join("WeChat Files"), base.join("xwechat_files")] {
                probe_chat_root(items, 0, &path, stop);
            }
        }
    }
}

fn small_text(path: &Path) -> Option<String> {
    use std::io::Read;
    let mut bytes = Vec::new();
    std::fs::File::open(path).ok()?.take(16_385).read_to_end(&mut bytes).ok()?;
    if bytes.len() > 16_384 {
        return None;
    }
    if bytes.starts_with(&[0xff, 0xfe]) {
        let utf16: Vec<u16> = bytes[2..].as_chunks::<2>().0.iter().map(|b| u16::from_le_bytes(*b)).collect();
        String::from_utf16(&utf16).ok().map(|s| s.trim_matches('\0').trim().to_string())
    } else {
        String::from_utf8(bytes).ok().map(|s| s.trim_start_matches('\u{feff}').trim_matches('\0').trim().to_string())
    }
}

fn probe_chat_root(items: &mut Vec<StorageFinding>, index: usize, root: &Path, stop: &AtomicBool) {
    if stop.load(Ordering::Relaxed) {
        return;
    }
    // Check only the selected root and its immediate account directories.
    // Requiring a real message store avoids flagging empty leftover/default folders.
    probe_account(items, index, root);
    if let Ok(entries) = std::fs::read_dir(root) {
        for entry in entries.take(128).flatten() {
            if stop.load(Ordering::Relaxed) {
                return;
            }
            if entry.file_type().is_ok_and(|kind| kind.is_dir()) {
                probe_account(items, index, &entry.path());
            }
        }
    }
}

fn probe_account(items: &mut Vec<StorageFinding>, index: usize, account: &Path) {
    let markers: &[&str] = if index == 0 {
        &["Msg", "db_storage"]
    } else {
        &["Msg3.0.db", "Msg2.0.db", r"nt_qq\nt_data", "nt_db", "nt_data"]
    };
    for marker in markers {
        let path = account.join(marker);
        if if marker.ends_with(".db") { path.is_file() } else { path.is_dir() } {
            add_location(items, index, StorageKind::ChatHistory, &path);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn merges_install_and_chat_data_without_duplicate_apps_or_locations() {
        let mut items = Vec::new();
        merge_location(&mut items, 0, StorageKind::Installation, r"C:\Apps\WeChat".into());
        merge_location(&mut items, 0, StorageKind::ChatHistory, r"C:\Data\wxid\Msg".into());
        merge_location(&mut items, 0, StorageKind::ChatHistory, r"c:\data\WXID\msg".into());
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].locations.len(), 2);
        assert_eq!(items[0].summary(), "安装 · 聊天记录");
    }

    #[test]
    fn only_matches_supported_apps_with_name_boundaries() {
        assert_eq!(match_app("微信 4.0.1"), Some(0));
        assert_eq!(match_app("QQ9.9"), Some(1));
        assert!(match_app("QQ音乐").is_none());
        assert!(match_app("Steam Streaming Microphone").is_none());
        assert!(match_app("Microsoft Visual C++ 运行库").is_none());
    }

    #[test]
    fn parses_icon_paths_without_turning_arguments_into_directories() {
        assert_eq!(
            icon_executable(r#""C:\Program Files\WeChat\WeChat.exe",0"#),
            Some(r"C:\Program Files\WeChat\WeChat.exe".into())
        );
        assert_eq!(icon_executable(r"C:\Apps\QQ.exe,0"), Some(r"C:\Apps\QQ.exe".into()));
        assert!(registry_path(r"C:relative").is_none());
        assert!(registry_path(r"\\server\share").is_none());
    }

    #[test]
    fn drive_checks_handle_verbatim_and_reject_unc_or_other_disks() {
        assert!(is_c_path(Path::new(r"C:\Apps")));
        assert!(is_c_path(Path::new(r"\\?\c:\Apps")));
        assert!(!is_c_path(Path::new(r"D:\Apps")));
        assert!(!is_c_path(Path::new(r"\\server\C$\Apps")));
        assert!(!is_c_path(Path::new(r"C:relative")));
        assert!(confirmed_c_location(Path::new(r"C:\__lumen_nonexistent_storage_fixture__\QQ")).is_none());
    }

    #[test]
    fn disabling_discards_in_flight_results() {
        let (tx, rx) = crossbeam_channel::bounded(1);
        let cancelled = Arc::new(AtomicBool::new(false));
        let mut scanner =
            StorageScanner { items: Vec::new(), job: Some(ScanJob { rx, cancelled: Arc::clone(&cancelled) }) };
        scanner.clear();
        assert!(cancelled.load(Ordering::Relaxed));
        assert!(tx.try_send(Vec::new()).is_err());
        scanner.poll();
        assert!(scanner.items.is_empty());
    }

    #[test]
    fn chat_probe_requires_real_store_and_resolves_links_to_other_disks() {
        let fixture = std::env::temp_dir().join(format!("lumen-storage-test-{}", std::process::id()));
        let account = fixture.join("WeChat Files/wxid_fixture");
        std::fs::create_dir_all(&account).unwrap();
        let stop = AtomicBool::new(false);
        let mut items = Vec::new();
        probe_chat_root(&mut items, 0, &fixture.join("WeChat Files"), &stop);
        assert!(items.is_empty(), "an empty account folder is not chat data");
        let messages = account.join("Msg");
        std::fs::create_dir_all(&messages).unwrap();
        probe_chat_root(&mut items, 0, &fixture.join("WeChat Files"), &stop);
        let on_c = is_c_path(&std::fs::canonicalize(&messages).unwrap());
        assert_eq!(!items.is_empty(), on_c);
        if on_c {
            assert_eq!(items[0].summary(), "聊天记录");
        }
        let other = Path::new(env!("CARGO_MANIFEST_DIR")).join("target/tmp/storage-other-disk");
        std::fs::create_dir_all(&other).unwrap();
        if on_c && !is_c_path(&std::fs::canonicalize(&other).unwrap()) {
            std::fs::remove_dir(&messages).unwrap();
            if std::os::windows::fs::symlink_dir(&other, &messages).is_ok() {
                items.clear();
                probe_account(&mut items, 0, &account);
                assert!(items.is_empty(), "a C: link to another disk must not produce a C: reminder");
                std::fs::remove_dir(&messages).unwrap();
            }
        }
        std::fs::remove_dir_all(&fixture).unwrap();
        std::fs::remove_dir(&other).unwrap();
    }

    #[test]
    fn weixin4_hash_named_config_finds_custom_save_base() {
        let fixture = std::env::temp_dir().join(format!("lumen-weixin4-config-{}", std::process::id()));
        let appdata = fixture.join("AppData");
        let config = appdata.join(r"Tencent\xwechat\config");
        let base = fixture.join("Custom 微信记录");
        let store = base.join(r"xwechat_files\wxid_fixture\db_storage");
        std::fs::create_dir_all(&config).unwrap();
        std::fs::create_dir_all(&store).unwrap();
        std::fs::write(config.join("51a1fffea11325a1e4104c6b3de47af7.ini"), base.to_string_lossy().as_bytes()).unwrap();
        std::fs::write(config.join("98ae43cd6a1870deb10154bfed5f9eb6.ini"), base.to_string_lossy().as_bytes()).unwrap();
        let mut items = Vec::new();
        probe_wechat_save_configs(&mut items, &appdata, &AtomicBool::new(false));
        let expected = confirmed_c_location(&store);
        assert_eq!(!items.is_empty(), expected.is_some());
        if let Some(expected) = expected {
            assert_eq!(items.len(), 1);
            assert_eq!(items[0].locations.len(), 1);
            assert_eq!(items[0].locations[0].path, expected);
            assert_eq!(items[0].summary(), "聊天记录");
        }
        std::fs::remove_dir_all(&fixture).unwrap();
    }

    #[test]
    fn uninstall_icon_requires_confirmed_main_executable_in_same_directory() {
        let fixture = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join(format!("target/tmp/storage-uninstall-icon-{}", std::process::id()));
        std::fs::create_dir_all(&fixture).unwrap();
        let icon = fixture.join("uninstall.exe");
        std::fs::write(&icon, []).unwrap();
        assert!(install_dir(5, None, Some(&icon.to_string_lossy())).is_none());
        std::fs::write(fixture.join("steam.exe"), []).unwrap();
        assert_eq!(install_dir(5, None, Some(&icon.to_string_lossy())), Some(fixture.clone()));
        std::fs::remove_dir_all(fixture).unwrap();
    }
}
