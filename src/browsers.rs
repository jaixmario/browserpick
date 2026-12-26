use crate::config::AppConfig;
use crate::registry::{
    APP_KEY_NAME, enum_subkeys, expand_env_vars, parse_exe_from_command, read_string,
    registry_views,
};
use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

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
        _ => None,
    }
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

fn detect_firefox_profiles(exe_path: &Path) -> Vec<BrowserProfile> {
    let Some(ini_path) = gecko_profiles_ini(exe_path) else {
        return Vec::new();
    };
    let Ok(text) = fs::read_to_string(ini_path) else {
        return Vec::new();
    };

    let mut profiles = Vec::new();
    let mut in_profile_section = false;
    let mut current_name: Option<String> = None;

    for raw_line in text.lines() {
        let line = raw_line.trim();
        if line.starts_with('[') && line.ends_with(']') {
            if in_profile_section && let Some(name) = current_name.take() {
                profiles.push(BrowserProfile {
                    display_name: name.clone(),
                    arg_value: name,
                });
            }
            let section = &line[1..line.len() - 1];
            in_profile_section = section.starts_with("Profile");
            current_name = None;
        } else if in_profile_section && let Some(val) = line.strip_prefix("Name=") {
            let v = val.trim();
            if !v.is_empty() {
                current_name = Some(v.to_string());
            }
        }
    }
    if in_profile_section && let Some(name) = current_name.take() {
        profiles.push(BrowserProfile {
            display_name: name.clone(),
            arg_value: name,
        });
    }

    profiles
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
    browsers
        .iter()
        .find(|b| b.id.to_ascii_lowercase() == target)
        .or_else(|| {
            browsers
                .iter()
                .find(|b| b.base_id.to_ascii_lowercase() == target)
        })
}

pub fn build_launch_args(
    browser: &BrowserEntry,
    target_url: &str,
    private_mode: bool,
) -> Vec<String> {
    let mut args = browser.extra_args.clone();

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
    let args = build_launch_args(browser, target_url, private_mode);
    Command::new(&browser.exe_path)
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
    }

    #[test]
    fn discovers_installed_browsers_without_crashing() {
        let cfg = AppConfig::default();
        let list = discover_browsers(&cfg, true);
        assert!(
            !list.is_empty(),
            "Expected at least one installed browser on Windows"
        );
    }
}
