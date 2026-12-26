use crate::config::AppConfig;
use crate::registry::{
    APP_KEY_NAME, PROG_ID, classes_views, enum_subkeys, expand_env_vars, parse_exe_from_command,
    read_string, registry_views, split_command_args,
};
use std::collections::{HashMap, HashSet};
use std::fs::{self, OpenOptions};
use std::os::windows::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::SystemTime;
use windows_sys::Win32::System::Registry::{HKEY, REG_SAM_FLAGS};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BrowserEngine {
    Chrome,
    Edge,
    Brave,
    Vivaldi,
    Opera,
    Arc,
    ChromiumOther,
    Firefox,
    InternetExplorer,
    Other,
}

#[derive(Debug, Clone)]
pub struct BrowserProfile {
    pub display_name: String,
    pub arg_value: String,
}

#[derive(Debug, Clone)]
pub struct BrowserEntry {
    pub id: String,
    pub base_id: String,
    pub name: String,
    pub exe_path: PathBuf,
    pub icon_path: PathBuf,
    pub icon_index: i32,
    pub engine: BrowserEngine,
    pub profile: Option<BrowserProfile>,
    pub system_url_args: Vec<String>,
    pub extra_args: Vec<String>,
    pub is_legacy: bool,
    pub source: String,
}

impl BrowserEntry {
    pub fn display_label(&self) -> String {
        match &self.profile {
            Some(p) => format!("{} ({})", self.name, p.display_name),
            None => self.name.clone(),
        }
    }

    #[allow(dead_code)]
    pub fn supports_private_mode(&self) -> bool {
        !matches!(self.engine, BrowserEngine::Other | BrowserEngine::Arc)
    }

    #[allow(dead_code)]
    pub fn private_mode_label(&self) -> &'static str {
        match self.engine {
            BrowserEngine::Edge => "InPrivate",
            BrowserEngine::Firefox => "Private Window",
            BrowserEngine::Chrome
            | BrowserEngine::Brave
            | BrowserEngine::Vivaldi
            | BrowserEngine::ChromiumOther => "Incognito",
            BrowserEngine::Opera => "Private Mode",
            _ => "Private",
        }
    }
}

fn read_system_url_args(
    root: HKEY,
    base_key: &str,
    sam: REG_SAM_FLAGS,
    exe_key: &str,
) -> Vec<String> {
    let assoc_key = format!("{base_key}\\Capabilities\\URLAssociations");
    for proto in ["https", "http"] {
        let Some(prog_id) = read_string(root, &assoc_key, Some(proto), sam) else {
            continue;
        };
        if prog_id.trim().is_empty() || prog_id.eq_ignore_ascii_case(PROG_ID) {
            continue;
        }
        let class_cmd_key = format!("Software\\Classes\\{prog_id}\\shell\\open\\command");
        for (c_root, c_sam) in classes_views() {
            let Some(raw_cmd) = read_string(c_root, &class_cmd_key, None, c_sam) else {
                continue;
            };
            let tokens = split_command_args(&raw_cmd);
            let Some(cmd_exe) = tokens.first() else {
                continue;
            };
            let resolved = PathBuf::from(expand_env_vars(cmd_exe));
            if canonical_exe_key(&resolved) != exe_key {
                continue;
            }
            let args: Vec<String> = tokens
                .into_iter()
                .skip(1)
                .filter(|tok| !tok.is_empty() && tok != "%*")
                .collect();
            if args
                .iter()
                .any(|a| a.contains("%1") || a.contains("%L") || a.contains("%l"))
            {
                return args;
            }
        }
    }
    Vec::new()
}

