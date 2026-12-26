#![windows_subsystem = "windows"]

mod install;

use install::{
    InstallOptions, InstallReport, PAYLOAD_EXE, default_user_install_dir,
    detect_existing_install_dir, dir_needs_elevation, perform_install, pick_install_folder,
    program_files_install_dir, relaunch_elevated, run_post_install_actions,
};
use slim_detours_sys::SlimDetoursInlineHook;
use std::cell::UnsafeCell;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex, Once};
use windows::Foundation::Uri;
use windows::UI::Xaml::Interop::TypeName;
use windows::Win32::Foundation::{E_NOTIMPL, E_POINTER, ERROR_FILE_NOT_FOUND, HWND, S_OK};
use windows::Win32::System::Com::CoTaskMemAlloc;
use windows::Win32::System::LibraryLoader::{GetProcAddress, LoadLibraryW};
use windows::Win32::System::WinRT::{RO_INIT_SINGLETHREADED, RoInitialize};
use windows_core::{
    Array, Error, HRESULT, HSTRING, Interface, PCWSTR, PWSTR, Ref, Result, h, implement, s, w,
};
use windows_sys::Win32::Foundation::{POINT, RECT};
use windows_sys::Win32::Graphics::Gdi::{
    GetMonitorInfoW, MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromPoint,
};
use windows_sys::Win32::System::Console::{ATTACH_PARENT_PROCESS, AttachConsole};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW as SysGetModuleHandleW;
use windows_sys::Win32::UI::HiDpi::{
    DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, GetDpiForMonitor, GetDpiForWindow,
    MDT_EFFECTIVE_DPI, SetProcessDpiAwarenessContext,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    GetCursorPos, LoadIconW, MB_ICONERROR, MB_OK, MessageBoxW, SetForegroundWindow,
};
use winui3::Microsoft::UI::Composition::SystemBackdrops::MicaKind;
use winui3::Microsoft::UI::Windowing::{AppWindow, OverlappedPresenter, TitleBarTheme};
use winui3::Microsoft::UI::Xaml::Controls::{
    Button, CheckBox, TextBlock, TextBox, XamlControlsResources,
};
use winui3::Microsoft::UI::Xaml::Markup::{
    IXamlMetadataProvider, IXamlMetadataProvider_Impl, IXamlType, XamlReader, XmlnsDefinition,
};
use winui3::Microsoft::UI::Xaml::Media::MicaBackdrop;
use winui3::Microsoft::UI::Xaml::XamlTypeInfo::XamlControlsXamlMetaDataProvider;
use winui3::Microsoft::UI::Xaml::{
    Application, ApplicationInitializationCallback, FrameworkElement, IApplicationOverrides,
    IApplicationOverrides_Impl, IWindowNative, LaunchActivatedEventArgs, ResourceDictionary,
    UIElement, Visibility, Window,
};
use winui3::Microsoft::UI::{IconId, WindowId};
use winui3::{PackageDependency, WindowsAppSDKVersion};

type MrmGetFilePathFromNameFn = unsafe extern "system" fn(PCWSTR, *mut PWSTR) -> HRESULT;
struct SyncMrmCell(UnsafeCell<Option<MrmGetFilePathFromNameFn>>);
unsafe impl Sync for SyncMrmCell {}
static TRUE_MRM: SyncMrmCell = SyncMrmCell(UnsafeCell::new(None));

unsafe extern "system" fn mrm_hook(filename: PCWSTR, filepath: *mut PWSTR) -> HRESULT {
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
            let _ = SlimDetoursInlineHook(1, TRUE_MRM.0.get().cast(), mrm_hook as _);
        }
    });
}

