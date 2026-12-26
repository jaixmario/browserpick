use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use windows_sys::Win32::Foundation::ERROR_FILE_NOT_FOUND;
use windows_sys::Win32::System::Com::CoTaskMemFree;
use windows_sys::Win32::System::Environment::ExpandEnvironmentStringsW;
use windows_sys::Win32::System::Registry::{
    HKEY, HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE, KEY_READ, KEY_WOW64_32KEY, KEY_WOW64_64KEY,
    KEY_WRITE, REG_DWORD, REG_EXPAND_SZ, REG_OPTION_NON_VOLATILE, REG_SAM_FLAGS, REG_SZ,
    RegCloseKey, RegCreateKeyExW, RegDeleteTreeW, RegDeleteValueW, RegEnumKeyExW, RegOpenKeyExW,
    RegQueryValueExW, RegSetValueExW,
};
use windows_sys::Win32::UI::Shell::{
    ASSOCF_IS_PROTOCOL, ASSOCF_NOTRUNCATE, ASSOCSTR, ASSOCSTR_EXECUTABLE, ASSOCSTR_PROGID,
    AssocQueryStringW, FOLDERID_CommonPrograms, FOLDERID_Desktop, FOLDERID_Programs,
    FOLDERID_PublicDesktop, SHCNE_ASSOCCHANGED, SHCNF_IDLIST, SHChangeNotify, SHGetKnownFolderPath,
    ShellExecuteW,
};
use windows_sys::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;
use windows_sys::core::GUID;

pub const APP_KEY_NAME: &str = "BrowserPick";
pub const PROG_ID: &str = "BrowserPickHTML";
pub const APP_DISPLAY_NAME: &str = "BrowserPick";
pub const APP_DESCRIPTION: &str =
    "Middleware browser selector that asks which browser should open your links.";

const ERROR_SUCCESS_U32: u32 = 0;

#[derive(Debug, Clone)]
pub struct RegistrationStatus {
    pub is_registered: bool,
    pub registered_exe_matches: bool,
    pub registered_exe_path: Option<String>,
    pub http_prog_id: Option<String>,
    pub https_prog_id: Option<String>,
    pub is_default_http: bool,
    pub is_default_https: bool,
}

impl RegistrationStatus {
    pub fn is_fully_default(&self) -> bool {
        self.is_registered
            && self.registered_exe_matches
            && self.is_default_http
            && self.is_default_https
    }

    pub fn is_partially_default(&self) -> bool {
        self.is_registered && (self.is_default_http || self.is_default_https)
    }
}

pub struct RegKey(pub HKEY);

impl Drop for RegKey {
    fn drop(&mut self) {
        if !self.0.is_null() {
            unsafe {
                RegCloseKey(self.0);
            }
        }
    }
}

