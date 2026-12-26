#![windows_subsystem = "windows"]

mod browsers;
mod config;
mod picker_ui;
mod registry;
mod settings_ui;
mod winui_app;

use crate::browsers::{discover_browsers, find_browser_by_id, launch_browser};
use crate::config::{AppConfig, extract_host, normalize_target};
use crate::picker_ui::show_picker_window;
use crate::registry::{
    get_registration_status, open_default_apps_settings, register_app, uninstall_app,
    unregister_app,
};
use crate::settings_ui::show_settings_window;
use crate::winui_app::{init_winui3, run_winui_application};
use std::path::PathBuf;
use windows_sys::Win32::System::Console::{ATTACH_PARENT_PROCESS, AttachConsole};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{GetAsyncKeyState, VK_SHIFT};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    IDYES, MB_ICONERROR, MB_ICONINFORMATION, MB_ICONQUESTION, MB_OK, MB_YESNO, MessageBoxW,
};

fn attach_parent_console_if_present() {
    unsafe {
        AttachConsole(ATTACH_PARENT_PROCESS);
    }
}

fn show_dialog(title: &str, msg: &str, flags: u32) -> i32 {
    let w_title: Vec<u16> = title.encode_utf16().chain(std::iter::once(0)).collect();
    let w_msg: Vec<u16> = msg.encode_utf16().chain(std::iter::once(0)).collect();
    unsafe {
        MessageBoxW(
            std::ptr::null_mut(),
            w_msg.as_ptr(),
            w_title.as_ptr(),
            flags,
        )
    }
}

fn show_error_dialog(title: &str, msg: &str) {
    let _ = show_dialog(title, msg, MB_OK | MB_ICONERROR);
}

fn print_usage() {
    println!(
        "BrowserPick - Native Windows WinUI 3 Browser Selector Middleware\n\n\
         Usage:\n  \
           browserpick.exe <url-or-html-file>   Ask which browser should open the link\n  \
           browserpick.exe                      Open Setup & Settings UI\n  \
           browserpick.exe --picker <url>       Force picker UI (ignore domain rules)\n  \
           browserpick.exe --register           Register BrowserPick in HKCU for Default Apps\n  \
           browserpick.exe --unregister         Remove BrowserPick registry entries\n  \
           browserpick.exe --uninstall          Uninstall BrowserPick, shortcuts & registry entries\n  \
           browserpick.exe --default-settings   Register and open Windows Default Apps\n  \
           browserpick.exe --status             Print registration & default browser status\n  \
           browserpick.exe --list               List discovered browsers and profiles\n  \
           browserpick.exe --help               Show this help"
    );
}

