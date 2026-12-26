use crate::config::ThemeMode;
use slim_detours_sys::SlimDetoursInlineHook;
use std::cell::UnsafeCell;
use std::path::Path;
use std::sync::{Arc, Mutex, Once};
use windows::Foundation::Uri;
use windows::UI::Xaml::Interop::TypeName;
use windows::Win32::Foundation::{E_NOTIMPL, E_POINTER, ERROR_FILE_NOT_FOUND, HWND, S_OK};
use windows::Win32::System::Com::CoTaskMemAlloc;
use windows::Win32::System::LibraryLoader::{GetProcAddress, LoadLibraryW};
use windows::Win32::System::WinRT::{IBufferByteAccess, RO_INIT_SINGLETHREADED, RoInitialize};
use windows_core::{
    Array, Error, HRESULT, HSTRING, Interface, PCWSTR, PWSTR, Ref, Result, h, implement, s, w,
};
use windows_sys::Win32::Foundation::{HANDLE, POINT, RECT};
use windows_sys::Win32::Graphics::Gdi::{
    BI_RGB, BITMAPINFO, BITMAPINFOHEADER, CreateCompatibleDC, DIB_RGB_COLORS, DeleteDC,
    DeleteObject, GetDIBits, GetMonitorInfoW, MONITOR_DEFAULTTONEAREST, MONITORINFO,
    MonitorFromPoint, SelectObject,
};
use windows_sys::Win32::Storage::FileSystem::FILE_ATTRIBUTE_NORMAL;
use windows_sys::Win32::System::DataExchange::{
    CloseClipboard, EmptyClipboard, OpenClipboard, SetClipboardData,
};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW as SysGetModuleHandleW;
use windows_sys::Win32::System::Memory::{GMEM_MOVEABLE, GlobalAlloc, GlobalLock, GlobalUnlock};
use windows_sys::Win32::UI::HiDpi::{
    DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, GetDpiForMonitor, GetDpiForWindow,
    MDT_EFFECTIVE_DPI, SetProcessDpiAwarenessContext,
};
use windows_sys::Win32::UI::Shell::{
    ExtractIconExW, SHFILEINFOW, SHGFI_ICON, SHGFI_LARGEICON, SHGetFileInfoW,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    DestroyIcon, GetCursorPos, GetIconInfo, HICON, ICONINFO, LoadIconW, PrivateExtractIconsW,
    SetForegroundWindow,
};
use winui3::Microsoft::UI::Composition::SystemBackdrops::MicaKind;
use winui3::Microsoft::UI::Windowing::{AppWindow, OverlappedPresenter, TitleBarTheme};
use winui3::Microsoft::UI::Xaml::Controls::XamlControlsResources;
use winui3::Microsoft::UI::Xaml::Markup::{
    IXamlMetadataProvider, IXamlMetadataProvider_Impl, IXamlType, XmlnsDefinition,
};
use winui3::Microsoft::UI::Xaml::Media::Imaging::WriteableBitmap;
use winui3::Microsoft::UI::Xaml::Media::{DesktopAcrylicBackdrop, MicaBackdrop};
use winui3::Microsoft::UI::Xaml::XamlTypeInfo::XamlControlsXamlMetaDataProvider;
use winui3::Microsoft::UI::Xaml::{
    Application, ApplicationInitializationCallback, ApplicationTheme, IApplicationOverrides,
    IApplicationOverrides_Impl, IWindowNative, LaunchActivatedEventArgs, ResourceDictionary,
    UIElement, Window,
};
use winui3::Microsoft::UI::{IconId, WindowId};
use winui3::{PackageDependency, WindowsAppSDKVersion};

type MrmGetFilePathFromNameFn = unsafe extern "system" fn(PCWSTR, *mut PWSTR) -> HRESULT;
struct SyncMrmCell(UnsafeCell<Option<MrmGetFilePathFromNameFn>>);
unsafe impl Sync for SyncMrmCell {}
static TRUE_MRM: SyncMrmCell = SyncMrmCell(UnsafeCell::new(None));