fn to_wide_null(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

fn from_wide_slice(buf: &[u16]) -> String {
    let end = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
    String::from_utf16_lossy(&buf[..end])
}

pub fn expand_env_vars(input: &str) -> String {
    if !input.contains('%') {
        return input.to_string();
    }
    let wide = to_wide_null(input);
    let mut out = vec![0u16; 4096];
    let len =
        unsafe { ExpandEnvironmentStringsW(wide.as_ptr(), out.as_mut_ptr(), out.len() as u32) };
    if len > 0 && (len as usize) <= out.len() {
        from_wide_slice(&out)
    } else {
        input.to_string()
    }
}

pub fn open_key(root: HKEY, subkey: &str, sam: REG_SAM_FLAGS) -> Option<RegKey> {
    let wide = to_wide_null(subkey);
    let mut hkey: HKEY = std::ptr::null_mut();
    let res = unsafe { RegOpenKeyExW(root, wide.as_ptr(), 0, sam, &mut hkey) };
    if res == ERROR_SUCCESS_U32 {
        Some(RegKey(hkey))
    } else {
        None
    }
}

fn create_key(root: HKEY, subkey: &str) -> Result<RegKey, String> {
    let wide = to_wide_null(subkey);
    let mut hkey: HKEY = std::ptr::null_mut();
    let res = unsafe {
        RegCreateKeyExW(
            root,
            wide.as_ptr(),
            0,
            std::ptr::null(),
            REG_OPTION_NON_VOLATILE,
            KEY_WRITE | KEY_READ,
            std::ptr::null(),
            &mut hkey,
            std::ptr::null_mut(),
        )
    };
    if res == ERROR_SUCCESS_U32 {
        Ok(RegKey(hkey))
    } else {
        Err(format!(
            "Failed to create registry key HKCU\\{subkey} (error {res})"
        ))
    }
}

fn set_sz(key: &RegKey, name: Option<&str>, value: &str) -> Result<(), String> {
    let wide_val = to_wide_null(value);
    let wide_name = name.map(to_wide_null);
    let name_ptr = wide_name
        .as_ref()
        .map(|w| w.as_ptr())
        .unwrap_or(std::ptr::null());

    let res = unsafe {
        RegSetValueExW(
            key.0,
            name_ptr,
            0,
            REG_SZ,
            wide_val.as_ptr() as *const u8,
            (wide_val.len() * 2) as u32,
        )
    };
    if res == ERROR_SUCCESS_U32 {
        Ok(())
    } else {
        Err(format!(
            "Failed to set registry string {:?} (error {res})",
            name.unwrap_or("(Default)")
        ))
    }
}

fn set_dword(key: &RegKey, name: &str, value: u32) -> Result<(), String> {
    let wide_name = to_wide_null(name);
    let bytes = value.to_le_bytes();
    let res = unsafe {
        RegSetValueExW(
            key.0,
            wide_name.as_ptr(),
            0,
            REG_DWORD,
            bytes.as_ptr(),
            bytes.len() as u32,
        )
    };
    if res == ERROR_SUCCESS_U32 {
        Ok(())
    } else {
        Err(format!("Failed to set registry DWORD {name} (error {res})"))
    }
}

pub fn read_sz(key: &RegKey, name: Option<&str>) -> Option<String> {
    let wide_name = name.map(to_wide_null);
    let name_ptr = wide_name
        .as_ref()
        .map(|w| w.as_ptr())
        .unwrap_or(std::ptr::null());

    let mut reg_type = 0u32;
    let mut size: u32 = 0;
    let res = unsafe {
        RegQueryValueExW(
            key.0,
            name_ptr,
            std::ptr::null_mut(),
            &mut reg_type,
            std::ptr::null_mut(),
            &mut size,
        )
    };
    if res != ERROR_SUCCESS_U32 || size == 0 {
        return None;
    }

    let mut buf = vec![0u8; size as usize];
    let res2 = unsafe {
        RegQueryValueExW(
            key.0,
            name_ptr,
            std::ptr::null_mut(),
            &mut reg_type,
            buf.as_mut_ptr(),
            &mut size,
        )
    };
    if res2 != ERROR_SUCCESS_U32 {
        return None;
    }
    if reg_type != REG_SZ && reg_type != REG_EXPAND_SZ {
        return None;
    }

    let u16_slice: Vec<u16> = buf
        .as_chunks::<2>()
        .0
        .iter()
        .map(|c| u16::from_le_bytes([c[0], c[1]]))
        .collect();
    let raw = from_wide_slice(&u16_slice);
    if reg_type == REG_EXPAND_SZ {
        Some(expand_env_vars(&raw))
    } else {
        Some(raw)
    }
}

pub fn read_string(
    root: HKEY,
    subkey: &str,
    value_name: Option<&str>,
    sam: REG_SAM_FLAGS,
) -> Option<String> {
    let key = open_key(root, subkey, sam)?;
    read_sz(&key, value_name)
}

pub fn enum_subkeys(root: HKEY, subkey: &str, sam: REG_SAM_FLAGS) -> Vec<String> {
    let mut out = Vec::new();
    let Some(key) = open_key(root, subkey, sam) else {
        return out;
    };
    let mut index = 0u32;
    loop {
        let mut name_buf = [0u16; 260];
        let mut name_len = name_buf.len() as u32;
        let res = unsafe {
            RegEnumKeyExW(
                key.0,
                index,
                name_buf.as_mut_ptr(),
                &mut name_len,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                std::ptr::null_mut(),
            )
        };
        if res != ERROR_SUCCESS_U32 {
            break;
        }
        out.push(String::from_utf16_lossy(&name_buf[..name_len as usize]));
        index += 1;
    }
    out
}

fn delete_tree_if_exists(root: HKEY, subkey: &str) -> Result<(), String> {
    let wide = to_wide_null(subkey);
    let res = unsafe { RegDeleteTreeW(root, wide.as_ptr()) };
    if res == ERROR_SUCCESS_U32 || res == ERROR_FILE_NOT_FOUND {
        Ok(())
    } else {
        Err(format!(
            "Failed to delete registry key HKCU\\{subkey} (error {res})"
        ))
    }
}

fn delete_value_if_exists(root: HKEY, subkey: &str, value_name: &str) -> Result<(), String> {
    let Some(key) = open_key(root, subkey, KEY_WRITE) else {
        return Ok(());
    };
    let wide_name = to_wide_null(value_name);
    let res = unsafe { RegDeleteValueW(key.0, wide_name.as_ptr()) };
    if res == ERROR_SUCCESS_U32 || res == ERROR_FILE_NOT_FOUND {
        Ok(())
    } else {
        Err(format!(
            "Failed to delete registry value {value_name} (error {res})"
        ))
    }
}

pub fn notify_shell_associations_changed() {
    unsafe {
        SHChangeNotify(
            SHCNE_ASSOCCHANGED as i32,
            SHCNF_IDLIST,
            std::ptr::null(),
            std::ptr::null(),
        );
    }
}

fn clean_exe_str(exe_path: &Path) -> String {
    let s = exe_path.to_string_lossy().to_string();
    s.strip_prefix(r"\\?\").unwrap_or(&s).to_string()
}

pub fn register_app(exe_path: &Path) -> Result<(), String> {
    let exe = clean_exe_str(exe_path);
    let icon_val = format!("{exe},0");
    let open_cmd = format!("\"{exe}\"");
    let url_open_cmd = format!("\"{exe}\" \"%1\"");
    let reinstall_cmd = format!("\"{exe}\" --register");

    let base = format!("Software\\Clients\\StartMenuInternet\\{APP_KEY_NAME}");
    let k_base = create_key(HKEY_CURRENT_USER, &base)?;
    set_sz(&k_base, None, APP_DISPLAY_NAME)?;

    let k_cap = create_key(HKEY_CURRENT_USER, &format!("{base}\\Capabilities"))?;
    set_sz(&k_cap, Some("ApplicationName"), APP_DISPLAY_NAME)?;
    set_sz(&k_cap, Some("ApplicationDescription"), APP_DESCRIPTION)?;
    set_sz(&k_cap, Some("ApplicationIcon"), &icon_val)?;

    let k_start = create_key(
        HKEY_CURRENT_USER,
        &format!("{base}\\Capabilities\\Startmenu"),
    )?;
    set_sz(&k_start, Some("StartMenuInternet"), APP_KEY_NAME)?;

    let k_urls = create_key(
        HKEY_CURRENT_USER,
        &format!("{base}\\Capabilities\\URLAssociations"),
    )?;
    set_sz(&k_urls, Some("http"), PROG_ID)?;
    set_sz(&k_urls, Some("https"), PROG_ID)?;

    let k_files = create_key(
        HKEY_CURRENT_USER,
        &format!("{base}\\Capabilities\\FileAssociations"),
    )?;
    for ext in [".htm", ".html", ".shtml", ".xhtml", ".xht"] {
        set_sz(&k_files, Some(ext), PROG_ID)?;
    }

    let k_icon = create_key(HKEY_CURRENT_USER, &format!("{base}\\DefaultIcon"))?;
    set_sz(&k_icon, None, &icon_val)?;

    let k_info = create_key(HKEY_CURRENT_USER, &format!("{base}\\InstallInfo"))?;
    set_dword(&k_info, "IconsVisible", 1)?;
    set_sz(&k_info, Some("ReinstallCommand"), &reinstall_cmd)?;
    set_sz(&k_info, Some("ShowIconsCommand"), &format!("\"{exe}\""))?;
    set_sz(&k_info, Some("HideIconsCommand"), &format!("\"{exe}\""))?;

    let k_shell_cmd = create_key(HKEY_CURRENT_USER, &format!("{base}\\shell\\open\\command"))?;
    set_sz(&k_shell_cmd, None, &open_cmd)?;

    let k_reg = create_key(HKEY_CURRENT_USER, "Software\\RegisteredApplications")?;
    set_sz(&k_reg, Some(APP_KEY_NAME), &format!("{base}\\Capabilities"))?;

    let prog_base = format!("Software\\Classes\\{PROG_ID}");
    let k_prog = create_key(HKEY_CURRENT_USER, &prog_base)?;
    set_sz(&k_prog, None, "BrowserPick Link")?;
    set_sz(&k_prog, Some("URL Protocol"), "")?;
    set_sz(&k_prog, Some("AppUserModelId"), "BrowserPick.App")?;

    let k_prog_app = create_key(HKEY_CURRENT_USER, &format!("{prog_base}\\Application"))?;
    set_sz(&k_prog_app, Some("ApplicationName"), APP_DISPLAY_NAME)?;
    set_sz(&k_prog_app, Some("ApplicationDescription"), APP_DESCRIPTION)?;
    set_sz(&k_prog_app, Some("ApplicationIcon"), &icon_val)?;
    set_sz(&k_prog_app, Some("ApplicationCompany"), APP_DISPLAY_NAME)?;

    let k_prog_icon = create_key(HKEY_CURRENT_USER, &format!("{prog_base}\\DefaultIcon"))?;
    set_sz(&k_prog_icon, None, &icon_val)?;

    let k_prog_cmd = create_key(
        HKEY_CURRENT_USER,
        &format!("{prog_base}\\shell\\open\\command"),
    )?;
    set_sz(&k_prog_cmd, None, &url_open_cmd)?;

    notify_shell_associations_changed();
    Ok(())
}

pub fn unregister_app() -> Result<(), String> {
    delete_value_if_exists(
        HKEY_CURRENT_USER,
        "Software\\RegisteredApplications",
        APP_KEY_NAME,
    )?;
    delete_tree_if_exists(
        HKEY_CURRENT_USER,
        &format!("Software\\Clients\\StartMenuInternet\\{APP_KEY_NAME}"),
    )?;
    delete_tree_if_exists(HKEY_CURRENT_USER, &format!("Software\\Classes\\{PROG_ID}"))?;
    notify_shell_associations_changed();
    Ok(())
}

pub fn known_folder_path(folder_id: &GUID) -> Option<PathBuf> {
    unsafe {
        let mut pwstr = std::ptr::null_mut();
        if SHGetKnownFolderPath(folder_id, 0, std::ptr::null_mut(), &mut pwstr) != 0
            || pwstr.is_null()
        {
            return None;
        }
        let mut len = 0usize;
        while *pwstr.add(len) != 0 {
            len += 1;
        }
        let s = String::from_utf16_lossy(std::slice::from_raw_parts(pwstr, len));
        CoTaskMemFree(pwstr as *const _);
        Some(PathBuf::from(s))
    }
}

pub fn uninstall_app(exe_path: &Path, delete_config: bool) -> Result<(), String> {
    let uninstall_subkey =
        format!("Software\\Microsoft\\Windows\\CurrentVersion\\Uninstall\\{APP_KEY_NAME}");
    let recorded_install_dir = read_string(
        HKEY_CURRENT_USER,
        &uninstall_subkey,
        Some("InstallLocation"),
        KEY_READ,
    )
    .or_else(|| {
        read_string(
            HKEY_LOCAL_MACHINE,
            &uninstall_subkey,
            Some("InstallLocation"),
            KEY_READ,
        )
    });

    unregister_app()?;

    let _ = delete_tree_if_exists(HKEY_CURRENT_USER, &uninstall_subkey);
    let _ = delete_tree_if_exists(HKEY_LOCAL_MACHINE, &uninstall_subkey);

    for folder_id in [
        &FOLDERID_Programs,
        &FOLDERID_CommonPrograms,
        &FOLDERID_Desktop,
        &FOLDERID_PublicDesktop,
    ] {
        if let Some(dir) = known_folder_path(folder_id) {
            let lnk = dir.join("BrowserPick.lnk");
            if lnk.exists() {
                let _ = std::fs::remove_file(&lnk);
            }
        }
    }

    if delete_config {
        let cfg_path = crate::config::AppConfig::config_path();
        if cfg_path.exists() {
            let _ = std::fs::remove_file(&cfg_path);
        }
        if let Some(cfg_dir) = cfg_path.parent() {
            let _ = std::fs::remove_dir(cfg_dir);
        }
    }

    let exe_str = clean_exe_str(exe_path);
    let exe_lc = exe_str.to_ascii_lowercase();
    let in_recorded_dir = recorded_install_dir
        .as_deref()
        .map(|d| {
            exe_path
                .parent()
                .map(|p| {
                    p.to_string_lossy()
                        .eq_ignore_ascii_case(d.trim_end_matches('\\'))
                })
                .unwrap_or(false)
        })
        .unwrap_or(false);
    let looks_like_dev_build =
        exe_lc.contains("\\target\\release\\") || exe_lc.contains("\\target\\debug\\");

    if (in_recorded_dir || !looks_like_dev_build)
        && exe_path.exists()
        && let Some(parent) = exe_path.parent()
    {
        let cmd_exe = std::env::var_os("SystemRoot")
            .map(|r| PathBuf::from(r).join("System32\\cmd.exe"))
            .unwrap_or_else(|| PathBuf::from(r"C:\Windows\System32\cmd.exe"));
        let dir_str = clean_exe_str(parent);
        let raw_cmd = format!(
            "/C \"ping -n 3 127.0.0.1 >nul & del /f /q \"{exe_str}\" & rmdir \"{dir_str}\" 2>nul\""
        );
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        let _ = Command::new(cmd_exe)
            .raw_arg(&raw_cmd)
            .creation_flags(CREATE_NO_WINDOW)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn();
    }

    notify_shell_associations_changed();
    Ok(())
}

pub fn parse_exe_from_command(cmd: &str) -> Option<String> {
    let trimmed = cmd.trim();
    if trimmed.is_empty() {
        return None;
    }
    if let Some(rest) = trimmed.strip_prefix('"') {
        let end = rest.find('"')?;
        return Some(rest[..end].to_string());
    }
    if let Some(idx) = trimmed.to_ascii_lowercase().find(".exe") {
        return Some(trimmed[..idx + 4].to_string());
    }
    trimmed.split_whitespace().next().map(|s| s.to_string())
}

pub fn split_command_args(cmd: &str) -> Vec<String> {
    let mut args = Vec::new();
    let mut current = String::new();
    let mut in_quotes = false;

    for ch in cmd.chars() {
        match ch {
            '"' => in_quotes = !in_quotes,
            c if c.is_whitespace() && !in_quotes => {
                if !current.is_empty() {
                    args.push(std::mem::take(&mut current));
                }
            }
            c => current.push(c),
        }
    }
    if !current.is_empty() {
        args.push(current);
    }
    args
}

fn assoc_query_protocol(proto: &str, kind: ASSOCSTR) -> Option<String> {
    let w_proto = to_wide_null(proto);
    let mut len = 512u32;
    let mut buf = vec![0u16; len as usize];
    let hr = unsafe {
        AssocQueryStringW(
            ASSOCF_IS_PROTOCOL | ASSOCF_NOTRUNCATE,
            kind,
            w_proto.as_ptr(),
            std::ptr::null(),
            buf.as_mut_ptr(),
            &mut len,
        )
    };
    if hr == 0 && len > 0 {
        let s = from_wide_slice(&buf[..(len as usize).min(buf.len())]);
        let trimmed = s.trim();
        if !trimmed.is_empty() {
            return Some(trimmed.to_string());
        }
    }
    None
}

fn query_protocol_prog_id(proto: &str) -> Option<String> {
    // 1. Windows 11 24H2+ UserChoiceLatest (used by modern Default Apps / UCPD)
    let latest_prog = format!(
        "Software\\Microsoft\\Windows\\Shell\\Associations\\UrlAssociations\\{proto}\\UserChoiceLatest\\ProgId"
    );
    if let Some(id) = read_string(HKEY_CURRENT_USER, &latest_prog, Some("ProgId"), KEY_READ)
        .or_else(|| read_string(HKEY_CURRENT_USER, &latest_prog, None, KEY_READ))
        .filter(|s| !s.trim().is_empty())
    {
        return Some(id);
    }

    let latest_root = format!(
        "Software\\Microsoft\\Windows\\Shell\\Associations\\UrlAssociations\\{proto}\\UserChoiceLatest"
    );
    if let Some(id) = read_string(HKEY_CURRENT_USER, &latest_root, Some("ProgId"), KEY_READ)
        .filter(|s| !s.trim().is_empty())
    {
        return Some(id);
    }

    // 2. Authoritative Shell association resolution (handles UserChoiceLatest & merged views)
    if let Some(id) = assoc_query_protocol(proto, ASSOCSTR_PROGID) {
        return Some(id);
    }

    // 3. Legacy UserChoice fallback
    let legacy = format!(
        "Software\\Microsoft\\Windows\\Shell\\Associations\\UrlAssociations\\{proto}\\UserChoice"
    );
    read_string(HKEY_CURRENT_USER, &legacy, Some("ProgId"), KEY_READ)
        .filter(|s| !s.trim().is_empty())
}

pub fn get_registration_status(current_exe: &Path) -> RegistrationStatus {
    let reg_cap = read_string(
        HKEY_CURRENT_USER,
        "Software\\RegisteredApplications",
        Some(APP_KEY_NAME),
        KEY_READ,
    );
    let cmd = read_string(
        HKEY_CURRENT_USER,
        &format!("Software\\Classes\\{PROG_ID}\\shell\\open\\command"),
        None,
        KEY_READ,
    );
    let registered_exe = cmd.as_deref().and_then(parse_exe_from_command);
    let is_registered = reg_cap.is_some() && registered_exe.is_some();

    let current_clean = clean_exe_str(current_exe).to_ascii_lowercase();
    let registered_exe_matches = registered_exe
        .as_ref()
        .map(|p| {
            let p_norm = p.strip_prefix(r"\\?\").unwrap_or(p).to_ascii_lowercase();
            p_norm == current_clean
        })
        .unwrap_or(false);

    let http_prog_id = query_protocol_prog_id("http");
    let https_prog_id = query_protocol_prog_id("https");

    let reg_exe_clean = registered_exe
        .as_deref()
        .map(|r| r.strip_prefix(r"\\?\").unwrap_or(r).to_ascii_lowercase());
    let matches_exe = |proto: &str| -> bool {
        assoc_query_protocol(proto, ASSOCSTR_EXECUTABLE).is_some_and(|exe| {
            let exe_lc = exe
                .strip_prefix(r"\\?\")
                .unwrap_or(&exe)
                .to_ascii_lowercase();
            exe_lc == current_clean || reg_exe_clean.as_deref() == Some(exe_lc.as_str())
        })
    };

    let is_default_http = http_prog_id.as_deref() == Some(PROG_ID) || matches_exe("http");
    let is_default_https = https_prog_id.as_deref() == Some(PROG_ID) || matches_exe("https");

    RegistrationStatus {
        is_registered,
        registered_exe_matches,
        registered_exe_path: registered_exe,
        http_prog_id,
        https_prog_id,
        is_default_http,
        is_default_https,
    }
}

pub fn open_default_apps_settings() {
    let deep = to_wide_null(&format!(
        "ms-settings:defaultapps?registeredAppUser={APP_KEY_NAME}"
    ));
    let verb = to_wide_null("open");
    let res = unsafe {
        ShellExecuteW(
            std::ptr::null_mut(),
            verb.as_ptr(),
            deep.as_ptr(),
            std::ptr::null(),
            std::ptr::null(),
            SW_SHOWNORMAL,
        )
    };
    if res as isize <= 32 {
        let fallback = to_wide_null("ms-settings:defaultapps");
        unsafe {
            ShellExecuteW(
                std::ptr::null_mut(),
                verb.as_ptr(),
                fallback.as_ptr(),
                std::ptr::null(),
                std::ptr::null(),
                SW_SHOWNORMAL,
            );
        }
    }
}

pub fn registry_views() -> [(HKEY, REG_SAM_FLAGS); 3] {
    [
        (HKEY_CURRENT_USER, KEY_READ),
        (HKEY_LOCAL_MACHINE, KEY_READ | KEY_WOW64_64KEY),
        (HKEY_LOCAL_MACHINE, KEY_READ | KEY_WOW64_32KEY),
    ]
}

pub fn classes_views() -> [(HKEY, REG_SAM_FLAGS); 2] {
    [
        (HKEY_CURRENT_USER, KEY_READ),
        (HKEY_LOCAL_MACHINE, KEY_READ | KEY_WOW64_64KEY),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_quoted_and_unquoted_commands() {
        assert_eq!(
            parse_exe_from_command(
                r#""C:\Program Files\Google\Chrome\Application\chrome.exe" --single-argument %1"#
            ),
            Some(r"C:\Program Files\Google\Chrome\Application\chrome.exe".to_string())
        );
        assert_eq!(
            parse_exe_from_command(r"C:\Program Files\Internet Explorer\iexplore.exe"),
            Some(r"C:\Program Files\Internet Explorer\iexplore.exe".to_string())
        );
        assert_eq!(parse_exe_from_command("   "), None);
    }

    #[test]
    fn splits_shell_command_templates() {
        assert_eq!(
            split_command_args(
                r#""C:\Program Files\Google\Chrome\Application\chrome.exe" --single-argument %1"#
            ),
            vec![
                r"C:\Program Files\Google\Chrome\Application\chrome.exe",
                "--single-argument",
                "%1"
            ]
        );
        assert_eq!(
            split_command_args(
                r#""C:\Program Files\Mozilla Firefox\firefox.exe" -osint -url "%1""#
            ),
            vec![
                r"C:\Program Files\Mozilla Firefox\firefox.exe",
                "-osint",
                "-url",
                "%1"
            ]
        );
    }

    #[test]
    fn registration_status_flags_consistent() {
        let exe = Path::new(r"C:\Tools\browserpick.exe");
        let _status = get_registration_status(exe);
        assert!(query_protocol_prog_id("https").is_some());
    }
}