fn canonical_exe_key(path: &Path) -> String {
    let resolved = fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    let s = resolved.to_string_lossy().to_string();
    s.strip_prefix(r"\\?\").unwrap_or(&s).to_ascii_lowercase()
}

fn detect_engine(exe_path: &Path, name: &str) -> BrowserEngine {
    let exe_name = exe_path
        .file_name()
        .map(|s| s.to_string_lossy().to_ascii_lowercase())
        .unwrap_or_default();
    let name_lc = name.to_ascii_lowercase();

    match exe_name.as_str() {
        "chrome.exe" => BrowserEngine::Chrome,
        "msedge.exe" => BrowserEngine::Edge,
        "brave.exe" => BrowserEngine::Brave,
        "vivaldi.exe" => BrowserEngine::Vivaldi,
        "opera.exe" | "launcher.exe" if name_lc.contains("opera") => BrowserEngine::Opera,
        "arc.exe" => BrowserEngine::Arc,
        "firefox.exe" | "zen.exe" | "librewolf.exe" | "waterfox.exe" | "floorp.exe" => {
            BrowserEngine::Firefox
        }
        "iexplore.exe" => BrowserEngine::InternetExplorer,
        "chromium.exe" | "thorium.exe" => BrowserEngine::ChromiumOther,
        _ => {
            if name_lc.contains("firefox")
                || name_lc.contains("zen")
                || name_lc.contains("librewolf")
                || name_lc.contains("waterfox")
                || name_lc.contains("floorp")
            {
                BrowserEngine::Firefox
            } else if name_lc.contains("edge") {
                BrowserEngine::Edge
            } else if name_lc.contains("chrome") {
                BrowserEngine::Chrome
            } else if name_lc.contains("brave") {
                BrowserEngine::Brave
            } else if name_lc.contains("opera") {
                BrowserEngine::Opera
            } else if name_lc.contains("vivaldi") {
                BrowserEngine::Vivaldi
            } else if name_lc.contains("chromium") {
                BrowserEngine::ChromiumOther
            } else {
                BrowserEngine::Other
            }
        }
    }
}

fn parse_icon_spec(spec: &str, fallback_exe: &Path) -> (PathBuf, i32) {
    let trimmed = spec.trim().trim_matches('"');
    if let Some((left, right)) = trimmed.rsplit_once(',')
        && let Ok(idx) = right.trim().parse::<i32>()
    {
        let p = PathBuf::from(expand_env_vars(left.trim().trim_matches('"')));
        if p.exists() {
            return (p, idx);
        }
    }
    let p = PathBuf::from(expand_env_vars(trimmed));
    if p.exists() {
        (p, 0)
    } else {
        (fallback_exe.to_path_buf(), 0)
    }
}

fn is_file_exclusively_locked(path: &Path) -> bool {
    let res = OpenOptions::new().read(true).share_mode(0).open(path);
    matches!(res, Err(ref e) if matches!(e.raw_os_error(), Some(32 | 33)))
}

fn chromium_user_data_dir(engine: BrowserEngine, exe_path: &Path) -> Option<PathBuf> {
    let local_app_data = PathBuf::from(std::env::var_os("LOCALAPPDATA")?);
    let app_data = PathBuf::from(std::env::var_os("APPDATA")?);
    let exe_lc = exe_path.to_string_lossy().to_ascii_lowercase();

    match engine {
        BrowserEngine::Chrome => {
            if exe_lc.contains("chrome beta") {
                Some(local_app_data.join(r"Google\Chrome Beta\User Data"))
            } else if exe_lc.contains("chrome sxs") || exe_lc.contains("canary") {
                Some(local_app_data.join(r"Google\Chrome SxS\User Data"))
            } else if exe_lc.contains("chrome dev") {
                Some(local_app_data.join(r"Google\Chrome Dev\User Data"))
            } else {
                Some(local_app_data.join(r"Google\Chrome\User Data"))
            }
        }
        BrowserEngine::Edge => {
            if exe_lc.contains("edge beta") {
                Some(local_app_data.join(r"Microsoft\Edge Beta\User Data"))
            } else if exe_lc.contains("edge dev") {
                Some(local_app_data.join(r"Microsoft\Edge Dev\User Data"))
            } else if exe_lc.contains("edge sxs") || exe_lc.contains("canary") {
                Some(local_app_data.join(r"Microsoft\Edge SxS\User Data"))
            } else {
                Some(local_app_data.join(r"Microsoft\Edge\User Data"))
            }
        }
        BrowserEngine::Brave => Some(local_app_data.join(r"BraveSoftware\Brave-Browser\User Data")),
        BrowserEngine::Vivaldi => Some(local_app_data.join(r"Vivaldi\User Data")),
        BrowserEngine::Opera => {
            if exe_lc.contains("opera gx") {
                Some(app_data.join(r"Opera Software\Opera GX Stable"))
            } else {
                Some(app_data.join(r"Opera Software\Opera Stable"))
            }
        }
        BrowserEngine::ChromiumOther => {
            if exe_lc.contains("thorium") {
                Some(local_app_data.join(r"Thorium\User Data"))
            } else {
                Some(local_app_data.join(r"Chromium\User Data"))
            }
        }
        _ => None,
    }
}

fn chromium_profile_is_currently_open(profile_dir: &Path) -> Option<SystemTime> {
    let prefs_path = profile_dir.join("Preferences");
    if let Ok(prefs_text) = fs::read_to_string(&prefs_path)
        && let Ok(prefs_json) = serde_json::from_str::<serde_json::Value>(&prefs_text)
        && prefs_json
            .get("profile")
            .and_then(|p| p.get("exit_type"))
            .and_then(|v| v.as_str())
            == Some("Normal")
    {
        return None;
    }

    let sessions_dir = profile_dir.join("Sessions");
    let entries = fs::read_dir(sessions_dir).ok()?;
    let mut newest_lock: Option<SystemTime> = None;
    for entry in entries.flatten() {
        let name = entry.file_name();
        let name_str = name.to_string_lossy();
        if !name_str.starts_with("Session_") {
            continue;
        }
        let path = entry.path();
        if is_file_exclusively_locked(&path) {
            let mtime = entry
                .metadata()
                .and_then(|m| m.modified())
                .unwrap_or(SystemTime::UNIX_EPOCH);
            if newest_lock.is_none_or(|t| mtime >= t) {
                newest_lock = Some(mtime);
            }
        }
    }
    newest_lock
}

fn detect_active_chromium_profile_in_dir(user_data: &Path) -> Option<String> {
    let local_state = user_data.join("Local State");
    let text = fs::read_to_string(local_state).ok()?;
    let json: serde_json::Value = serde_json::from_str(&text).ok()?;
    let profile_obj = json.get("profile")?;
    let last_used = profile_obj
        .get("last_used")
        .and_then(|v| v.as_str())
        .map(str::to_string);
    let info_cache = profile_obj.get("info_cache")?.as_object()?;

    struct OpenCand {
        dir_name: String,
        active_time: f64,
        lock_mtime: SystemTime,
    }

    let mut open_profiles: Vec<OpenCand> = Vec::new();
    for (dir_name, meta) in info_cache {
        if dir_name.eq_ignore_ascii_case("System Profile")
            || dir_name.eq_ignore_ascii_case("Guest Profile")
        {
            continue;
        }
        if let Some(lock_mtime) = chromium_profile_is_currently_open(&user_data.join(dir_name)) {
            let active_time = meta
                .get("active_time")
                .and_then(|v| v.as_f64())
                .unwrap_or(0.0);
            open_profiles.push(OpenCand {
                dir_name: dir_name.clone(),
                active_time,
                lock_mtime,
            });
        }
    }

    if open_profiles.is_empty() {
        return None;
    }

    if let Some(ref lu) = last_used
        && let Some(found) = open_profiles
            .iter()
            .find(|c| c.dir_name.eq_ignore_ascii_case(lu))
    {
        return Some(found.dir_name.clone());
    }

    open_profiles.sort_by(|a, b| {
        b.active_time
            .total_cmp(&a.active_time)
            .then_with(|| b.lock_mtime.cmp(&a.lock_mtime))
    });
    Some(open_profiles.into_iter().next()?.dir_name)
}

fn detect_active_chromium_profile(engine: BrowserEngine, exe_path: &Path) -> Option<String> {
    let user_data = chromium_user_data_dir(engine, exe_path)?;
    detect_active_chromium_profile_in_dir(&user_data)
}

fn detect_chromium_profiles(engine: BrowserEngine, exe_path: &Path) -> Vec<BrowserProfile> {
    let Some(user_data) = chromium_user_data_dir(engine, exe_path) else {
        return Vec::new();
    };
    let local_state = user_data.join("Local State");
    let Ok(text) = fs::read_to_string(local_state) else {
        return Vec::new();
    };
    let Ok(json) = serde_json::from_str::<serde_json::Value>(&text) else {
        return Vec::new();
    };
    let Some(info_cache) = json
        .get("profile")
        .and_then(|p| p.get("info_cache"))
        .and_then(|c| c.as_object())
    else {
        return Vec::new();
    };

    let mut profiles: Vec<BrowserProfile> = info_cache
        .iter()
        .filter_map(|(dir_name, meta)| {
            if dir_name.eq_ignore_ascii_case("System Profile")
                || dir_name.eq_ignore_ascii_case("Guest Profile")
            {
                return None;
            }
            let display_name = meta
                .get("name")
                .and_then(|n| n.as_str())
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| dir_name.clone());
            Some(BrowserProfile {
                display_name,
                arg_value: dir_name.clone(),
            })
        })
        .collect();

    profiles.sort_by(|a, b| {
        let a_def = a.arg_value == "Default";
        let b_def = b.arg_value == "Default";
        b_def
            .cmp(&a_def)
            .then_with(|| a.display_name.cmp(&b.display_name))
    });
    profiles
}