unsafe extern "system" fn mrm_get_file_path_hook(
    filename: PCWSTR,
    filepath: *mut PWSTR,
) -> HRESULT {
    let orig = unsafe { *TRUE_MRM.0.get() };
    let Some(f) = orig else {
        return E_NOTIMPL;
    };
    let mut res = unsafe { f(filename, filepath) };
    let not_found = ERROR_FILE_NOT_FOUND.to_hresult();
    if res == not_found
        && let Ok(mut exe) = std::env::current_exe()
    {
        exe.set_file_name("resources.pri");
        let path = HSTRING::from(exe.as_path());
        let ptr = unsafe { CoTaskMemAlloc((path.len() + 1) * 2) } as *mut u16;
        if !ptr.is_null() && !filepath.is_null() {
            unsafe {
                std::ptr::copy_nonoverlapping(path.as_ptr(), ptr, path.len());
                *ptr.add(path.len()) = 0;
                *filepath = PWSTR(ptr);
            }
            res = S_OK;
        }
    }
    res
}

static MRM_HOOK_ONCE: Once = Once::new();
fn init_mrm_hook() {
    MRM_HOOK_ONCE.call_once(|| unsafe {
        let m = LoadLibraryW(w!("MRM.dll"));
        if !m.0.is_null() {
            let fp = GetProcAddress(m, s!("MrmGetFilePathFromName"));
            *TRUE_MRM.0.get() = std::mem::transmute::<
                Option<unsafe extern "system" fn() -> isize>,
                Option<MrmGetFilePathFromNameFn>,
            >(fp);
            let _ = SlimDetoursInlineHook(1, TRUE_MRM.0.get().cast(), mrm_get_file_path_hook as _);
        }
    });
}

pub struct WinUiRuntime {
    _dep: Option<PackageDependency>,
}

pub fn init_winui3() -> std::result::Result<WinUiRuntime, String> {
    unsafe {
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        RoInitialize(RO_INIT_SINGLETHREADED)
            .map_err(|e| format!("Windows Runtime initialization failed: {e}"))?;
    }

    let dep = if unsafe { !LoadLibraryW(w!("Microsoft.UI.Xaml.dll")).0.is_null() } {
        None
    } else {
        use WindowsAppSDKVersion::*;
        let mut found = None;
        for ver in [V1_8, Cbs1_8, V1_7, V1_6, Cbs1_6, V2, Cbs2, V1_5, Cbs] {
            if let Ok(d) = PackageDependency::initialize_version(ver)
                && unsafe { !LoadLibraryW(w!("Microsoft.UI.Xaml.dll")).0.is_null() }
            {
                found = Some(d);
                break;
            }
        }
        if found.is_none() {
            return Err(
                "Windows App Runtime (WinUI 3) is not installed on this system. Install Windows App Runtime 1.6+ or run on Windows 11."
                    .to_string(),
            );
        }
        found
    };

    init_mrm_hook();
    Ok(WinUiRuntime { _dep: dep })
}

type LaunchCallback = Box<dyn FnOnce() -> Result<()> + Send>;
struct SendLaunch(Mutex<Option<LaunchCallback>>);
unsafe impl Sync for SendLaunch {}

#[implement(IApplicationOverrides, IXamlMetadataProvider)]
struct BrowserPickXamlApp {
    provider: XamlControlsXamlMetaDataProvider,
    theme: ThemeMode,
    on_launch: Arc<SendLaunch>,
}

