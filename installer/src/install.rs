use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use windows::Win32::Foundation::HWND;
use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, CoCreateInstance, CoTaskMemFree};
use windows::Win32::UI::Shell::{
    FOS_FORCEFILESYSTEM, FOS_PATHMUSTEXIST, FOS_PICKFOLDERS, FileOpenDialog, IFileOpenDialog,
    IShellItem, SIGDN_FILESYSPATH,
};
use windows_core::{BOOL, GUID, HRESULT, Interface, PCWSTR, PWSTR, w};

const CLSID_SHELL_LINK: GUID = GUID::from_u128(0x00021401_0000_0000_c000_000000000046);

windows_core::imp::define_interface!(
    IShellLinkW,
    IShellLinkW_Vtbl,
    0x000214f9_0000_0000_c000_000000000046
);
windows_core::imp::interface_hierarchy!(IShellLinkW, windows_core::IUnknown);

#[repr(C)]
pub struct IShellLinkW_Vtbl {
    base__: windows_core::IUnknown_Vtbl,
    get_path: usize,
    get_id_list: usize,
    set_id_list: usize,
    get_description: usize,
    set_description: unsafe extern "system" fn(*mut core::ffi::c_void, PCWSTR) -> HRESULT,
    get_working_directory: usize,
    set_working_directory: unsafe extern "system" fn(*mut core::ffi::c_void, PCWSTR) -> HRESULT,
    get_arguments: usize,
    set_arguments: usize,
    get_hotkey: usize,
    set_hotkey: usize,
    get_show_cmd: usize,
    set_show_cmd: usize,
    get_icon_location: usize,
    set_icon_location: unsafe extern "system" fn(*mut core::ffi::c_void, PCWSTR, i32) -> HRESULT,
    set_relative_path: usize,
    resolve: usize,
    set_path: unsafe extern "system" fn(*mut core::ffi::c_void, PCWSTR) -> HRESULT,
}

impl IShellLinkW {
    unsafe fn set_description(&self, val: PCWSTR) -> windows_core::Result<()> {
        unsafe { (Interface::vtable(self).set_description)(Interface::as_raw(self), val).ok() }
    }
    unsafe fn set_working_directory(&self, val: PCWSTR) -> windows_core::Result<()> {
        unsafe {
            (Interface::vtable(self).set_working_directory)(Interface::as_raw(self), val).ok()
        }
    }
    unsafe fn set_icon_location(&self, val: PCWSTR, idx: i32) -> windows_core::Result<()> {
        unsafe {
            (Interface::vtable(self).set_icon_location)(Interface::as_raw(self), val, idx).ok()
        }
    }
    unsafe fn set_path(&self, val: PCWSTR) -> windows_core::Result<()> {
        unsafe { (Interface::vtable(self).set_path)(Interface::as_raw(self), val).ok() }
    }
}

windows_core::imp::define_interface!(
    IPersistFile,
    IPersistFile_Vtbl,
    0x0000010b_0000_0000_c000_000000000046
);
windows_core::imp::interface_hierarchy!(IPersistFile, windows_core::IUnknown);

#[repr(C)]
pub struct IPersistFile_Vtbl {
    base__: windows_core::IUnknown_Vtbl,
    get_class_id: usize,
    is_dirty: usize,
    load: usize,
    save: unsafe extern "system" fn(*mut core::ffi::c_void, PCWSTR, BOOL) -> HRESULT,
    save_completed: usize,
    get_cur_file: usize,
}

impl IPersistFile {
    unsafe fn save(&self, path: PCWSTR, remember: bool) -> windows_core::Result<()> {
        unsafe {
            (Interface::vtable(self).save)(Interface::as_raw(self), path, BOOL::from(remember)).ok()
        }
    }
}