fn xml_escape(input: &str) -> String {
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

type LaunchCallback = Box<dyn FnOnce() -> Result<()> + Send>;
struct SendLaunch(Mutex<Option<LaunchCallback>>);
unsafe impl Sync for SendLaunch {}

#[implement(IApplicationOverrides, IXamlMetadataProvider)]
struct SetupXamlApp {
    provider: XamlControlsXamlMetaDataProvider,
    on_launch: Arc<SendLaunch>,
}

impl IApplicationOverrides_Impl for SetupXamlApp_Impl {
    fn OnLaunched(&self, _: Ref<LaunchActivatedEventArgs>) -> Result<()> {
        let app = self
            .base
            .as_option()
            .as_ref()
            .ok_or_else(|| Error::from_hresult(E_POINTER))?
            .cast::<Application>()?;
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

impl IXamlMetadataProvider_Impl for SetupXamlApp_Impl {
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

struct SetupController {
    win: Window,
    hwnd_raw: usize,
    opts: Mutex<InstallOptions>,
    existing_dir: Option<PathBuf>,
    error_msg: Mutex<Option<String>>,
}

impl SetupController {
    fn show_configure(self: &Arc<Self>) -> Result<()> {
        let opts = self.opts.lock().unwrap().clone();
        let size_kb = (PAYLOAD_EXE.len() / 1024).max(1);
        let init_path_esc = xml_escape(&opts.install_dir.to_string_lossy());

        let xaml = format!(
            r##"
            <Grid xmlns="http://schemas.microsoft.com/winfx/2006/xaml/presentation"
                  xmlns:x="http://schemas.microsoft.com/winfx/2006/xaml"
                  Padding="20,0,20,18">
                <Grid.RowDefinitions>
                    <RowDefinition Height="42" />
                    <RowDefinition Height="*" />
                    <RowDefinition Height="Auto" />
                </Grid.RowDefinitions>

                <Grid x:Name="TitleBarRegion" Grid.Row="0" Background="Transparent">
                    <StackPanel Orientation="Horizontal" Spacing="8" VerticalAlignment="Center">
                        <FontIcon Glyph="&#xE896;" FontSize="15" Foreground="{{ThemeResource AccentTextFillColorPrimaryBrush}}" />
                        <TextBlock Text="BrowserPick Setup  (v0.1.3)" Style="{{ThemeResource BodyStrongTextBlockStyle}}" VerticalAlignment="Center" />
                    </StackPanel>
                </Grid>

                <ScrollViewer Grid.Row="1" VerticalScrollBarVisibility="Auto">
                    <StackPanel Spacing="14" Padding="0,2,0,4">
                        <TextBlock Text="Choose where to install BrowserPick and configure shortcuts &amp; browser registration."
                                   Foreground="{{ThemeResource TextFillColorSecondaryBrush}}"
                                   TextWrapping="Wrap" />

                        <Border Background="{{ThemeResource CardBackgroundFillColorDefaultBrush}}"
                                BorderBrush="{{ThemeResource CardStrokeColorDefaultBrush}}"
                                BorderThickness="1" CornerRadius="8" Padding="14">
                            <StackPanel Spacing="10">
                                <Grid>
                                    <Grid.ColumnDefinitions>
                                        <ColumnDefinition Width="*" />
                                        <ColumnDefinition Width="Auto" />
                                    </Grid.ColumnDefinitions>
                                    <TextBlock Grid.Column="0" Text="Install Location" Style="{{ThemeResource BodyStrongTextBlockStyle}}" VerticalAlignment="Center" />
                                    <Border Grid.Column="1" Background="#1F10B981" CornerRadius="4" Padding="8,3" VerticalAlignment="Center">
                                        <TextBlock x:Name="PermText" Text="Per-User (No Admin)" FontSize="11.5" FontWeight="SemiBold" Foreground="#34D399" />
                                    </Border>
                                </Grid>

                                <Grid ColumnSpacing="8">
                                    <Grid.ColumnDefinitions>
                                        <ColumnDefinition Width="*" />
                                        <ColumnDefinition Width="Auto" />
                                    </Grid.ColumnDefinitions>
                                    <TextBox x:Name="PathBox" Grid.Column="0" Text="{init_path_esc}" VerticalAlignment="Center" />
                                    <Button x:Name="BrowseBtn" Grid.Column="1" Content="Browse..." VerticalAlignment="Center" />
                                </Grid>

                                <StackPanel Orientation="Horizontal" Spacing="8">
                                    <Button x:Name="PresetUserBtn" Content="User AppData (Default)" />
                                    <Button x:Name="PresetPfBtn" Content="Program Files (Admin)" />
                                </StackPanel>

                                <TextBlock Text="Required disk space: ~{size_kb} KB (single standalone binary)"
                                           Style="{{ThemeResource CaptionTextBlockStyle}}"
                                           Foreground="{{ThemeResource TextFillColorSecondaryBrush}}" />
                            </StackPanel>
                        </Border>

                        <Border Background="{{ThemeResource CardBackgroundFillColorDefaultBrush}}"
                                BorderBrush="{{ThemeResource CardStrokeColorDefaultBrush}}"
                                BorderThickness="1" CornerRadius="8" Padding="14">
                            <StackPanel Spacing="6">
                                <TextBlock Text="Installation Options" Style="{{ThemeResource BodyStrongTextBlockStyle}}" Margin="0,0,0,4" />
                                <CheckBox x:Name="ChkStartMenu" Content="Create Start Menu shortcut" />
                                <CheckBox x:Name="ChkDesktop" Content="Create Desktop shortcut" />
                                <CheckBox x:Name="ChkRegister" Content="Register for Windows Default Apps" />
                                <CheckBox x:Name="ChkOpenDefaults" Content="Open Windows Default Apps after install" />
                                <CheckBox x:Name="ChkLaunch" Content="Launch BrowserPick Settings after install" />
                            </StackPanel>
                        </Border>

                        <Border x:Name="ErrorBanner" Visibility="Collapsed" Background="#24EF4444" BorderBrush="#66EF4444" BorderThickness="1" CornerRadius="6" Padding="10,6">
                            <TextBlock x:Name="ErrorText" Foreground="#FCA5A5" TextWrapping="Wrap" />
                        </Border>
                        <TextBlock x:Name="ElevNote" Visibility="Collapsed"
                                   Text="Target folder requires Administrator access — clicking Install will show a UAC prompt."
                                   Foreground="#FBBF24" Style="{{ThemeResource CaptionTextBlockStyle}}" TextWrapping="Wrap" />
                    </StackPanel>
                </ScrollViewer>

                <Grid Grid.Row="2" Margin="0,12,0,0">
                    <Grid.ColumnDefinitions>
                        <ColumnDefinition Width="Auto" />
                        <ColumnDefinition Width="*" />
                        <ColumnDefinition Width="Auto" />
                    </Grid.ColumnDefinitions>
                    <Button x:Name="CancelBtn" Grid.Column="0" Content="Cancel" MinWidth="100" />
                    <HyperlinkButton Grid.Column="1" Content="by jaideep (@jaixmario)"
                                     NavigateUri="https://github.com/jaixmario/browserpick"
                                     FontSize="12" HorizontalAlignment="Center" VerticalAlignment="Center" />
                    <Button x:Name="InstallBtn" Grid.Column="2" Style="{{ThemeResource AccentButtonStyle}}" MinWidth="180">
                        <TextBlock x:Name="InstallBtnText" Text="Install BrowserPick" />
                    </Button>
                </Grid>
            </Grid>
        "##
        );

        let root: FrameworkElement = XamlReader::Load(&HSTRING::from(xaml))?.cast()?;
        if let Ok(tb) = root.FindName(h!("TitleBarRegion"))?.cast::<UIElement>() {
            let _ = self.win.SetExtendsContentIntoTitleBar(true);
            let _ = self.win.SetTitleBar(&tb);
        }

        let path_box: TextBox = root.FindName(h!("PathBox"))?.cast()?;
        let perm_text: TextBlock = root.FindName(h!("PermText"))?.cast()?;
        let elev_note: UIElement = root.FindName(h!("ElevNote"))?.cast()?;
        let install_btn: Button = root.FindName(h!("InstallBtn"))?.cast()?;
        let install_btn_text: TextBlock = root.FindName(h!("InstallBtnText"))?.cast()?;
        let error_banner: UIElement = root.FindName(h!("ErrorBanner"))?.cast()?;
        let error_text: TextBlock = root.FindName(h!("ErrorText"))?.cast()?;

        let chk_sm: CheckBox = root.FindName(h!("ChkStartMenu"))?.cast()?;
        let chk_dt: CheckBox = root.FindName(h!("ChkDesktop"))?.cast()?;
        let chk_reg: CheckBox = root.FindName(h!("ChkRegister"))?.cast()?;
        let chk_od: CheckBox = root.FindName(h!("ChkOpenDefaults"))?.cast()?;
        let chk_ln: CheckBox = root.FindName(h!("ChkLaunch"))?.cast()?;

        let _ = chk_sm.SetIsChecked(Some(opts.start_menu_shortcut));
        let _ = chk_dt.SetIsChecked(Some(opts.desktop_shortcut));
        let _ = chk_reg.SetIsChecked(Some(opts.register_default_app));
        let _ = chk_od.SetIsChecked(Some(opts.open_default_apps));
        let _ = chk_od.SetIsEnabled(opts.register_default_app);
        let _ = chk_ln.SetIsChecked(Some(opts.launch_after));

        let refresh_perm_ui = {
            let me = self.clone();
            let pt = perm_text.clone();
            let en = elev_note.clone();
            let ibt = install_btn_text.clone();
            move || {
                let needs = dir_needs_elevation(&me.opts.lock().unwrap().install_dir);
                if needs {
                    let _ = pt.SetText(h!("Admin UAC Required"));
                    let _ = en.SetVisibility(Visibility::Visible);
                    let _ = ibt.SetText(h!("Install (Administrator)"));
                } else if me.existing_dir.is_some() {
                    let _ = pt.SetText(h!("Update / Reinstall"));
                    let _ = en.SetVisibility(Visibility::Collapsed);
                    let _ = ibt.SetText(h!("Install BrowserPick"));
                } else {
                    let _ = pt.SetText(h!("Per-User (No Admin)"));
                    let _ = en.SetVisibility(Visibility::Collapsed);
                    let _ = ibt.SetText(h!("Install BrowserPick"));
                }
            }
        };
        refresh_perm_ui();

        if let Some(err) = &*self.error_msg.lock().unwrap() {
            let _ = error_text.SetText(&HSTRING::from(err.as_str()));
            let _ = error_banner.SetVisibility(Visibility::Visible);
        }

        {
            let me = self.clone();
            let pb = path_box.clone();
            let rf = refresh_perm_ui.clone();
            path_box
                .TextChanged(move |_, _| {
                    if let Ok(t) = pb.Text() {
                        me.opts.lock().unwrap().install_dir =
                            PathBuf::from(t.to_string_lossy().trim());
                        rf();
                    }
                    Ok(())
                })?
                .forget();
        }

        if let Ok(btn) = root.FindName(h!("BrowseBtn"))?.cast::<Button>() {
            let me = self.clone();
            let pb = path_box.clone();
            let rf = refresh_perm_ui.clone();
            btn.Click(move |_, _| {
                let cur = me.opts.lock().unwrap().install_dir.clone();
                if let Some(picked) = pick_install_folder(HWND(me.hwnd_raw as *mut _), &cur) {
                    me.opts.lock().unwrap().install_dir = picked.clone();
                    let _ = pb.SetText(&HSTRING::from(picked.to_string_lossy().as_ref()));
                    rf();
                }
                Ok(())
            })?
            .forget();
        }

        if let Ok(btn) = root.FindName(h!("PresetUserBtn"))?.cast::<Button>() {
            let pb = path_box.clone();
            btn.Click(move |_, _| {
                let d = default_user_install_dir();
                let _ = pb.SetText(&HSTRING::from(d.to_string_lossy().as_ref()));
                Ok(())
            })?
            .forget();
        }

        if let Ok(btn) = root.FindName(h!("PresetPfBtn"))?.cast::<Button>() {
            let pb = path_box.clone();
            btn.Click(move |_, _| {
                let d = program_files_install_dir();
                let _ = pb.SetText(&HSTRING::from(d.to_string_lossy().as_ref()));
                Ok(())
            })?
            .forget();
        }

        {
            let me = self.clone();
            chk_sm
                .Checked(move |_, _| {
                    me.opts.lock().unwrap().start_menu_shortcut = true;
                    Ok(())
                })?
                .forget();
            let me2 = self.clone();
            chk_sm
                .Unchecked(move |_, _| {
                    me2.opts.lock().unwrap().start_menu_shortcut = false;
                    Ok(())
                })?
                .forget();
        }
        {
            let me = self.clone();
            chk_dt
                .Checked(move |_, _| {
                    me.opts.lock().unwrap().desktop_shortcut = true;
                    Ok(())
                })?
                .forget();
            let me2 = self.clone();
            chk_dt
                .Unchecked(move |_, _| {
                    me2.opts.lock().unwrap().desktop_shortcut = false;
                    Ok(())
                })?
                .forget();
        }
        {
            let me = self.clone();
            let od = chk_od.clone();
            chk_reg
                .Checked(move |_, _| {
                    me.opts.lock().unwrap().register_default_app = true;
                    let _ = od.SetIsEnabled(true);
                    Ok(())
                })?
                .forget();
            let me2 = self.clone();
            let od2 = chk_od.clone();
            chk_reg
                .Unchecked(move |_, _| {
                    {
                        let mut o = me2.opts.lock().unwrap();
                        o.register_default_app = false;
                        o.open_default_apps = false;
                    }
                    let _ = od2.SetIsChecked(Some(false));
                    let _ = od2.SetIsEnabled(false);
                    Ok(())
                })?
                .forget();
        }
        {
            let me = self.clone();
            chk_od
                .Checked(move |_, _| {
                    me.opts.lock().unwrap().open_default_apps = true;
                    Ok(())
                })?
                .forget();
            let me2 = self.clone();
            chk_od
                .Unchecked(move |_, _| {
                    me2.opts.lock().unwrap().open_default_apps = false;
                    Ok(())
                })?
                .forget();
        }
        {
            let me = self.clone();
            chk_ln
                .Checked(move |_, _| {
                    me.opts.lock().unwrap().launch_after = true;
                    Ok(())
                })?
                .forget();
            let me2 = self.clone();
            chk_ln
                .Unchecked(move |_, _| {
                    me2.opts.lock().unwrap().launch_after = false;
                    Ok(())
                })?
                .forget();
        }

        if let Ok(btn) = root.FindName(h!("CancelBtn"))?.cast::<Button>() {
            let win_c = self.win.clone();
            btn.Click(move |_, _| {
                let _ = win_c.Close();
                Ok(())
            })?
            .forget();
        }

        {
            let me = self.clone();
            let pb = path_box.clone();
            let eb = error_banner.clone();
            let et = error_text.clone();
            install_btn
                .Click(move |_, _| {
                    if let Ok(t) = pb.Text() {
                        me.opts.lock().unwrap().install_dir =
                            PathBuf::from(t.to_string_lossy().trim());
                    }
                    let cur_opts = me.opts.lock().unwrap().clone();
                    if cur_opts.install_dir.as_os_str().is_empty() {
                        let _ = et.SetText(h!("Please choose an installation folder."));
                        let _ = eb.SetVisibility(Visibility::Visible);
                        return Ok(());
                    }
                    if dir_needs_elevation(&cur_opts.install_dir) {
                        match relaunch_elevated(&cur_opts) {
                            Ok(()) => {
                                let _ = me.win.Close();
                            }
                            Err(e) => {
                                let _ = et.SetText(&HSTRING::from(e));
                                let _ = eb.SetVisibility(Visibility::Visible);
                            }
                        }
                        return Ok(());
                    }
                    match perform_install(&cur_opts) {
                        Ok(rep) => {
                            *me.error_msg.lock().unwrap() = None;
                            let _ = me.show_completed(rep);
                        }
                        Err(e) => {
                            let _ = et.SetText(&HSTRING::from(e));
                            let _ = eb.SetVisibility(Visibility::Visible);
                        }
                    }
                    Ok(())
                })?
                .forget();
        }

        self.win.SetContent(&root.cast::<UIElement>()?)?;
        Ok(())
    }

    fn show_completed(self: &Arc<Self>, rep: InstallReport) -> Result<()> {
        let exe_esc = xml_escape(&rep.installed_exe.to_string_lossy());
        let sm_esc = xml_escape(
            &rep.start_menu_lnk
                .as_ref()
                .map(|p| p.display().to_string())
                .unwrap_or_else(|| "Not created".to_string()),
        );
        let dt_esc = xml_escape(
            &rep.desktop_lnk
                .as_ref()
                .map(|p| p.display().to_string())
                .unwrap_or_else(|| "Not created".to_string()),
        );
        let reg_line = if rep.registered {
            "Registered in Windows Default Apps"
        } else {
            "Skipped (register later from BrowserPick Settings)"
        };
        let def_vis = if rep.registered {
            "Visible"
        } else {
            "Collapsed"
        };

        let xaml = format!(
            r##"
            <Grid xmlns="http://schemas.microsoft.com/winfx/2006/xaml/presentation"
                  xmlns:x="http://schemas.microsoft.com/winfx/2006/xaml"
                  Padding="20,0,20,18">
                <Grid.RowDefinitions>
                    <RowDefinition Height="42" />
                    <RowDefinition Height="*" />
                    <RowDefinition Height="Auto" />
                </Grid.RowDefinitions>

                <Grid x:Name="TitleBarRegion" Grid.Row="0" Background="Transparent">
                    <StackPanel Orientation="Horizontal" Spacing="8" VerticalAlignment="Center">
                        <FontIcon Glyph="&#xE896;" FontSize="15" Foreground="{{ThemeResource AccentTextFillColorPrimaryBrush}}" />
                        <TextBlock Text="BrowserPick Setup  (v0.1.3)" Style="{{ThemeResource BodyStrongTextBlockStyle}}" VerticalAlignment="Center" />
                    </StackPanel>
                </Grid>

                <Border Grid.Row="1"
                        Background="{{ThemeResource CardBackgroundFillColorDefaultBrush}}"
                        BorderBrush="{{ThemeResource CardStrokeColorDefaultBrush}}"
                        BorderThickness="1" CornerRadius="8" Padding="18" VerticalAlignment="Top">
                    <StackPanel Spacing="14">
                        <Border Background="#1F10B981" CornerRadius="6" Padding="12,8" HorizontalAlignment="Left">
                            <StackPanel Orientation="Horizontal" Spacing="8">
                                <FontIcon Glyph="&#xE73E;" FontSize="15" Foreground="#34D399" />
                                <TextBlock Text="BrowserPick Installed Successfully" FontWeight="SemiBold" Foreground="#34D399" VerticalAlignment="Center" />
                            </StackPanel>
                        </Border>

                        <StackPanel Spacing="4">
                            <TextBlock Text="Installed Binary" Style="{{ThemeResource BodyStrongTextBlockStyle}}" />
                            <TextBlock Text="{exe_esc}" FontFamily="Consolas" FontSize="12" TextWrapping="Wrap" Foreground="{{ThemeResource AccentTextFillColorPrimaryBrush}}" />
                        </StackPanel>

                        <StackPanel Spacing="6">
                            <TextBlock Text="Start Menu shortcut: {sm_esc}" Foreground="{{ThemeResource TextFillColorSecondaryBrush}}" TextWrapping="Wrap" />
                            <TextBlock Text="Desktop shortcut: {dt_esc}" Foreground="{{ThemeResource TextFillColorSecondaryBrush}}" TextWrapping="Wrap" />
                            <TextBlock Text="Default Apps registration: {reg_line}" Foreground="{{ThemeResource TextFillColorSecondaryBrush}}" />
                            <TextBlock Text="Windows Installed Apps uninstaller: Registered" Foreground="{{ThemeResource TextFillColorSecondaryBrush}}" />
                        </StackPanel>

                        <TextBlock Text="Next step: In Windows Settings → Default apps → BrowserPick, click 'Set default'."
                                   Style="{{ThemeResource CaptionTextBlockStyle}}"
                                   Foreground="{{ThemeResource TextFillColorTertiaryBrush}}"
                                   TextWrapping="Wrap" />

                        <StackPanel Orientation="Horizontal" Spacing="10">
                            <Button x:Name="DefBtn" Content="Open Default Apps Now" Visibility="{def_vis}" />
                            <Button x:Name="LaunchBtn" Content="Open BrowserPick" />
                        </StackPanel>
                    </StackPanel>
                </Border>

                <Grid Grid.Row="2" Margin="0,12,0,0">
                    <Grid.ColumnDefinitions>
                        <ColumnDefinition Width="*" />
                        <ColumnDefinition Width="Auto" />
                    </Grid.ColumnDefinitions>
                    <HyperlinkButton Grid.Column="0" Content="github.com/jaixmario/browserpick"
                                     NavigateUri="https://github.com/jaixmario/browserpick"
                                     FontSize="12" VerticalAlignment="Center" />
                    <Button x:Name="FinishBtn" Grid.Column="1" Content="Finish" Style="{{ThemeResource AccentButtonStyle}}" MinWidth="150" />
                </Grid>
            </Grid>
        "##
        );

        let root: FrameworkElement = XamlReader::Load(&HSTRING::from(xaml))?.cast()?;
        if let Ok(tb) = root.FindName(h!("TitleBarRegion"))?.cast::<UIElement>() {
            let _ = self.win.SetExtendsContentIntoTitleBar(true);
            let _ = self.win.SetTitleBar(&tb);
        }

        if let Ok(btn) = root.FindName(h!("DefBtn"))?.cast::<Button>() {
            let exe = rep.installed_exe.clone();
            btn.Click(move |_, _| {
                let _ = Command::new(&exe)
                    .arg("--default-settings")
                    .stdin(Stdio::null())
                    .stdout(Stdio::null())
                    .stderr(Stdio::null())
                    .spawn();
                Ok(())
            })?
            .forget();
        }

        if let Ok(btn) = root.FindName(h!("LaunchBtn"))?.cast::<Button>() {
            let exe = rep.installed_exe.clone();
            btn.Click(move |_, _| {
                let _ = Command::new(&exe)
                    .stdin(Stdio::null())
                    .stdout(Stdio::null())
                    .stderr(Stdio::null())
                    .spawn();
                Ok(())
            })?
            .forget();
        }

        if let Ok(btn) = root.FindName(h!("FinishBtn"))?.cast::<Button>() {
            let me = self.clone();
            let rep_c = rep.clone();
            btn.Click(move |_, _| {
                run_post_install_actions(&me.opts.lock().unwrap(), &rep_c);
                let _ = me.win.Close();
                Ok(())
            })?
            .forget();
        }

        self.win.SetContent(&root.cast::<UIElement>()?)?;
        Ok(())
    }
}

fn init_winui3() -> std::result::Result<Option<PackageDependency>, String> {
    unsafe {
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        RoInitialize(RO_INIT_SINGLETHREADED)
            .map_err(|e| format!("Windows Runtime init failed: {e}"))?;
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
                "Windows App Runtime (WinUI 3) is required to run BrowserPick Setup.".to_string(),
            );
        }
        found
    };
    init_mrm_hook();
    Ok(dep)
}

fn parse_cli_options(args: &[String]) -> (InstallOptions, bool, bool) {
    let mut opts = InstallOptions::default();
    let mut silent = false;
    let mut auto_install = false;
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--silent" | "/S" | "/VERYSILENT" => silent = true,
            "--auto-install" => auto_install = true,
            "--dir" if i + 1 < args.len() => {
                opts.install_dir = PathBuf::from(&args[i + 1]);
                i += 1;
            }
            "--no-start-menu" => opts.start_menu_shortcut = false,
            "--desktop-shortcut" => opts.desktop_shortcut = true,
            "--no-register" => {
                opts.register_default_app = false;
                opts.open_default_apps = false;
            }
            "--no-open-default-apps" => opts.open_default_apps = false,
            "--open-default-apps" => opts.open_default_apps = true,
            "--launch" => opts.launch_after = true,
            _ => {}
        }
        i += 1;
    }
    if silent && !args.iter().any(|a| a == "--open-default-apps") {
        opts.open_default_apps = false;
    }
    (opts, silent, auto_install)
}