impl IApplicationOverrides_Impl for BrowserPickXamlApp_Impl {
    fn OnLaunched(&self, _: Ref<LaunchActivatedEventArgs>) -> Result<()> {
        let app = self
            .base
            .as_option()
            .as_ref()
            .ok_or_else(|| Error::from_hresult(E_POINTER))?
            .cast::<Application>()?;

        match self.theme {
            ThemeMode::Dark => {
                let _ = app.SetRequestedTheme(ApplicationTheme::Dark);
            }
            ThemeMode::Light => {
                let _ = app.SetRequestedTheme(ApplicationTheme::Light);
            }
            ThemeMode::System => {}
        }

        let dicts = app.Resources()?.MergedDictionaries()?;
        dicts.Append(&XamlControlsResources::new()?)?;
        let compact = ResourceDictionary::new()?;
        compact.SetSource(&Uri::CreateUri(h!(
            "ms-appx:///Microsoft.UI.Xaml/DensityStyles/Compact.xaml"
        ))?)?;
        dicts.Append(&compact)?;

        if let Some(cb) = self.on_launch.0.lock().unwrap().take() {
            cb()?;
        }
        Ok(())
    }
}

impl IXamlMetadataProvider_Impl for BrowserPickXamlApp_Impl {
    fn GetXamlType(&self, ty: &TypeName) -> Result<IXamlType> {
        self.provider.GetXamlType(ty)
    }
    fn GetXamlTypeByFullName(&self, name: &HSTRING) -> Result<IXamlType> {
        self.provider.GetXamlTypeByFullName(name)
    }
    fn GetXmlnsDefinitions(&self) -> Result<Array<XmlnsDefinition>> {
        self.provider.GetXmlnsDefinitions()
    }
}

pub fn run_winui_application<F>(theme: ThemeMode, on_launch: F) -> std::result::Result<(), String>
where
    F: FnOnce() -> Result<()> + Send + 'static,
{
    let err_slot: Arc<Mutex<Option<String>>> = Arc::new(Mutex::new(None));
    let slot_cb = err_slot.clone();
    let launch_arc = Arc::new(SendLaunch(Mutex::new(Some(Box::new(on_launch)))));

    let res = Application::Start(&ApplicationInitializationCallback::new(move |_| {
        match XamlControlsXamlMetaDataProvider::new() {
            Ok(provider) => {
                let app = BrowserPickXamlApp {
                    provider,
                    theme,
                    on_launch: launch_arc.clone(),
                };
                if let Err(e) = Application::compose(app) {
                    *slot_cb.lock().unwrap() =
                        Some(format!("WinUI 3 Application init failed: {e}"));
                }
            }
            Err(e) => {
                *slot_cb.lock().unwrap() =
                    Some(format!("XamlControlsXamlMetaDataProvider failed: {e}"));
            }
        }
        Ok(())
    }));

    if let Some(msg) = err_slot.lock().unwrap().take() {
        return Err(msg);
    }
    res.map_err(|e| format!("Application::Start failed: {e}"))
}

pub fn theme_attr(mode: ThemeMode) -> &'static str {
    match mode {
        ThemeMode::System => "Default",
        ThemeMode::Dark => "Dark",
        ThemeMode::Light => "Light",
    }
}

pub fn titlebar_theme(mode: ThemeMode) -> TitleBarTheme {
    match mode {
        ThemeMode::System => TitleBarTheme::UseDefaultAppMode,
        ThemeMode::Dark => TitleBarTheme::Dark,
        ThemeMode::Light => TitleBarTheme::Light,
    }
}

pub struct WindowOptions<'a> {
    pub title: &'a str,
    pub width_dip: f32,
    pub height_dip: f32,
    pub always_on_top: bool,
    pub resizable: bool,
    pub titlebar: Option<&'a UIElement>,
    pub theme: ThemeMode,
    pub borderless_acrylic: bool,
}