unsafe fn sh_create_item_from_parsing_name(path: PCWSTR) -> windows_core::Result<IShellItem> {
    windows_core::link!("shell32.dll" "system" fn SHCreateItemFromParsingName(
        pszpath: PCWSTR,
        pbc: *mut core::ffi::c_void,
        riid: *const GUID,
        ppv: *mut *mut core::ffi::c_void
    ) -> HRESULT);
    let mut out = core::ptr::null_mut();
    unsafe {
        SHCreateItemFromParsingName(path, core::ptr::null_mut(), &IShellItem::IID, &mut out)
            .ok()?;
        Ok(Interface::from_raw(out))
    }
}
use windows_sys::Win32::System::Com::CoTaskMemFree as SysCoTaskMemFree;
use windows_sys::Win32::System::Registry::{
    HKEY, HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE, KEY_READ, KEY_WRITE, REG_DWORD,
    REG_OPTION_NON_VOLATILE, REG_SZ, RegCloseKey, RegCreateKeyExW, RegOpenKeyExW, RegQueryValueExW,
    RegSetValueExW,
};
use windows_sys::Win32::UI::Shell::{
    FOLDERID_Desktop, FOLDERID_ProgramFiles, FOLDERID_Programs, SHGetKnownFolderPath, ShellExecuteW,
};
use windows_sys::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;
use windows_sys::core::GUID as SysGUID;

pub const PAYLOAD_EXE: &[u8] = include_bytes!("../../target/release/browserpick.exe");
pub const APP_VERSION: &str = "0.1.2";
pub const UNINSTALL_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Uninstall\BrowserPick";
const ERROR_SUCCESS_U32: u32 = 0;

#[derive(Debug, Clone)]
pub struct InstallOptions {
    pub install_dir: PathBuf,
    pub start_menu_shortcut: bool,
    pub desktop_shortcut: bool,
    pub register_default_app: bool,
    pub open_default_apps: bool,
    pub launch_after: bool,
}

impl Default for InstallOptions {
    fn default() -> Self {
        Self {
            install_dir: detect_existing_install_dir().unwrap_or_else(default_user_install_dir),
            start_menu_shortcut: true,
            desktop_shortcut: false,
            register_default_app: true,
            open_default_apps: true,
            launch_after: false,
        }
    }
}

#[derive(Debug, Clone)]
pub struct InstallReport {
    pub installed_exe: PathBuf,
    pub start_menu_lnk: Option<PathBuf>,
    pub desktop_lnk: Option<PathBuf>,
    pub registered: bool,
}

fn to_wide_null(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

pub fn known_folder(folder_id: &SysGUID) -> Option<PathBuf> {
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
        SysCoTaskMemFree(pwstr as *const _);
        Some(PathBuf::from(s))
    }
}

pub fn default_user_install_dir() -> PathBuf {
    if let Some(local) = std::env::var_os("LOCALAPPDATA") {
        PathBuf::from(local).join("Programs").join("BrowserPick")
    } else {
        PathBuf::from(r"C:\BrowserPick")
    }
}

pub fn program_files_install_dir() -> PathBuf {
    known_folder(&FOLDERID_ProgramFiles)
        .or_else(|| std::env::var_os("ProgramFiles").map(PathBuf::from))
        .unwrap_or_else(|| PathBuf::from(r"C:\Program Files"))
        .join("BrowserPick")
}

fn read_reg_sz(root: HKEY, subkey: &str, name: &str) -> Option<String> {
    let w_sub = to_wide_null(subkey);
    let mut hkey: HKEY = std::ptr::null_mut();
    if unsafe { RegOpenKeyExW(root, w_sub.as_ptr(), 0, KEY_READ, &mut hkey) } != ERROR_SUCCESS_U32 {
        return None;
    }
    let w_name = to_wide_null(name);
    let mut ty = 0u32;
    let mut sz = 0u32;
    let ok = unsafe {
        RegQueryValueExW(
            hkey,
            w_name.as_ptr(),
            std::ptr::null_mut(),
            &mut ty,
            std::ptr::null_mut(),
            &mut sz,
        )
    };
    if ok != ERROR_SUCCESS_U32 || sz == 0 || ty != REG_SZ {
        unsafe {
            RegCloseKey(hkey);
        }
        return None;
    }
    let mut buf = vec![0u8; sz as usize];
    let ok2 = unsafe {
        RegQueryValueExW(
            hkey,
            w_name.as_ptr(),
            std::ptr::null_mut(),
            &mut ty,
            buf.as_mut_ptr(),
            &mut sz,
        )
    };
    unsafe {
        RegCloseKey(hkey);
    }
    if ok2 != ERROR_SUCCESS_U32 {
        return None;
    }
    let u16s: Vec<u16> = buf
        .as_chunks::<2>()
        .0
        .iter()
        .map(|c| u16::from_le_bytes([c[0], c[1]]))
        .collect();
    let end = u16s.iter().position(|&c| c == 0).unwrap_or(u16s.len());
    let s = String::from_utf16_lossy(&u16s[..end]).trim().to_string();
    if s.is_empty() { None } else { Some(s) }
}