fn run_gui(opts: InstallOptions, auto_install: bool) -> std::result::Result<(), String> {
    let _dep = init_winui3()?;
    let err_slot: Arc<Mutex<Option<String>>> = Arc::new(Mutex::new(None));
    let slot_cb = err_slot.clone();

    let launch_arc = Arc::new(SendLaunch(Mutex::new(Some(Box::new(
        move || -> Result<()> {
            let win = Window::new()?;
            win.SetTitle(h!("BrowserPick Setup"))?;
            if let Ok(mica) = MicaBackdrop::new() {
                let _ = mica.SetKind(MicaKind::BaseAlt);
                let _ = win.SetSystemBackdrop(&mica);
            }

            let hwnd = unsafe { win.cast::<IWindowNative>()?.WindowHandle()? };
            let app_win = AppWindow::GetFromWindowId(WindowId {
                Value: hwnd.0 as u64,
            })?;
            if let Ok(presenter) = OverlappedPresenter::Create() {
                let _ = presenter.SetIsResizable(false);
                let _ = presenter.SetIsMaximizable(false);
                let _ = app_win.SetPresenter(&presenter);
            }
            if let Ok(tb) = app_win.TitleBar() {
                let _ = tb.SetPreferredTheme(TitleBarTheme::UseDefaultAppMode);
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

            unsafe {
                let mut pt = POINT::default();
                GetCursorPos(&mut pt);
                let hmon = MonitorFromPoint(pt, MONITOR_DEFAULTTONEAREST);
                let mut dx = 96u32;
                let mut dy = 96u32;
                let _ = GetDpiForMonitor(hmon as _, MDT_EFFECTIVE_DPI, &mut dx, &mut dy);
                let wd = GetDpiForWindow(hwnd.0) as f32;
                let dpi = if wd >= 96.0 {
                    wd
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
                let pw = (620.0 * scale).round() as i32;
                let ph = (580.0 * scale).round() as i32;
                let ww = work.right - work.left;
                let wh = work.bottom - work.top;
                let _ = app_win.MoveAndResize(windows::Graphics::RectInt32 {
                    X: work.left + ((ww - pw) / 2).max(0),
                    Y: work.top + ((wh - ph) / 2).max(0),
                    Width: pw.min(ww),
                    Height: ph.min(wh),
                });
            }

            let existing_dir = detect_existing_install_dir();
            let ctrl = Arc::new(SetupController {
                win: win.clone(),
                hwnd_raw: hwnd.0 as usize,
                opts: Mutex::new(opts),
                existing_dir,
                error_msg: Mutex::new(None),
            });

            if auto_install {
                let cur = ctrl.opts.lock().unwrap().clone();
                match perform_install(&cur) {
                    Ok(rep) => ctrl.show_completed(rep)?,
                    Err(e) => {
                        *ctrl.error_msg.lock().unwrap() = Some(e);
                        ctrl.show_configure()?;
                    }
                }
            } else {
                ctrl.show_configure()?;
            }

            win.Activate()?;
            unsafe {
                SetForegroundWindow(hwnd.0);
            }
            Ok(())
        },
    )))));

    let res = Application::Start(&ApplicationInitializationCallback::new(move |_| {
        match XamlControlsXamlMetaDataProvider::new() {
            Ok(provider) => {
                let app = SetupXamlApp {
                    provider,
                    on_launch: launch_arc.clone(),
                };
                if let Err(e) = Application::compose(app) {
                    *slot_cb.lock().unwrap() = Some(format!("WinUI 3 Setup init failed: {e}"));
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

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.iter().any(|a| a == "--help" || a == "-h" || a == "/?") {
        unsafe {
            AttachConsole(ATTACH_PARENT_PROCESS);
        }
        println!(
            "BrowserPick Setup\n\n\
             Usage:\n  \
               browserpick-setup.exe [options]\n\n\
             Options:\n  \
               --silent                   Install silently without UI\n  \
               --dir <path>               Custom installation folder\n  \
               --no-start-menu            Skip Start Menu shortcut\n  \
               --desktop-shortcut         Create Desktop shortcut\n  \
               --no-register              Do not register in Default Apps\n  \
               --open-default-apps        Open Windows Default Apps after silent install\n  \
               --launch                   Launch BrowserPick after install"
        );
        return;
    }

    let (opts, silent, auto_install) = parse_cli_options(&args);
    if silent {
        unsafe {
            AttachConsole(ATTACH_PARENT_PROCESS);
            let _ = windows::Win32::System::Com::CoInitializeEx(
                None,
                windows::Win32::System::Com::COINIT_APARTMENTTHREADED,
            );
        }
        match perform_install(&opts) {
            Ok(rep) => {
                run_post_install_actions(&opts, &rep);
                println!("Installed BrowserPick to {}", rep.installed_exe.display());
            }
            Err(e) => {
                eprintln!("Install error: {e}");
                std::process::exit(1);
            }
        }
        return;
    }

    if let Err(err) = run_gui(opts, auto_install) {
        let w_t: Vec<u16> = "BrowserPick Setup Error"
            .encode_utf16()
            .chain(std::iter::once(0))
            .collect();
        let w_m: Vec<u16> = err.encode_utf16().chain(std::iter::once(0)).collect();
        unsafe {
            MessageBoxW(
                std::ptr::null_mut(),
                w_m.as_ptr(),
                w_t.as_ptr(),
                MB_OK | MB_ICONERROR,
            );
        }
        std::process::exit(1);
    }
}