pub fn configure_winui_window(win: &Window, opts: WindowOptions<'_>) -> Result<(HWND, AppWindow)> {
    win.SetTitle(&HSTRING::from(opts.title))?;

    if opts.borderless_acrylic {
        if let Ok(acrylic) = DesktopAcrylicBackdrop::new() {
            let _ = win.SetSystemBackdrop(&acrylic);
        } else if let Ok(mica) = MicaBackdrop::new() {
            let _ = mica.SetKind(MicaKind::BaseAlt);
            let _ = win.SetSystemBackdrop(&mica);
        }
    } else if let Ok(mica) = MicaBackdrop::new() {
        let _ = mica.SetKind(MicaKind::BaseAlt);
        let _ = win.SetSystemBackdrop(&mica);
    }

    if let Some(tb) = opts.titlebar {
        let _ = win.SetExtendsContentIntoTitleBar(true);
        let _ = win.SetTitleBar(tb);
    }

    let hwnd = unsafe { win.cast::<IWindowNative>()?.WindowHandle()? };
    let app_win = AppWindow::GetFromWindowId(WindowId {
        Value: hwnd.0 as u64,
    })?;

    if let Ok(presenter) = OverlappedPresenter::Create() {
        let _ = presenter.SetIsAlwaysOnTop(opts.always_on_top);
        let _ = presenter.SetIsResizable(opts.resizable);
        let _ = presenter.SetIsMaximizable(opts.resizable);
        let _ = presenter.SetIsMinimizable(!opts.always_on_top);
        if opts.borderless_acrylic {
            let _ = presenter.SetBorderAndTitleBar(true, false);
        }
        let _ = app_win.SetPresenter(&presenter);
    }

    if let Ok(tb) = app_win.TitleBar() {
        let _ = tb.SetPreferredTheme(titlebar_theme(opts.theme));
    }

    unsafe {
        let hmod = SysGetModuleHandleW(std::ptr::null());
        let hicon = LoadIconW(hmod, std::ptr::without_provenance::<u16>(1));
        if !hicon.is_null() {
            let _ = app_win.SetIconWithIconId(IconId {
                Value: hicon as u64,
            });
        }
    }

    // Center on monitor containing the cursor
    unsafe {
        let mut pt = POINT::default();
        GetCursorPos(&mut pt);
        let hmon = MonitorFromPoint(pt, MONITOR_DEFAULTTONEAREST);
        let mut dx = 96u32;
        let mut dy = 96u32;
        let _ = GetDpiForMonitor(hmon as _, MDT_EFFECTIVE_DPI, &mut dx, &mut dy);
        let win_dpi = GetDpiForWindow(hwnd.0) as f32;
        let dpi = if win_dpi >= 96.0 {
            win_dpi
        } else {
            (dx as f32).max(96.0)
        };
        let scale = dpi / 96.0;

        let mut mi = MONITORINFO {
            cbSize: std::mem::size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        let work = if GetMonitorInfoW(hmon, &mut mi) != 0 {
            mi.rcWork
        } else {
            RECT {
                left: 0,
                top: 0,
                right: 1920,
                bottom: 1080,
            }
        };

        let phys_w = (opts.width_dip * scale).round() as i32;
        let phys_h = (opts.height_dip * scale).round() as i32;
        let work_w = work.right - work.left;
        let work_h = work.bottom - work.top;
        let x = work.left + ((work_w - phys_w) / 2).max(0);
        let y = work.top + ((work_h - phys_h) / 2).max(0);

        let _ = app_win.MoveAndResize(windows::Graphics::RectInt32 {
            X: x,
            Y: y,
            Width: phys_w.min(work_w),
            Height: phys_h.min(work_h),
        });
    }

    Ok((hwnd, app_win))
}

pub fn bring_to_foreground(hwnd: HWND) {
    unsafe {
        SetForegroundWindow(hwnd.0);
    }
}

pub fn xml_escape(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for ch in input.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&apos;"),
            _ => out.push(ch),
        }
    }
    out
}

