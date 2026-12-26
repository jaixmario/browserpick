use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum ThemeMode {
    #[default]
    System,
    Dark,
    Light,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DomainRule {
    pub browser_id: String,
    pub browser_name: String,
    #[serde(default)]
    pub private_mode: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CustomBrowser {
    pub name: String,
    pub exe_path: String,
    #[serde(default)]
    pub extra_args: Vec<String>,
}

const CURRENT_CONFIG_VERSION: u32 = 3;

fn deserialize_legacy_version() -> u32 {
    0
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct AppConfig {
    #[serde(default = "deserialize_legacy_version")]
    pub config_version: u32,
    pub theme: ThemeMode,
    pub show_legacy_browsers: bool,
    pub show_profiles: bool,
    pub auto_close_on_blur: bool,
    pub hidden_browsers: Vec<String>,
    pub custom_browsers: Vec<CustomBrowser>,
    pub domain_rules: BTreeMap<String, DomainRule>,
    pub last_used_browser: Option<String>,
}

impl Default for AppConfig {
    fn default() -> Self {
        Self {
            config_version: CURRENT_CONFIG_VERSION,
            theme: ThemeMode::System,
            show_legacy_browsers: false,
            show_profiles: true,
            auto_close_on_blur: true,
            hidden_browsers: Vec::new(),
            custom_browsers: Vec::new(),
            domain_rules: BTreeMap::new(),
            last_used_browser: None,
        }
    }
}

impl AppConfig {
    pub fn from_json_str(contents: &str) -> Self {
        let mut cfg = serde_json::from_str::<AppConfig>(contents).unwrap_or_default();
        if cfg.config_version < CURRENT_CONFIG_VERSION {
            // Enable native Windows 11 Open With popup light-dismiss on upgrade
            cfg.auto_close_on_blur = true;
            cfg.config_version = CURRENT_CONFIG_VERSION;
        }
        cfg
    }

    pub fn config_path() -> PathBuf {
        if let Some(appdata) = std::env::var_os("APPDATA") {
            PathBuf::from(appdata)
                .join("BrowserPick")
                .join("config.json")
        } else if let Ok(exe) = std::env::current_exe() {
            exe.parent()
                .unwrap_or_else(|| Path::new("."))
                .join("browserpick.config.json")
        } else {
            PathBuf::from("browserpick.config.json")
        }
    }

    pub fn load() -> Self {
        let path = Self::config_path();
        match fs::read_to_string(&path) {
            Ok(contents) => Self::from_json_str(&contents),
            Err(_) => Self::default(),
        }
    }

    pub fn save(&self) -> Result<(), String> {
        let path = Self::config_path();
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)
                .map_err(|e| format!("Failed to create config directory: {e}"))?;
        }
        let json = serde_json::to_string_pretty(self)
            .map_err(|e| format!("Failed to serialize config: {e}"))?;
        let tmp_path = path.with_extension("json.tmp");
        fs::write(&tmp_path, json).map_err(|e| format!("Failed to write config: {e}"))?;
        if path.exists() {
            let _ = fs::remove_file(&path);
        }
        fs::rename(&tmp_path, &path).map_err(|e| format!("Failed to save config: {e}"))?;
        Ok(())
    }

    pub fn is_browser_hidden(&self, browser_id: &str) -> bool {
        let needle = browser_id.to_ascii_lowercase();
        self.hidden_browsers
            .iter()
            .any(|b| b.to_ascii_lowercase() == needle)
    }

    pub fn set_browser_hidden(&mut self, browser_id: &str, hidden: bool) {
        let needle = browser_id.to_ascii_lowercase();
        self.hidden_browsers
            .retain(|b| b.to_ascii_lowercase() != needle);
        if hidden {
            self.hidden_browsers.push(browser_id.to_string());
        }
    }

    pub fn match_domain_rule(&self, host: &str) -> Option<(String, &DomainRule)> {
        let host_lc = host.trim().to_ascii_lowercase();
        if host_lc.is_empty() {
            return None;
        }
        if let Some((k, v)) = self
            .domain_rules
            .iter()
            .find(|(k, _)| k.to_ascii_lowercase() == host_lc)
        {
            return Some((k.clone(), v));
        }

        // Support wildcard rules like "*.github.com"
        for (pattern, rule) in &self.domain_rules {
            let pat = pattern.trim().to_ascii_lowercase();
            if let Some(suffix) = pat.strip_prefix("*.")
                && host_lc.len() > suffix.len()
                && host_lc.ends_with(suffix)
                && host_lc.as_bytes()[host_lc.len() - suffix.len() - 1] == b'.'
            {
                return Some((pattern.clone(), rule));
            }
        }
        None
    }
}

pub fn extract_host(target: &str) -> Option<String> {
    let trimmed = target.trim();
    let scheme_idx = trimmed.find("://")?;
    let scheme = trimmed[..scheme_idx].to_ascii_lowercase();
    if scheme == "file" {
        return None;
    }
    let after_scheme = &trimmed[scheme_idx + 3..];
    let authority_end = after_scheme
        .find(['/', '?', '#'])
        .unwrap_or(after_scheme.len());
    let authority = &after_scheme[..authority_end];
    if authority.is_empty() {
        return None;
    }
    let host_port = authority
        .rsplit_once('@')
        .map(|(_, right)| right)
        .unwrap_or(authority);

    let host = if host_port.starts_with('[') {
        if let Some(close) = host_port.find(']') {
            &host_port[..=close]
        } else {
            host_port
        }
    } else if let Some((h, _port)) = host_port.rsplit_once(':') {
        h
    } else {
        host_port
    };

    let host_clean = host.trim().trim_end_matches('.').to_ascii_lowercase();
    if host_clean.is_empty() {
        None
    } else {
        Some(host_clean)
    }
}

/// Normalizes a CLI argument (URL or local HTML file) and prevents flag injection.
pub fn normalize_target(raw: &str) -> Option<String> {
    let trimmed = raw.trim().trim_matches('"').trim();
    if trimmed.is_empty() || trimmed.starts_with('-') {
        return None;
    }

    if let Some(pos) = trimmed.find("://") {
        let scheme = &trimmed[..pos];
        if !scheme.is_empty()
            && scheme
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '-' | '.'))
        {
            return Some(trimmed.to_string());
        }
    }

    // Check if it's an existing local path (e.g., user opened an .html file)
    let path = Path::new(trimmed);
    if path.exists() {
        return Some(
            fs::canonicalize(path)
                .map(|p| {
                    let s = p.to_string_lossy().to_string();
                    s.strip_prefix(r"\\?\").unwrap_or(&s).to_string()
                })
                .unwrap_or_else(|_| trimmed.to_string()),
        );
    }

    // Allow common bare domain invocation like `browserpick.exe example.com/docs`
    if !trimmed.contains(' ') && trimmed.contains('.') {
        return Some(format!("https://{trimmed}"));
    }

    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn host_extraction_handles_ports_auth_paths_and_ipv6() {
        assert_eq!(
            extract_host("https://GitHub.COM/rust-lang/rust?tab=readme"),
            Some("github.com".to_string())
        );
        assert_eq!(
            extract_host("http://user:pass@localhost:8080/api"),
            Some("localhost".to_string())
        );
        assert_eq!(
            extract_host("https://[::1]:3000/test"),
            Some("[::1]".to_string())
        );
        assert_eq!(extract_host("file:///C:/test/index.html"), None);
    }

    #[test]
    fn domain_rule_matching_supports_exact_and_wildcard() {
        let mut cfg = AppConfig::default();
        cfg.domain_rules.insert(
            "github.com".to_string(),
            DomainRule {
                browser_id: "firefox".to_string(),
                browser_name: "Firefox".to_string(),
                private_mode: false,
            },
        );
        cfg.domain_rules.insert(
            "*.google.com".to_string(),
            DomainRule {
                browser_id: "chrome".to_string(),
                browser_name: "Chrome".to_string(),
                private_mode: false,
            },
        );

        assert_eq!(
            cfg.match_domain_rule("github.com")
                .map(|(_, r)| r.browser_id.as_str()),
            Some("firefox")
        );
        assert_eq!(
            cfg.match_domain_rule("docs.google.com")
                .map(|(_, r)| r.browser_id.as_str()),
            Some("chrome")
        );
        assert!(cfg.match_domain_rule("notgoogle.com").is_none());
    }

    #[test]
    fn normalize_target_rejects_flags_and_normalizes_bare_domains() {
        assert_eq!(normalize_target("--incognito"), None);
        assert_eq!(
            normalize_target("https://example.com/a?b=1"),
            Some("https://example.com/a?b=1".to_string())
        );
        assert_eq!(
            normalize_target("example.com/docs"),
            Some("https://example.com/docs".to_string())
        );
    }

    #[test]
    fn migrates_legacy_and_v2_config_auto_close_while_preserving_v3_opt_out() {
        let legacy = AppConfig::from_json_str(r#"{"auto_close_on_blur": false}"#);
        assert_eq!(legacy.config_version, CURRENT_CONFIG_VERSION);
        assert!(legacy.auto_close_on_blur);

        let v2 = AppConfig::from_json_str(r#"{"config_version": 2, "auto_close_on_blur": false}"#);
        assert_eq!(v2.config_version, CURRENT_CONFIG_VERSION);
        assert!(v2.auto_close_on_blur);

        let v3 = AppConfig::from_json_str(r#"{"config_version": 3, "auto_close_on_blur": false}"#);
        assert_eq!(v3.config_version, CURRENT_CONFIG_VERSION);
        assert!(!v3.auto_close_on_blur);
    }
}