pub fn detect_existing_install_dir() -> Option<PathBuf> {
    read_reg_sz(HKEY_CURRENT_USER, UNINSTALL_KEY, "InstallLocation")
        .or_else(|| read_reg_sz(HKEY_LOCAL_MACHINE, UNINSTALL_KEY, "InstallLocation"))
        .map(PathBuf::from)
}

pub fn dir_needs_elevation(dir: &Path) -> bool {
    let mut probe = dir.to_path_buf();
    while !probe.exists() {
        if let Some(parent) = probe.parent() {
            probe = parent.to_path_buf();
        } else {
            return true;
        }
    }
    let test_file = probe.join(".browserpick_write_probe.tmp");
    match fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&test_file)
    {
        Ok(_) => {
            let _ = fs::remove_file(&test_file);
            false
        }
        Err(e) if e.kind() == std::io::ErrorKind::PermissionDenied => true,
        Err(_) => false,
    }
}

pub fn normalize_picked_folder(selected: &Path) -> PathBuf {
    let ends_with_name = selected
        .file_name()
        .map(|n| n.to_string_lossy().eq_ignore_ascii_case("BrowserPick"))
        .unwrap_or(false);
    if ends_with_name {
        return selected.to_path_buf();
    }
    let is_empty = fs::read_dir(selected)
        .map(|mut it| it.next().is_none())
        .unwrap_or(false);
    if is_empty {
        selected.to_path_buf()
    } else {
        selected.join("BrowserPick")
    }
}

pub fn pick_install_folder(owner: HWND, current_dir: &Path) -> Option<PathBuf> {
    unsafe {
        let dialog: IFileOpenDialog =
            CoCreateInstance(&FileOpenDialog, None, CLSCTX_INPROC_SERVER).ok()?;
        let opts = dialog.GetOptions().ok()?;
        dialog
            .SetOptions(opts | FOS_PICKFOLDERS | FOS_FORCEFILESYSTEM | FOS_PATHMUSTEXIST)
            .ok()?;
        let _ = dialog.SetTitle(w!("Select BrowserPick Install Folder"));

        let mut init = current_dir.to_path_buf();
        while !init.exists() {
            if let Some(p) = init.parent() {
                init = p.to_path_buf();
            } else {
                break;
            }
        }
        if init.exists() {
            let w_init = to_wide_null(&init.to_string_lossy());
            if let Ok(item) = sh_create_item_from_parsing_name(PCWSTR(w_init.as_ptr())) {
                let _ = dialog.SetFolder(&item);
            }
        }

        dialog.Show(Some(owner)).ok()?;
        let result = dialog.GetResult().ok()?;
        let path_pwstr: PWSTR = result.GetDisplayName(SIGDN_FILESYSPATH).ok()?;
        let path_str = path_pwstr.to_string().ok();
        CoTaskMemFree(Some(path_pwstr.as_ptr() as *const _));
        path_str.map(|s| normalize_picked_folder(Path::new(&s)))
    }
}

pub fn relaunch_elevated(opts: &InstallOptions) -> Result<(), String> {
    let self_exe = std::env::current_exe().map_err(|e| format!("Cannot find setup path: {e}"))?;
    let mut args = format!(
        "--auto-install --dir \"{}\"",
        opts.install_dir.to_string_lossy().replace('"', "")
    );
    if !opts.start_menu_shortcut {
        args.push_str(" --no-start-menu");
    }
    if opts.desktop_shortcut {
        args.push_str(" --desktop-shortcut");
    }
    if !opts.register_default_app {
        args.push_str(" --no-register");
    }
    if !opts.open_default_apps {
        args.push_str(" --no-open-default-apps");
    }
    if opts.launch_after {
        args.push_str(" --launch");
    }

    let w_verb = to_wide_null("runas");
    let w_exe = to_wide_null(&self_exe.to_string_lossy());
    let w_args = to_wide_null(&args);
    let res = unsafe {
        ShellExecuteW(
            std::ptr::null_mut(),
            w_verb.as_ptr(),
            w_exe.as_ptr(),
            w_args.as_ptr(),
            std::ptr::null(),
            SW_SHOWNORMAL,
        )
    };
    if res as isize <= 32 {
        Err("Administrator elevation was cancelled or denied.".to_string())
    } else {
        Ok(())
    }
}