pub fn copy_to_clipboard(hwnd: HWND, text: &str) -> bool {
    let wide: Vec<u16> = text.encode_utf16().chain(std::iter::once(0)).collect();
    let bytes = wide.len() * 2;
    unsafe {
        if OpenClipboard(hwnd.0) == 0 {
            return false;
        }
        EmptyClipboard();
        let hmem = GlobalAlloc(GMEM_MOVEABLE, bytes);
        if hmem.is_null() {
            CloseClipboard();
            return false;
        }
        let ptr = GlobalLock(hmem) as *mut u16;
        if ptr.is_null() {
            CloseClipboard();
            return false;
        }
        std::ptr::copy_nonoverlapping(wide.as_ptr(), ptr, wide.len());
        GlobalUnlock(hmem);
        const CF_UNICODETEXT_ID: u32 = 13;
        let ok = !SetClipboardData(CF_UNICODETEXT_ID, hmem as HANDLE).is_null();
        CloseClipboard();
        ok
    }
}

fn extract_hicon(icon_path: &Path, icon_index: i32, size_px: u32) -> HICON {
    let path_str = icon_path.to_string_lossy();
    let wide: Vec<u16> = path_str.encode_utf16().chain(std::iter::once(0)).collect();
    if wide.len() <= 260 {
        let mut icons: [HICON; 1] = [std::ptr::null_mut()];
        let mut ids: [u32; 1] = [0];
        let count = unsafe {
            PrivateExtractIconsW(
                wide.as_ptr(),
                icon_index,
                size_px as i32,
                size_px as i32,
                icons.as_mut_ptr(),
                ids.as_mut_ptr(),
                1,
                0,
            )
        };
        if count > 0 && count != u32::MAX && !icons[0].is_null() {
            return icons[0];
        }
    }

    let mut large: HICON = std::ptr::null_mut();
    let count = unsafe {
        ExtractIconExW(
            wide.as_ptr(),
            icon_index,
            &mut large,
            std::ptr::null_mut(),
            1,
        )
    };
    if count > 0 && !large.is_null() {
        return large;
    }

    let mut info: SHFILEINFOW = unsafe { std::mem::zeroed() };
    let res = unsafe {
        SHGetFileInfoW(
            wide.as_ptr(),
            FILE_ATTRIBUTE_NORMAL,
            &mut info,
            std::mem::size_of::<SHFILEINFOW>() as u32,
            SHGFI_ICON | SHGFI_LARGEICON,
        )
    };
    if res != 0 && !info.hIcon.is_null() {
        info.hIcon
    } else {
        std::ptr::null_mut()
    }
}