fn gecko_profiles_ini(exe_path: &Path) -> Option<PathBuf> {
    let app_data = PathBuf::from(std::env::var_os("APPDATA")?);
    let exe_name = exe_path
        .file_name()
        .map(|s| s.to_string_lossy().to_ascii_lowercase())
        .unwrap_or_default();

    match exe_name.as_str() {
        "firefox.exe" => Some(app_data.join(r"Mozilla\Firefox\profiles.ini")),
        "zen.exe" => Some(app_data.join(r"zen\profiles.ini")),
        "librewolf.exe" => Some(app_data.join(r"librewolf\profiles.ini")),
        "waterfox.exe" => Some(app_data.join(r"Waterfox\profiles.ini")),
        "floorp.exe" => Some(app_data.join(r"Floorp\profiles.ini")),
        _ => None,
    }
}

struct GeckoProfileMeta {
    name: String,
    dir: Option<PathBuf>,
}

fn parse_firefox_profiles_ini(ini_path: &Path) -> Vec<GeckoProfileMeta> {
    let Ok(text) = fs::read_to_string(ini_path) else {
        return Vec::new();
    };
    let base_dir = ini_path.parent();

    let mut profiles = Vec::new();
    let mut in_profile_section = false;
    let mut current_name: Option<String> = None;
    let mut current_path: Option<String> = None;
    let mut is_relative = true;

    let flush = |profiles: &mut Vec<GeckoProfileMeta>,
                 name: Option<String>,
                 path: Option<String>,
                 rel: bool| {
        if let Some(n) = name {
            let dir = path.and_then(|p| {
                if rel {
                    base_dir.map(|b| b.join(p.replace('/', "\\")))
                } else {
                    Some(PathBuf::from(p))
                }
            });
            profiles.push(GeckoProfileMeta { name: n, dir });
        }
    };

    for raw_line in text.lines() {
        let line = raw_line.trim();
        if line.starts_with('[') && line.ends_with(']') {
            if in_profile_section {
                flush(
                    &mut profiles,
                    current_name.take(),
                    current_path.take(),
                    is_relative,
                );
            }
            let section = &line[1..line.len() - 1];
            in_profile_section = section.starts_with("Profile");
            current_name = None;
            current_path = None;
            is_relative = true;
        } else if in_profile_section {
            if let Some(val) = line.strip_prefix("Name=") {
                let v = val.trim();
                if !v.is_empty() {
                    current_name = Some(v.to_string());
                }
            } else if let Some(val) = line.strip_prefix("Path=") {
                let v = val.trim();
                if !v.is_empty() {
                    current_path = Some(v.to_string());
                }
            } else if let Some(val) = line.strip_prefix("IsRelative=") {
                is_relative = val.trim() != "0";
            }
        }
    }
    if in_profile_section {
        flush(&mut profiles, current_name, current_path, is_relative);
    }

    profiles
}