fn create_shortcut(
    lnk_path: &Path,
    target_exe: &Path,
    work_dir: &Path,
    description: &str,
) -> Result<(), String> {
    if let Some(parent) = lnk_path.parent() {
        fs::create_dir_all(parent).map_err(|e| format!("Failed to create shortcut folder: {e}"))?;
    }
    unsafe {
        let link: IShellLinkW = CoCreateInstance(&CLSID_SHELL_LINK, None, CLSCTX_INPROC_SERVER)
            .map_err(|e| format!("IShellLinkW failed: {e}"))?;
        let w_target = to_wide_null(&target_exe.to_string_lossy());
        let w_dir = to_wide_null(&work_dir.to_string_lossy());
        let w_desc = to_wide_null(description);
        link.set_path(PCWSTR(w_target.as_ptr()))
            .map_err(|e| format!("SetPath failed: {e}"))?;
        link.set_working_directory(PCWSTR(w_dir.as_ptr()))
            .map_err(|e| format!("SetWorkingDirectory failed: {e}"))?;
        link.set_description(PCWSTR(w_desc.as_ptr()))
            .map_err(|e| format!("SetDescription failed: {e}"))?;
        link.set_icon_location(PCWSTR(w_target.as_ptr()), 0)
            .map_err(|e| format!("SetIconLocation failed: {e}"))?;

        let persist: IPersistFile = link
            .cast()
            .map_err(|e| format!("IPersistFile cast failed: {e}"))?;
        let w_lnk = to_wide_null(&lnk_path.to_string_lossy());
        persist
            .save(PCWSTR(w_lnk.as_ptr()), true)
            .map_err(|e| format!("Shortcut save failed: {e}"))?;
    }
    Ok(())
}

fn set_reg_sz(key: HKEY, name: &str, val: &str) -> Result<(), String> {
    let w_name = to_wide_null(name);
    let w_val = to_wide_null(val);
    let res = unsafe {
        RegSetValueExW(
            key,
            w_name.as_ptr(),
            0,
            REG_SZ,
            w_val.as_ptr() as *const u8,
            (w_val.len() * 2) as u32,
        )
    };
    if res == ERROR_SUCCESS_U32 {
        Ok(())
    } else {
        Err(format!("Failed writing registry value {name} (err {res})"))
    }
}

fn set_reg_dword(key: HKEY, name: &str, val: u32) -> Result<(), String> {
    let w_name = to_wide_null(name);
    let bytes = val.to_le_bytes();
    let res = unsafe {
        RegSetValueExW(
            key,
            w_name.as_ptr(),
            0,
            REG_DWORD,
            bytes.as_ptr(),
            bytes.len() as u32,
        )
    };
    if res == ERROR_SUCCESS_U32 {
        Ok(())
    } else {
        Err(format!("Failed writing registry dword {name} (err {res})"))
    }
}

fn write_uninstall_entry(install_dir: &Path, exe_path: &Path, size_kb: u32) -> Result<(), String> {
    let w_sub = to_wide_null(UNINSTALL_KEY);
    let dir_lc = install_dir.to_string_lossy().to_ascii_lowercase();
    let use_hklm = dir_lc.contains("\\program files");
    let primary_root = if use_hklm {
        HKEY_LOCAL_MACHINE
    } else {
        HKEY_CURRENT_USER
    };

    let mut hkey: HKEY = std::ptr::null_mut();
    let res = unsafe {
        RegCreateKeyExW(
            primary_root,
            w_sub.as_ptr(),
            0,
            std::ptr::null(),
            REG_OPTION_NON_VOLATILE,
            KEY_WRITE | KEY_READ,
            std::ptr::null(),
            &mut hkey,
            std::ptr::null_mut(),
        )
    };
    if res != ERROR_SUCCESS_U32 {
        return Err(format!(
            "Failed to create Uninstall registry entry (error {res})"
        ));
    }

    let exe_str = exe_path.to_string_lossy().to_string();
    let dir_str = install_dir.to_string_lossy().to_string();
    let out = (|| {
        set_reg_sz(hkey, "DisplayName", "BrowserPick")?;
        set_reg_sz(hkey, "DisplayVersion", APP_VERSION)?;
        set_reg_sz(hkey, "Publisher", "jaideep (@jaixmario)")?;
        set_reg_sz(
            hkey,
            "URLInfoAbout",
            "https://github.com/jaixmario/browserpick",
        )?;
        set_reg_sz(
            hkey,
            "HelpLink",
            "https://github.com/jaixmario/browserpick/issues",
        )?;
        set_reg_sz(hkey, "DisplayIcon", &format!("{exe_str},0"))?;
        set_reg_sz(hkey, "InstallLocation", &dir_str)?;
        set_reg_sz(
            hkey,
            "UninstallString",
            &format!("\"{exe_str}\" --uninstall"),
        )?;
        set_reg_sz(
            hkey,
            "QuietUninstallString",
            &format!("\"{exe_str}\" --uninstall --silent"),
        )?;
        set_reg_dword(hkey, "NoModify", 1)?;
        set_reg_dword(hkey, "NoRepair", 1)?;
        set_reg_dword(hkey, "EstimatedSize", size_kb)?;
        Ok(())
    })();

    unsafe {
        RegCloseKey(hkey);
    }
    out
}