fn current_exe_clean() -> PathBuf {
    let p = std::env::current_exe().unwrap_or_else(|_| PathBuf::from("browserpick.exe"));
    let s = p.to_string_lossy().to_string();
    PathBuf::from(s.strip_prefix(r"\\?\").unwrap_or(&s))
}

fn run_app() -> Result<(), String> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let exe_path = current_exe_clean();

    if let Some(first) = args.first() {
        match first.as_str() {
            "--help" | "-h" | "/?" => {
                attach_parent_console_if_present();
                print_usage();
                return Ok(());
            }
            "--register" => {
                attach_parent_console_if_present();
                register_app(&exe_path)?;
                println!("Registered BrowserPick at {}", exe_path.display());
                return Ok(());
            }
            "--unregister" => {
                attach_parent_console_if_present();
                unregister_app()?;
                println!("Unregistered BrowserPick from Windows registry.");
                return Ok(());
            }
            "--uninstall" => {
                let silent = args.iter().any(|a| a == "--silent");
                let purge = args.iter().any(|a| a == "--purge");
                if silent {
                    attach_parent_console_if_present();
                    uninstall_app(&exe_path, purge)?;
                    println!("BrowserPick uninstalled.");
                    return Ok(());
                }
                let prompt = format!(
                    "Uninstall BrowserPick from:\n{}\n\nThis removes shortcuts, Windows Default Apps registration, and the Installed Apps entry.",
                    exe_path.parent().unwrap_or(&exe_path).display()
                );
                if show_dialog("Uninstall BrowserPick", &prompt, MB_YESNO | MB_ICONQUESTION)
                    == IDYES
                {
                    let remove_cfg = show_dialog(
                        "Remove Settings?",
                        "Also delete saved BrowserPick preferences and domain rules?",
                        MB_YESNO | MB_ICONQUESTION,
                    ) == IDYES;
                    uninstall_app(&exe_path, remove_cfg)?;
                    let _ = show_dialog(
                        "BrowserPick Uninstalled",
                        "BrowserPick has been removed from your system.",
                        MB_OK | MB_ICONINFORMATION,
                    );
                }
                return Ok(());
            }
            "--default-settings" => {
                register_app(&exe_path)?;
                open_default_apps_settings();
                return Ok(());
            }
            "--status" => {
                attach_parent_console_if_present();
                let st = get_registration_status(&exe_path);
                println!("Binary path: {}", exe_path.display());
                println!("Registered: {}", st.is_registered);
                println!("Registered path matches: {}", st.registered_exe_matches);
                if let Some(p) = st.registered_exe_path {
                    println!("Registered path: {p}");
                }
                println!(
                    "HTTP ProgId: {} (default={})",
                    st.http_prog_id.as_deref().unwrap_or("<none>"),
                    st.is_default_http
                );
                println!(
                    "HTTPS ProgId: {} (default={})",
                    st.https_prog_id.as_deref().unwrap_or("<none>"),
                    st.is_default_https
                );
                return Ok(());
            }
            "--list" => {
                attach_parent_console_if_present();
                let cfg = AppConfig::load();
                let list = discover_browsers(&cfg, true);
                for (i, b) in list.iter().enumerate() {
                    let hidden = if cfg.is_browser_hidden(&b.id) {
                        " [hidden]"
                    } else {
                        ""
                    };
                    println!(
                        "{}. {}{} -> {} ({})",
                        i + 1,
                        b.display_label(),
                        hidden,
                        b.exe_path.display(),
                        b.source
                    );
                }
                return Ok(());
            }
            "--picker" => {
                let raw = args
                    .get(1)
                    .map(String::as_str)
                    .unwrap_or("https://github.com/jaixmario/browserpick");
                let target = normalize_target(raw)
                    .ok_or_else(|| format!("Invalid link or file argument: {raw}"))?;
                return open_picker_flow(target, true, exe_path);
            }
            _ => {
                if let Some(target) = normalize_target(first) {
                    return open_picker_flow(target, false, exe_path);
                }
                if first.starts_with('-') {
                    attach_parent_console_if_present();
                    eprintln!("Unknown option: {first}");
                    print_usage();
                    return Ok(());
                }
                return Err(format!("Unsupported URL or missing file: {first}"));
            }
        }
    }

    let _rt = init_winui3()?;
    let cfg = AppConfig::load();
    run_winui_application(cfg.theme, move || show_settings_window(exe_path))
}

fn open_picker_flow(
    target_url: String,
    bypass_rules: bool,
    exe_path: PathBuf,
) -> Result<(), String> {
    let config = AppConfig::load();
    let browsers = discover_browsers(&config, false);

    let shift_held = unsafe { (GetAsyncKeyState(VK_SHIFT as i32) as u16 & 0x8000) != 0 };

    if !bypass_rules
        && !shift_held
        && let Some(host) = extract_host(&target_url)
        && let Some((_pat, rule)) = config.match_domain_rule(&host)
        && let Some(browser) = find_browser_by_id(&browsers, &rule.browser_id)
        && launch_browser(browser, &target_url, rule.private_mode).is_ok()
    {
        return Ok(());
    }

    let _rt = init_winui3()?;
    let theme = config.theme;
    run_winui_application(theme, move || {
        show_picker_window(target_url, browsers, config, exe_path, show_settings_window)
    })
}

fn main() {
    if let Err(err) = run_app() {
        attach_parent_console_if_present();
        eprintln!("Error: {err}");
        show_error_dialog("BrowserPick Error", &err);
        std::process::exit(1);
    }
}