fn detect_firefox_profiles(exe_path: &Path) -> Vec<BrowserProfile> {
    let Some(ini_path) = gecko_profiles_ini(exe_path) else {
        return Vec::new();
    };
    parse_firefox_profiles_ini(&ini_path)
        .into_iter()
        .map(|p| BrowserProfile {
            display_name: p.name.clone(),
            arg_value: p.name,
        })
        .collect()
}

/// Checks `parent.lock` across Gecko profiles to find an actively running profile.
fn detect_active_firefox_profile_from_ini(ini_path: &Path) -> Option<String> {
    let mut best: Option<(SystemTime, String)> = None;
    for meta in parse_firefox_profiles_ini(ini_path) {
        let Some(dir) = meta.dir else {
            continue;
        };
        let lock_path = dir.join("parent.lock");
        if !lock_path.exists() {
            continue;
        }
        if is_file_exclusively_locked(&lock_path) {
            let mtime = fs::metadata(&lock_path)
                .and_then(|m| m.modified())
                .unwrap_or(SystemTime::UNIX_EPOCH);
            if best.as_ref().is_none_or(|(t, _)| mtime >= *t) {
                best = Some((mtime, meta.name));
            }
        }
    }
    best.map(|(_, name)| name)
}

fn detect_active_firefox_profile(exe_path: &Path) -> Option<String> {
    let ini_path = gecko_profiles_ini(exe_path)?;
    detect_active_firefox_profile_from_ini(&ini_path)
}

fn known_browser_candidates() -> Vec<(&'static str, String)> {
    let candidates = [
        (
            "Google Chrome",
            r"%ProgramFiles%\Google\Chrome\Application\chrome.exe",
        ),
        (
            "Google Chrome",
            r"%ProgramFiles(x86)%\Google\Chrome\Application\chrome.exe",
        ),
        (
            "Google Chrome",
            r"%LocalAppData%\Google\Chrome\Application\chrome.exe",
        ),
        (
            "Google Chrome Beta",
            r"%ProgramFiles%\Google\Chrome Beta\Application\chrome.exe",
        ),
        (
            "Google Chrome Canary",
            r"%LocalAppData%\Google\Chrome SxS\Application\chrome.exe",
        ),
        (
            "Microsoft Edge",
            r"%ProgramFiles(x86)%\Microsoft\Edge\Application\msedge.exe",
        ),
        (
            "Microsoft Edge",
            r"%ProgramFiles%\Microsoft\Edge\Application\msedge.exe",
        ),
        (
            "Microsoft Edge Beta",
            r"%ProgramFiles(x86)%\Microsoft\Edge Beta\Application\msedge.exe",
        ),
        (
            "Microsoft Edge Dev",
            r"%ProgramFiles(x86)%\Microsoft\Edge Dev\Application\msedge.exe",
        ),
        (
            "Mozilla Firefox",
            r"%ProgramFiles%\Mozilla Firefox\firefox.exe",
        ),
        (
            "Mozilla Firefox",
            r"%ProgramFiles(x86)%\Mozilla Firefox\firefox.exe",
        ),
        (
            "Firefox Developer Edition",
            r"%ProgramFiles%\Firefox Developer Edition\firefox.exe",
        ),
        (
            "Firefox Nightly",
            r"%ProgramFiles%\Firefox Nightly\firefox.exe",
        ),
        (
            "Brave",
            r"%ProgramFiles%\BraveSoftware\Brave-Browser\Application\brave.exe",
        ),
        (
            "Brave",
            r"%LocalAppData%\BraveSoftware\Brave-Browser\Application\brave.exe",
        ),
        ("Vivaldi", r"%LocalAppData%\Vivaldi\Application\vivaldi.exe"),
        ("Vivaldi", r"%ProgramFiles%\Vivaldi\Application\vivaldi.exe"),
        ("Opera", r"%LocalAppData%\Programs\Opera\opera.exe"),
        ("Opera GX", r"%LocalAppData%\Programs\Opera GX\opera.exe"),
        ("Zen Browser", r"%ProgramFiles%\Zen Browser\zen.exe"),
        ("Zen Browser", r"%LocalAppData%\Zen Browser\zen.exe"),
        ("Arc", r"%LocalAppData%\Microsoft\WindowsApps\Arc.exe"),
        ("LibreWolf", r"%ProgramFiles%\LibreWolf\librewolf.exe"),
        ("Waterfox", r"%ProgramFiles%\Waterfox\waterfox.exe"),
        ("Floorp", r"%ProgramFiles%\Ablaze Floorp\floorp.exe"),
        (
            "Chromium",
            r"%LocalAppData%\Chromium\Application\chrome.exe",
        ),
        ("Thorium", r"%LocalAppData%\Thorium\Application\thorium.exe"),
    ];
    candidates
        .into_iter()
        .map(|(name, raw)| (name, expand_env_vars(raw)))
        .collect()
}