pub fn perform_install(opts: &InstallOptions) -> Result<InstallReport, String> {
    if opts.install_dir.as_os_str().is_empty() {
        return Err("Install folder path cannot be empty.".to_string());
    }

    fs::create_dir_all(&opts.install_dir).map_err(|e| {
        format!(
            "Cannot create install folder {}: {e}",
            opts.install_dir.display()
        )
    })?;

    let target_exe = opts.install_dir.join("browserpick.exe");
    let tmp_exe = opts.install_dir.join("browserpick.exe.tmp");

    fs::write(&tmp_exe, PAYLOAD_EXE).map_err(|e| {
        format!(
            "Failed writing binary to {}: {e}",
            opts.install_dir.display()
        )
    })?;
    if target_exe.exists()
        && let Err(e) = fs::remove_file(&target_exe)
    {
        let _ = fs::remove_file(&tmp_exe);
        return Err(format!(
            "Cannot replace existing browserpick.exe (close BrowserPick first): {e}"
        ));
    }
    fs::rename(&tmp_exe, &target_exe)
        .map_err(|e| format!("Failed finalizing browserpick.exe: {e}"))?;

    let mut start_menu_lnk = None;
    if opts.start_menu_shortcut
        && let Some(programs) = known_folder(&FOLDERID_Programs)
    {
        let lnk = programs.join("BrowserPick.lnk");
        create_shortcut(
            &lnk,
            &target_exe,
            &opts.install_dir,
            "BrowserPick - Native Browser Selector",
        )?;
        start_menu_lnk = Some(lnk);
    }

    let mut desktop_lnk = None;
    if opts.desktop_shortcut
        && let Some(desktop) = known_folder(&FOLDERID_Desktop)
    {
        let lnk = desktop.join("BrowserPick.lnk");
        create_shortcut(
            &lnk,
            &target_exe,
            &opts.install_dir,
            "BrowserPick - Native Browser Selector",
        )?;
        desktop_lnk = Some(lnk);
    }

    let size_kb = ((PAYLOAD_EXE.len() as u64) / 1024).max(1) as u32;
    write_uninstall_entry(&opts.install_dir, &target_exe, size_kb)?;

    let mut registered = false;
    if opts.register_default_app {
        let status = Command::new(&target_exe)
            .arg("--register")
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .map_err(|e| format!("Failed running registration: {e}"))?;
        if !status.success() {
            return Err("Installed files, but browserpick.exe --register failed.".to_string());
        }
        registered = true;
    }

    Ok(InstallReport {
        installed_exe: target_exe,
        start_menu_lnk,
        desktop_lnk,
        registered,
    })
}

pub fn run_post_install_actions(opts: &InstallOptions, report: &InstallReport) {
    if opts.open_default_apps && report.registered {
        let _ = Command::new(&report.installed_exe)
            .arg("--default-settings")
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn();
    }
    if opts.launch_after {
        let _ = Command::new(&report.installed_exe)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalizes_picked_folder_cleanly() {
        assert_eq!(
            normalize_picked_folder(Path::new(r"C:\Apps\BrowserPick")),
            PathBuf::from(r"C:\Apps\BrowserPick")
        );
        assert_eq!(
            normalize_picked_folder(Path::new(r"C:\Windows")),
            PathBuf::from(r"C:\Windows\BrowserPick")
        );
    }

    #[test]
    fn embedded_payload_is_valid_pe_executable() {
        assert!(PAYLOAD_EXE.len() > 100_000);
        assert_eq!(&PAYLOAD_EXE[0..2], b"MZ");
    }
}