fn hicon_to_pbgra(hicon: HICON) -> Option<(i32, i32, Vec<u8>)> {
    if hicon.is_null() {
        return None;
    }
    unsafe {
        let mut ii: ICONINFO = std::mem::zeroed();
        if GetIconInfo(hicon, &mut ii) == 0 {
            return None;
        }
        let hdc = CreateCompatibleDC(std::ptr::null_mut());
        if hdc.is_null() {
            if !ii.hbmColor.is_null() {
                DeleteObject(ii.hbmColor);
            }
            if !ii.hbmMask.is_null() {
                DeleteObject(ii.hbmMask);
            }
            return None;
        }

        let mut bmi: BITMAPINFO = std::mem::zeroed();
        bmi.bmiHeader.biSize = std::mem::size_of::<BITMAPINFOHEADER>() as u32;

        let target_bmp = if !ii.hbmColor.is_null() {
            ii.hbmColor
        } else {
            ii.hbmMask
        };

        let old = SelectObject(hdc, target_bmp);
        let ok = GetDIBits(
            hdc,
            target_bmp,
            0,
            0,
            std::ptr::null_mut(),
            &mut bmi,
            DIB_RGB_COLORS,
        );
        SelectObject(hdc, old);

        if ok == 0 || bmi.bmiHeader.biWidth <= 0 || bmi.bmiHeader.biHeight == 0 {
            DeleteDC(hdc);
            if !ii.hbmColor.is_null() {
                DeleteObject(ii.hbmColor);
            }
            if !ii.hbmMask.is_null() {
                DeleteObject(ii.hbmMask);
            }
            return None;
        }

        let w = bmi.bmiHeader.biWidth;
        let h = bmi.bmiHeader.biHeight.abs();
        bmi.bmiHeader.biHeight = -h; // top-down
        bmi.bmiHeader.biPlanes = 1;
        bmi.bmiHeader.biBitCount = 32;
        bmi.bmiHeader.biCompression = BI_RGB;
        bmi.bmiHeader.biSizeImage = 0;

        let mut pixels = vec![0u8; (w * h * 4) as usize];
        let got = GetDIBits(
            hdc,
            target_bmp,
            0,
            h as u32,
            pixels.as_mut_ptr() as *mut _,
            &mut bmi,
            DIB_RGB_COLORS,
        );

        let has_alpha = pixels.as_chunks::<4>().0.iter().any(|p| p[3] != 0);
        if !has_alpha && !ii.hbmMask.is_null() {
            let mut mask_pixels = vec![0u8; (w * h * 4) as usize];
            if GetDIBits(
                hdc,
                ii.hbmMask,
                0,
                h as u32,
                mask_pixels.as_mut_ptr() as *mut _,
                &mut bmi,
                DIB_RGB_COLORS,
            ) != 0
            {
                for (px, mp) in pixels
                    .as_chunks_mut::<4>()
                    .0
                    .iter_mut()
                    .zip(mask_pixels.as_chunks::<4>().0.iter())
                {
                    px[3] = if mp[0] == 0 { 255 } else { 0 };
                }
            }
        } else {
            // WinUI WriteableBitmap expects premultiplied BGRA
            for px in pixels.as_chunks_mut::<4>().0 {
                let a = px[3] as u32;
                if a < 255 {
                    px[0] = ((px[0] as u32 * a + 127) / 255) as u8;
                    px[1] = ((px[1] as u32 * a + 127) / 255) as u8;
                    px[2] = ((px[2] as u32 * a + 127) / 255) as u8;
                }
            }
        }

        DeleteDC(hdc);
        if !ii.hbmColor.is_null() {
            DeleteObject(ii.hbmColor);
        }
        if !ii.hbmMask.is_null() {
            DeleteObject(ii.hbmMask);
        }

        if got == 0 { None } else { Some((w, h, pixels)) }
    }
}

pub fn extract_browser_writeable_bitmap(
    icon_path: &Path,
    icon_index: i32,
    size_px: u32,
) -> Option<WriteableBitmap> {
    let hicon = extract_hicon(icon_path, icon_index, size_px);
    let pbgra = hicon_to_pbgra(hicon);
    if !hicon.is_null() {
        unsafe {
            DestroyIcon(hicon);
        }
    }
    let (w, h, bytes) = pbgra?;
    let wb = WriteableBitmap::CreateInstanceWithDimensions(w, h).ok()?;
    let buf = wb.PixelBuffer().ok()?;
    let access: IBufferByteAccess = buf.cast().ok()?;
    unsafe {
        let ptr = access.Buffer().ok()?;
        std::ptr::copy_nonoverlapping(bytes.as_ptr(), ptr, bytes.len());
    }
    let _ = wb.Invalidate();
    Some(wb)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::browsers::discover_browsers;
    use crate::config::AppConfig;

    #[test]
    fn extracts_browser_icon_pbgra_pixels() {
        let browsers = discover_browsers(&AppConfig::default(), true);
        assert!(!browsers.is_empty());
        let hicon = extract_hicon(&browsers[0].icon_path, browsers[0].icon_index, 48);
        assert!(!hicon.is_null());
        let pbgra = hicon_to_pbgra(hicon);
        unsafe { DestroyIcon(hicon) };
        let (w, h, bytes) = pbgra.expect("Expected valid icon bitmap");
        assert!(w >= 16 && h >= 16);
        assert_eq!(bytes.len(), (w * h * 4) as usize);
    }
}