fn browser_sort_rank(entry: &BrowserEntry) -> (u8, String) {
    if entry.is_legacy {
        return (99, entry.display_label().to_ascii_lowercase());
    }
    let rank = match entry.engine {
        BrowserEngine::Chrome => 1,
        BrowserEngine::Firefox => 2,
        BrowserEngine::Edge => 3,
        BrowserEngine::Brave => 4,
        BrowserEngine::Arc => 5,
        BrowserEngine::Vivaldi => 6,
        BrowserEngine::Opera => 7,
        BrowserEngine::ChromiumOther => 8,
        BrowserEngine::Other => 9,
        BrowserEngine::InternetExplorer => 99,
    };
    (rank, entry.display_label().to_ascii_lowercase())
}

pub fn discover_browsers(config: &AppConfig, include_hidden: bool) -> Vec<BrowserEntry> {
    let self_exe_key = std::env::current_exe()
        .ok()
        .map(|p| canonical_exe_key(&p))
        .unwrap_or_default();

    let mut base_entries: Vec<BrowserEntry> = Vec::new();
    let mut seen_exe_keys: HashSet<String> = HashSet::new();

    // 1. Discover from Windows Registry StartMenuInternet
    for (root, sam) in registry_views() {
        for subkey in enum_subkeys(root, "Software\\Clients\\StartMenuInternet", sam) {
            if subkey.eq_ignore_ascii_case(APP_KEY_NAME) {
                continue;
            }
            let base_key = format!("Software\\Clients\\StartMenuInternet\\{subkey}");
            let Some(cmd) = read_string(
                root,
                &format!("{base_key}\\shell\\open\\command"),
                None,
                sam,
            ) else {
                continue;
            };
            let Some(exe_str) = parse_exe_from_command(&cmd) else {
                continue;
            };
            let exe_path = PathBuf::from(expand_env_vars(&exe_str));
            if !exe_path.exists() {
                continue;
            }
            let exe_key = canonical_exe_key(&exe_path);
            if exe_key == self_exe_key || seen_exe_keys.contains(&exe_key) {
                continue;
            }

            let name = read_string(
                root,
                &format!("{base_key}\\Capabilities"),
                Some("ApplicationName"),
                sam,
            )
            .or_else(|| read_string(root, &base_key, None, sam))
            .filter(|s| !s.trim().is_empty())
            .unwrap_or_else(|| subkey.clone());

            let icon_spec = read_string(root, &format!("{base_key}\\DefaultIcon"), None, sam)
                .or_else(|| {
                    read_string(
                        root,
                        &format!("{base_key}\\Capabilities"),
                        Some("ApplicationIcon"),
                        sam,
                    )
                })
                .unwrap_or_else(|| format!("{},0", exe_path.display()));
            let (icon_path, icon_index) = parse_icon_spec(&icon_spec, &exe_path);
            let engine = detect_engine(&exe_path, &name);
            let is_legacy = engine == BrowserEngine::InternetExplorer;
            let system_url_args = read_system_url_args(root, &base_key, sam, &exe_key);

            seen_exe_keys.insert(exe_key.clone());
            base_entries.push(BrowserEntry {
                id: exe_key.clone(),
                base_id: exe_key,
                name,
                exe_path,
                icon_path,
                icon_index,
                engine,
                profile: None,
                system_url_args,
                extra_args: Vec::new(),
                is_legacy,
                source: "Windows Registry".to_string(),
            });
        }
    }

    // 2. Supplement with well-known installed paths
    for (name, path_str) in known_browser_candidates() {
        let exe_path = PathBuf::from(&path_str);
        if !exe_path.exists() {
            continue;
        }
        let exe_key = canonical_exe_key(&exe_path);
        if exe_key == self_exe_key || seen_exe_keys.contains(&exe_key) {
            continue;
        }
        let engine = detect_engine(&exe_path, name);
        seen_exe_keys.insert(exe_key.clone());
        base_entries.push(BrowserEntry {
            id: exe_key.clone(),
            base_id: exe_key,
            name: name.to_string(),
            icon_path: exe_path.clone(),
            exe_path,
            icon_index: 0,
            engine,
            profile: None,
            system_url_args: Vec::new(),
            extra_args: Vec::new(),
            is_legacy: false,
            source: "Installed Path".to_string(),
        });
    }

    // 3. Merge custom browsers configured by user
    for custom in &config.custom_browsers {
        let exe_path = PathBuf::from(expand_env_vars(&custom.exe_path));
        if !exe_path.exists() {
            continue;
        }
        let exe_key = canonical_exe_key(&exe_path);
        if exe_key == self_exe_key || seen_exe_keys.contains(&exe_key) {
            continue;
        }
        let engine = detect_engine(&exe_path, &custom.name);
        seen_exe_keys.insert(exe_key.clone());
        base_entries.push(BrowserEntry {
            id: exe_key.clone(),
            base_id: exe_key,
            name: custom.name.clone(),
            icon_path: exe_path.clone(),
            exe_path,
            icon_index: 0,
            engine,
            profile: None,
            system_url_args: Vec::new(),
            extra_args: custom.extra_args.clone(),
            is_legacy: false,
            source: "Custom".to_string(),
        });
    }

    // 4. Expand profiles when enabled and >= 2 profiles exist
    let mut final_entries: Vec<BrowserEntry> = Vec::new();
    for entry in base_entries {
        if entry.is_legacy && !config.show_legacy_browsers && !include_hidden {
            continue;
        }

        let profiles = if config.show_profiles && !entry.is_legacy {
            match entry.engine {
                BrowserEngine::Chrome
                | BrowserEngine::Edge
                | BrowserEngine::Brave
                | BrowserEngine::Vivaldi
                | BrowserEngine::ChromiumOther => {
                    detect_chromium_profiles(entry.engine, &entry.exe_path)
                }
                BrowserEngine::Firefox => detect_firefox_profiles(&entry.exe_path),
                _ => Vec::new(),
            }
        } else {
            Vec::new()
        };

        if profiles.len() >= 2 {
            for prof in profiles {
                let mut e = entry.clone();
                e.id = format!("{}::{}", entry.base_id, prof.arg_value);
                e.profile = Some(prof);
                if include_hidden || !config.is_browser_hidden(&e.id) {
                    final_entries.push(e);
                }
            }
        } else if include_hidden || !config.is_browser_hidden(&entry.id) {
            final_entries.push(entry);
        }
    }

    // 5. Put last used browser first (if configured) or deterministic order
    final_entries.sort_by_key(browser_sort_rank);

    // Deduplicate ids defensively
    let mut seen_ids = HashSet::new();
    final_entries.retain(|e| seen_ids.insert(e.id.clone()));
    final_entries
}

pub fn find_browser_by_id<'a>(browsers: &'a [BrowserEntry], id: &str) -> Option<&'a BrowserEntry> {
    let target = id.to_ascii_lowercase();
    let target_base = target.split("::").next().unwrap_or(&target);
    browsers
        .iter()
        .find(|b| b.id.to_ascii_lowercase() == target)
        .or_else(|| {
            browsers.iter().find(|b| {
                b.base_id.to_ascii_lowercase() == target_base
                    && b.profile
                        .as_ref()
                        .is_some_and(|p| p.arg_value.eq_ignore_ascii_case("Default"))
            })
        })
        .or_else(|| {
            browsers
                .iter()
                .find(|b| b.base_id.to_ascii_lowercase() == target_base)
        })
}

fn substitute_url_placeholder(template: &str, target_url: &str) -> String {
    if template == "%1" || template == "%L" || template == "%l" {
        return target_url.to_string();
    }
    template
        .replace("%1", target_url)
        .replace("%L", target_url)
        .replace("%l", target_url)
}

pub fn build_launch_args(
    browser: &BrowserEntry,
    target_url: &str,
    private_mode: bool,
) -> Vec<String> {
    let mut args = browser.extra_args.clone();

    // When no specific profile is chosen (e.g. "Show browser profiles" is unchecked) and
    // private mode isn't requested, mirror Windows' default system URL handler so links open
    // in the currently active profile window or fall back to the browser's default profile.
    if browser.profile.is_none() && !private_mode && args.is_empty() {
        if !browser.system_url_args.is_empty() {
            return browser
                .system_url_args
                .iter()
                .map(|a| substitute_url_placeholder(a, target_url))
                .collect();
        }
        return match browser.engine {
            BrowserEngine::Chrome
            | BrowserEngine::Edge
            | BrowserEngine::Brave
            | BrowserEngine::Vivaldi
            | BrowserEngine::ChromiumOther => {
                vec!["--single-argument".to_string(), target_url.to_string()]
            }
            BrowserEngine::Firefox => {
                vec![
                    "-osint".to_string(),
                    "-url".to_string(),
                    target_url.to_string(),
                ]
            }
            BrowserEngine::Opera
            | BrowserEngine::Arc
            | BrowserEngine::InternetExplorer
            | BrowserEngine::Other => vec![target_url.to_string()],
        };
    }

    match browser.engine {
        BrowserEngine::Chrome
        | BrowserEngine::Edge
        | BrowserEngine::Brave
        | BrowserEngine::Vivaldi
        | BrowserEngine::Opera
        | BrowserEngine::ChromiumOther => {
            if let Some(prof) = &browser.profile {
                args.push(format!("--profile-directory={}", prof.arg_value));
            }
            if private_mode {
                match browser.engine {
                    BrowserEngine::Edge => args.push("-inprivate".to_string()),
                    BrowserEngine::Opera => args.push("--private".to_string()),
                    _ => args.push("--incognito".to_string()),
                }
            }
            args.push(target_url.to_string());
        }
        BrowserEngine::Firefox => {
            if let Some(prof) = &browser.profile {
                args.push("-P".to_string());
                args.push(prof.arg_value.clone());
            }
            if private_mode {
                args.push("-private-window".to_string());
                args.push(target_url.to_string());
            } else {
                args.push("-url".to_string());
                args.push(target_url.to_string());
            }
        }
        BrowserEngine::Arc | BrowserEngine::InternetExplorer | BrowserEngine::Other => {
            args.push(target_url.to_string());
        }
    }

    args
}

pub fn launch_browser(
    browser: &BrowserEntry,
    target_url: &str,
    private_mode: bool,
) -> Result<(), String> {
    let active_profile = if browser.profile.is_none() {
        match browser.engine {
            BrowserEngine::Firefox => detect_active_firefox_profile(&browser.exe_path),
            BrowserEngine::Chrome
            | BrowserEngine::Edge
            | BrowserEngine::Brave
            | BrowserEngine::Vivaldi
            | BrowserEngine::ChromiumOther => {
                detect_active_chromium_profile(browser.engine, &browser.exe_path)
            }
            BrowserEngine::Opera
            | BrowserEngine::Arc
            | BrowserEngine::InternetExplorer
            | BrowserEngine::Other => None,
        }
    } else {
        None
    };

    let effective = active_profile.map(|active_name| {
        let mut b = browser.clone();
        b.profile = Some(BrowserProfile {
            display_name: active_name.clone(),
            arg_value: active_name,
        });
        b
    });
    let target_browser = effective.as_ref().unwrap_or(browser);
    let args = build_launch_args(target_browser, target_url, private_mode);
    Command::new(&target_browser.exe_path)
        .args(&args)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| format!("Failed to launch {}: {e}", browser.display_label()))?;
    Ok(())
}

/// Helper used by Windows registry/icons mapping when multiple entries share exe
pub fn _group_by_exe(entries: &[BrowserEntry]) -> HashMap<String, Vec<&BrowserEntry>> {
    let mut map: HashMap<String, Vec<&BrowserEntry>> = HashMap::new();
    for entry in entries {
        map.entry(entry.base_id.clone()).or_default().push(entry);
    }
    map
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dummy_browser(engine: BrowserEngine, profile: Option<&str>) -> BrowserEntry {
        BrowserEntry {
            id: "test".to_string(),
            base_id: "test".to_string(),
            name: "Test".to_string(),
            exe_path: PathBuf::from(r"C:\test\browser.exe"),
            icon_path: PathBuf::from(r"C:\test\browser.exe"),
            icon_index: 0,
            engine,
            profile: profile.map(|p| BrowserProfile {
                display_name: p.to_string(),
                arg_value: p.to_string(),
            }),
            system_url_args: Vec::new(),
            extra_args: Vec::new(),
            is_legacy: false,
            source: "Test".to_string(),
        }
    }

    #[test]
    fn builds_expected_launch_args_for_chrome_edge_firefox() {
        let chrome = dummy_browser(BrowserEngine::Chrome, Some("Profile 2"));
        assert_eq!(
            build_launch_args(&chrome, "https://rust-lang.org", true),
            vec![
                "--profile-directory=Profile 2",
                "--incognito",
                "https://rust-lang.org"
            ]
        );

        let chrome_sys = dummy_browser(BrowserEngine::Chrome, None);
        assert_eq!(
            build_launch_args(&chrome_sys, "https://rust-lang.org", false),
            vec!["--single-argument", "https://rust-lang.org"]
        );

        let edge = dummy_browser(BrowserEngine::Edge, None);
        assert_eq!(
            build_launch_args(&edge, "https://example.com", true),
            vec!["-inprivate", "https://example.com"]
        );

        let ff = dummy_browser(BrowserEngine::Firefox, Some("Work"));
        assert_eq!(
            build_launch_args(&ff, "https://mozilla.org", true),
            vec!["-P", "Work", "-private-window", "https://mozilla.org"]
        );
        assert_eq!(
            build_launch_args(&ff, "https://mozilla.org", false),
            vec!["-P", "Work", "-url", "https://mozilla.org"]
        );

        let ff_sys = dummy_browser(BrowserEngine::Firefox, None);
        assert_eq!(
            build_launch_args(&ff_sys, "https://mozilla.org", false),
            vec!["-osint", "-url", "https://mozilla.org"]
        );
    }

    #[test]
    fn finds_browser_across_profile_toggle_states() {
        let mut base = dummy_browser(BrowserEngine::Chrome, None);
        base.id = r"c:\chrome\chrome.exe".to_string();
        base.base_id = r"c:\chrome\chrome.exe".to_string();

        let entries = [base];
        let matched = find_browser_by_id(&entries, r"c:\chrome\chrome.exe::Profile 1");
        assert!(matched.is_some());
        assert_eq!(matched.unwrap().id, r"c:\chrome\chrome.exe");
    }

    #[test]
    fn discovers_installed_browsers_without_crashing() {
        let cfg = AppConfig::default();
        let list = discover_browsers(&cfg, true);
        assert!(
            !list.is_empty(),
            "Expected at least one installed browser on Windows"
        );

        let no_prof_cfg = AppConfig {
            show_profiles: false,
            ..Default::default()
        };
        let collapsed = discover_browsers(&no_prof_cfg, false);
        assert!(!collapsed.is_empty());
        assert!(collapsed.iter().all(|b| b.profile.is_none()));
    }

    #[test]
    fn detects_active_locked_firefox_profile_and_ignores_unlocked() {
        let base = std::env::temp_dir().join(format!("bp_ff_lock_test_{}", std::process::id()));
        let p1_dir = base.join("Profiles").join("p1");
        let p3_dir = base.join("Profiles").join("p3");
        let _ = fs::create_dir_all(&p1_dir);
        let _ = fs::create_dir_all(&p3_dir);
        // Unlocked stale lock on p1
        let _ = fs::write(p1_dir.join("parent.lock"), b"");
        // Exclusively locked parent.lock on p3 simulating active Firefox process
        let _guard = OpenOptions::new()
            .create(true)
            .read(true)
            .write(true)
            .truncate(true)
            .share_mode(0)
            .open(p3_dir.join("parent.lock"))
            .expect("lock p3");

        let ini = base.join("profiles.ini");
        fs::write(
            &ini,
            "[Profile0]\nName=default-release\nIsRelative=1\nPath=Profiles/p1\n\n[Profile2]\nName=Work3\nIsRelative=1\nPath=Profiles/p3\n",
        )
        .expect("write ini");

        assert_eq!(
            detect_active_firefox_profile_from_ini(&ini),
            Some("Work3".to_string())
        );

        drop(_guard);
        assert_eq!(detect_active_firefox_profile_from_ini(&ini), None);
        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn detects_active_locked_chromium_profile_and_skips_closed_last_used() {
        let base = std::env::temp_dir().join(format!("bp_cr_lock_test_{}", std::process::id()));
        let p2_dir = base.join("Profile 2");
        let p3_dir = base.join("Profile 3");
        let _ = fs::create_dir_all(p2_dir.join("Sessions"));
        let _ = fs::create_dir_all(p3_dir.join("Sessions"));

        // Local State still reports Profile 2 as last_used with higher active_time,
        // just like Chrome does when Profile 2 was just closed while Profile 3 was minimized.
        fs::write(
            base.join("Local State"),
            r#"{
              "profile": {
                "last_used": "Profile 2",
                "info_cache": {
                  "Profile 2": { "name": "Two", "active_time": 2000.0 },
                  "Profile 3": { "name": "Three", "active_time": 1000.0 }
                }
              }
            }"#,
        )
        .expect("write local state");

        // Profile 2 closed cleanly (Normal + unlocked session)
        fs::write(
            p2_dir.join("Preferences"),
            r#"{"profile":{"exit_type":"Normal"}}"#,
        )
        .expect("write p2 prefs");
        fs::write(p2_dir.join("Sessions").join("Session_200"), b"x").expect("write p2 sess");

        // Profile 3 is still running (Crashed + locked Session_300)
        fs::write(
            p3_dir.join("Preferences"),
            r#"{"profile":{"exit_type":"Crashed"}}"#,
        )
        .expect("write p3 prefs");
        let p3_guard = OpenOptions::new()
            .create(true)
            .read(true)
            .write(true)
            .truncate(true)
            .share_mode(0)
            .open(p3_dir.join("Sessions").join("Session_300"))
            .expect("lock p3 sess");

        assert_eq!(
            detect_active_chromium_profile_in_dir(&base),
            Some("Profile 3".to_string())
        );

        // If both Profile 2 and Profile 3 are actively running, prefer last_used ("Profile 2")
        fs::write(
            p2_dir.join("Preferences"),
            r#"{"profile":{"exit_type":"Crashed"}}"#,
        )
        .expect("write p2 open prefs");
        let p2_guard = OpenOptions::new()
            .create(true)
            .read(true)
            .write(true)
            .truncate(true)
            .share_mode(0)
            .open(p2_dir.join("Sessions").join("Session_200"))
            .expect("lock p2 sess");
        assert_eq!(
            detect_active_chromium_profile_in_dir(&base),
            Some("Profile 2".to_string())
        );

        // Once both close (all unlocked), return None so system default takes over
        drop(p2_guard);
        drop(p3_guard);
        assert_eq!(detect_active_chromium_profile_in_dir(&base), None);
        let _ = fs::remove_dir_all(&base);
    }
}
