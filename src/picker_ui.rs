use crate::browsers::{BrowserEntry, launch_browser};
use crate::config::{AppConfig, DomainRule, extract_host};
use crate::winui_app::{
    WindowOptions, bring_to_foreground, configure_winui_window, copy_to_clipboard,
    extract_browser_writeable_bitmap, theme_attr, xml_escape,
};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use windows::System::VirtualKey;
use windows::Win32::Foundation::HWND;
use windows_core::{HSTRING, Interface, h};
use windows_sys::Win32::Foundation::{POINT, RECT};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
    GetAsyncKeyState, GetKeyState, VK_CONTROL, VK_LBUTTON, VK_RBUTTON, VK_SHIFT,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    GetCursorPos, GetForegroundWindow, GetWindowRect, SWP_NOACTIVATE, SWP_NOSIZE, SWP_NOZORDER,
    SetWindowPos,
};
use winui3::Microsoft::UI::Dispatching::{DispatcherQueue, DispatcherQueueTimer};
use winui3::Microsoft::UI::Input::{
    InputActivationListener, InputActivationState, InputLightDismissAction,
    InputNonClientPointerSource, NonClientRegionKind,
};
use winui3::Microsoft::UI::WindowId;
use winui3::Microsoft::UI::Xaml::Controls::{
    Button, HyperlinkButton, Image, StackPanel, TextBlock,
};
use winui3::Microsoft::UI::Xaml::Markup::XamlReader;
use winui3::Microsoft::UI::Xaml::{FocusState, FrameworkElement, UIElement, Visibility, Window};

#[derive(Default)]
struct DragState {
    active: bool,
    start_cursor: POINT,
    start_rect: RECT,
    last_cursor: POINT,
}

struct RowHandles {
    btn: Button,
    sel_bg: UIElement,
    accent_pill: UIElement,
}

struct LaunchContext {
    win: Window,
    browsers: Vec<BrowserEntry>,
    target_url: String,
    host: Option<String>,
    config: Mutex<AppConfig>,
    private_mode: AtomicBool,
    error_banner: UIElement,
    error_text: TextBlock,
}

fn is_key_down(vk: u16) -> bool {
    unsafe { (GetKeyState(vk as i32) as u16 & 0x8000) != 0 }
}

fn launch_selected(ctx: &LaunchContext, idx: usize, always_for_domain: bool) {
    let Some(browser) = ctx.browsers.get(idx) else {
        return;
    };
    let private_mode = ctx.private_mode.load(Ordering::Relaxed) || is_key_down(VK_SHIFT);
    if let Err(err) = launch_browser(browser, &ctx.target_url, private_mode) {
        let _ = ctx.error_text.SetText(&HSTRING::from(err));
        let _ = ctx.error_banner.SetVisibility(Visibility::Visible);
        return;
    }

    if let Ok(mut cfg) = ctx.config.lock() {
        cfg.last_used_browser = Some(browser.id.clone());
        if always_for_domain && let Some(host) = &ctx.host {
            cfg.domain_rules.insert(
                host.clone(),
                DomainRule {
                    browser_id: browser.id.clone(),
                    browser_name: browser.display_label(),
                    private_mode,
                },
            );
        }
        let _ = cfg.save();
    }

    let _ = ctx.win.Close();
}

fn append_section_header(
    panel: &StackPanel,
    title: &str,
    top_margin: i32,
) -> windows_core::Result<()> {
    let xaml = format!(
        r##"
        <TextBlock xmlns="http://schemas.microsoft.com/winfx/2006/xaml/presentation"
                   Text="{}"
                   FontSize="14"
                   FontWeight="Normal"
                   Margin="4,{top_margin},0,4"
                   Foreground="{{ThemeResource TextFillColorPrimaryBrush}}" />
    "##,
        xml_escape(title)
    );
    let el: UIElement = XamlReader::Load(&HSTRING::from(xaml))?.cast()?;
    panel.Children()?.Append(&el)?;
    Ok(())
}

pub fn show_picker_window<FSettings>(
    target_url: String,
    browsers: Vec<BrowserEntry>,
    config: AppConfig,
    exe_path: PathBuf,
    on_open_settings: FSettings,
) -> windows_core::Result<()>
where
    FSettings: Fn(PathBuf) -> windows_core::Result<()> + Send + Sync + 'static,
{
    let theme = config.theme;
    let host = extract_host(&target_url);

    // Order browsers so last_used (if any) sits first under "Default browser"
    let mut ordered = browsers;
    if let Some(last_id) = config.last_used_browser.as_deref() {
        let last_base = last_id.split("::").next().unwrap_or(last_id);
        let pos = ordered
            .iter()
            .position(|b| b.id.eq_ignore_ascii_case(last_id))
            .or_else(|| {
                ordered
                    .iter()
                    .position(|b| b.base_id.eq_ignore_ascii_case(last_base))
            });
        if let Some(pos) = pos
            && pos > 0
        {
            let item = ordered.remove(pos);
            ordered.insert(0, item);
        }
    }

    let title_text = if let Some(h) = &host {
        format!("Select a browser to open {h}")
    } else {
        "Select a browser to open this link".to_string()
    };
    let url_esc = xml_escape(&target_url);
    let title_esc = xml_escape(&title_text);
    let theme_s = theme_attr(theme);

    let visible_rows = ordered.len().clamp(1, 6);
    let section_count = if ordered.len() > 3 {
        3
    } else if ordered.len() > 1 {
        2
    } else {
        1
    };
    let win_w = 444.0;
    let win_h =
        (212.0 + (visible_rows as f32) * 48.0 + (section_count as f32) * 36.0).clamp(380.0, 620.0);

    let xaml = format!(
        r##"
        <Grid xmlns="http://schemas.microsoft.com/winfx/2006/xaml/presentation"
              xmlns:x="http://schemas.microsoft.com/winfx/2006/xaml"
              RequestedTheme="{theme_s}"
              Padding="0,0,0,20">
            <Grid.RowDefinitions>
                <RowDefinition Height="Auto" />
                <RowDefinition Height="*" />
                <RowDefinition Height="Auto" />
            </Grid.RowDefinitions>

            <!-- Edge-to-edge Draggable Header matching Windows 11 Open With -->
            <StackPanel x:Name="DragRegion" Grid.Row="0" Spacing="3" Padding="24,22,24,6" Background="Transparent">
                <TextBlock Text="{title_esc}"
                           FontSize="20"
                           FontWeight="SemiBold"
                           IsHitTestVisible="False"
                           TextTrimming="CharacterEllipsis"
                           TextWrapping="NoWrap" />
                <TextBlock Text="{url_esc}"
                           FontSize="12"
                           IsHitTestVisible="False"
                           Foreground="{{ThemeResource TextFillColorTertiaryBrush}}"
                           TextTrimming="CharacterEllipsis"
                           TextWrapping="NoWrap" />
            </StackPanel>

            <!-- Grouped Browser Rows -->
            <ScrollViewer Grid.Row="1" Margin="22,0,22,0" VerticalScrollBarVisibility="Auto">
                <StackPanel x:Name="BrowserListPanel" Spacing="2" Padding="0,0,2,4" />
            </ScrollViewer>

            <!-- Bottom Links + 50/50 Always / Just once Buttons -->
            <StackPanel Grid.Row="2" Spacing="12" Margin="22,8,22,0">
                <Border x:Name="ErrorBanner" Visibility="Collapsed" Background="#24EF4444" BorderBrush="#66EF4444" BorderThickness="1" CornerRadius="4" Padding="10,6">
                    <TextBlock x:Name="ErrorText" Foreground="#FCA5A5" FontSize="12" TextWrapping="Wrap" />
                </Border>

                <StackPanel Orientation="Horizontal" Spacing="16" Margin="2,0,0,0">
                    <HyperlinkButton x:Name="PrivateLink" Padding="0,2">
                        <TextBlock x:Name="PrivateLinkText" Text="Open in Private" FontSize="13.5" />
                    </HyperlinkButton>
                    <HyperlinkButton x:Name="CopyLink" Padding="0,2">
                        <TextBlock x:Name="CopyLinkText" Text="Copy link" FontSize="13.5" />
                    </HyperlinkButton>
                    <HyperlinkButton x:Name="SettingsLink" Padding="0,2">
                        <TextBlock Text="Settings" FontSize="13.5" />
                    </HyperlinkButton>
                </StackPanel>

                <Grid ColumnSpacing="8">
                    <Grid.ColumnDefinitions>
                        <ColumnDefinition Width="*" />
                        <ColumnDefinition Width="*" />
                    </Grid.ColumnDefinitions>
                    <Button x:Name="AlwaysBtn" Grid.Column="0" Content="Always"
                            HorizontalAlignment="Stretch" Height="34" CornerRadius="4" />
                    <Button x:Name="OnceBtn" Grid.Column="1" Content="Just once"
                            HorizontalAlignment="Stretch" Height="34" CornerRadius="4" />
                </Grid>
            </StackPanel>
        </Grid>
    "##
    );

    let is_popup = config.auto_close_on_blur;
    let closed_once = Arc::new(AtomicBool::new(false));
    let is_dragging = Arc::new(AtomicBool::new(false));
    let initial_fg = unsafe { GetForegroundWindow() } as usize;

    let win = Window::new()?;
    let root: FrameworkElement = XamlReader::Load(&HSTRING::from(xaml))?.cast()?;
    let (hwnd, app_win) = configure_winui_window(
        &win,
        WindowOptions {
            title: "Open with",
            width_dip: win_w,
            height_dip: win_h,
            always_on_top: is_popup,
            resizable: false,
            titlebar: None,
            theme,
            borderless_acrylic: true,
        },
    )?;
    if is_popup {
        let _ = app_win.SetIsShownInSwitchers(false);
    }
    if let Ok(nc) = InputNonClientPointerSource::GetForWindowId(WindowId {
        Value: hwnd.0 as u64,
    }) {
        let dpi = unsafe { windows_sys::Win32::UI::HiDpi::GetDpiForWindow(hwnd.0) as f32 };
        let scale = if dpi >= 96.0 { dpi / 96.0 } else { 1.0 };
        let cap_w = (win_w * scale).round() as i32;
        let cap_h = (82.0 * scale).round() as i32;
        let _ = nc.SetRegionRects(
            NonClientRegionKind::Caption,
            &[windows::Graphics::RectInt32 {
                X: 0,
                Y: 0,
                Width: cap_w,
                Height: cap_h,
            }],
        );
        let d_enter = is_dragging.clone();
        if let Ok(rev) = nc.EnteringMoveSize(move |_, _| {
            d_enter.store(true, Ordering::SeqCst);
            Ok(())
        }) {
            rev.forget();
        }
        let d_exit = is_dragging.clone();
        if let Ok(rev) = nc.ExitedMoveSize(move |_, _| {
            d_exit.store(false, Ordering::SeqCst);
            Ok(())
        }) {
            rev.forget();
        }
    }
    let hwnd_raw = hwnd.0 as usize;

    // Non-blocking pointer capture drag fallback on header (never blocks XAML PointerPressed)
    if let Ok(drag) = root.FindName(h!("DragRegion"))?.cast::<UIElement>() {
        let drag_state = Arc::new(Mutex::new(DragState::default()));
        {
            let st = drag_state.clone();
            let drag_c = drag.clone();
            let d_flag = is_dragging.clone();
            drag.PointerPressed(move |_, args| {
                let lbtn_down =
                    unsafe { (GetAsyncKeyState(VK_LBUTTON as i32) as u16 & 0x8000) != 0 };
                if !lbtn_down {
                    return Ok(());
                }
                if let Ok(a) = args.ok() {
                    if let Ok(ptr) = a.Pointer() {
                        let _ = drag_c.CapturePointer(&ptr);
                    }
                    let _ = a.SetHandled(true);
                }
                let mut cur = POINT::default();
                let mut rect = RECT::default();
                unsafe {
                    GetCursorPos(&mut cur);
                    GetWindowRect(hwnd_raw as _, &mut rect);
                }
                d_flag.store(true, Ordering::SeqCst);
                if let Ok(mut guard) = st.lock() {
                    guard.active = true;
                    guard.start_cursor = cur;
                    guard.last_cursor = cur;
                    guard.start_rect = rect;
                }
                Ok(())
            })?
            .forget();
        }
        {
            let st = drag_state.clone();
            let drag_c = drag.clone();
            let d_flag = is_dragging.clone();
            drag.PointerMoved(move |_, args| {
                let (active, new_x, new_y) = {
                    let Ok(mut guard) = st.lock() else {
                        return Ok(());
                    };
                    if !guard.active {
                        return Ok(());
                    }
                    let lbtn_down =
                        unsafe { (GetAsyncKeyState(VK_LBUTTON as i32) as u16 & 0x8000) != 0 };
                    if !lbtn_down {
                        guard.active = false;
                        d_flag.store(false, Ordering::SeqCst);
                        let _ = drag_c.ReleasePointerCaptures();
                        return Ok(());
                    }
                    let mut cur = POINT::default();
                    unsafe {
                        GetCursorPos(&mut cur);
                    }
                    if cur.x == guard.last_cursor.x && cur.y == guard.last_cursor.y {
                        return Ok(());
                    }
                    guard.last_cursor = cur;
                    let nx = guard.start_rect.left + (cur.x - guard.start_cursor.x);
                    let ny = guard.start_rect.top + (cur.y - guard.start_cursor.y);
                    (true, nx, ny)
                };
                if active {
                    if let Ok(a) = args.ok() {
                        let _ = a.SetHandled(true);
                    }
                    unsafe {
                        SetWindowPos(
                            hwnd_raw as _,
                            std::ptr::null_mut(),
                            new_x,
                            new_y,
                            0,
                            0,
                            SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE,
                        );
                    }
                }
                Ok(())
            })?
            .forget();
        }
        {
            let st = drag_state.clone();
            let drag_c = drag.clone();
            let d_flag = is_dragging.clone();
            drag.PointerReleased(move |_, _| {
                if let Ok(mut guard) = st.lock() {
                    guard.active = false;
                }
                d_flag.store(false, Ordering::SeqCst);
                let _ = drag_c.ReleasePointerCaptures();
                Ok(())
            })?
            .forget();
        }
        {
            let st = drag_state;
            let d_flag = is_dragging.clone();
            drag.PointerCaptureLost(move |_, _| {
                if let Ok(mut guard) = st.lock() {
                    guard.active = false;
                }
                d_flag.store(false, Ordering::SeqCst);
                Ok(())
            })?
            .forget();
        }
    }

    let list_panel: StackPanel = root.FindName(h!("BrowserListPanel"))?.cast()?;
    let private_link: HyperlinkButton = root.FindName(h!("PrivateLink"))?.cast()?;
    let private_link_txt: TextBlock = root.FindName(h!("PrivateLinkText"))?.cast()?;
    let copy_link: HyperlinkButton = root.FindName(h!("CopyLink"))?.cast()?;
    let copy_link_txt: TextBlock = root.FindName(h!("CopyLinkText"))?.cast()?;
    let settings_link: HyperlinkButton = root.FindName(h!("SettingsLink"))?.cast()?;
    let always_btn: Button = root.FindName(h!("AlwaysBtn"))?.cast()?;
    let once_btn: Button = root.FindName(h!("OnceBtn"))?.cast()?;
    let error_banner: UIElement = root.FindName(h!("ErrorBanner"))?.cast()?;
    let error_text: TextBlock = root.FindName(h!("ErrorText"))?.cast()?;

    if host.is_none() || ordered.is_empty() {
        let _ = always_btn.SetIsEnabled(false);
    }
    if ordered.is_empty() {
        let _ = once_btn.SetIsEnabled(false);
    }

    let ctx = Arc::new(LaunchContext {
        win: win.clone(),
        browsers: ordered,
        target_url,
        host,
        config: Mutex::new(config),
        private_mode: AtomicBool::new(false),
        error_banner,
        error_text,
    });
    let selected_idx = Arc::new(AtomicUsize::new(0));
    let row_handles: Arc<Mutex<Vec<RowHandles>>> = Arc::new(Mutex::new(Vec::new()));

    let update_selection_visual = {
        let handles = row_handles.clone();
        let sel = selected_idx.clone();
        move |new_idx: usize, focus_row: bool| {
            sel.store(new_idx, Ordering::Relaxed);
            let guard = handles.lock().unwrap();
            for (i, r) in guard.iter().enumerate() {
                let vis = if i == new_idx {
                    Visibility::Visible
                } else {
                    Visibility::Collapsed
                };
                let _ = r.sel_bg.SetVisibility(vis);
                let _ = r.accent_pill.SetVisibility(vis);
                if i == new_idx && focus_row {
                    let _ = r.btn.Focus(FocusState::Programmatic);
                }
            }
        }
    };

    if ctx.browsers.is_empty() {
        let empty_xaml = r##"
            <TextBlock xmlns="http://schemas.microsoft.com/winfx/2006/xaml/presentation"
                       Text="No visible browsers found. Open Settings below to manage detected browsers."
                       TextWrapping="Wrap" Margin="4,12"
                       Foreground="{ThemeResource TextFillColorSecondaryBrush}" />
        "##;
        let el: UIElement = XamlReader::Load(&HSTRING::from(empty_xaml))?.cast()?;
        list_panel.Children()?.Append(&el)?;
    } else {
        let has_default_label = ctx
            .config
            .lock()
            .ok()
            .and_then(|c| c.last_used_browser.clone())
            .is_some();

        for (idx, browser) in ctx.browsers.iter().enumerate() {
            if idx == 0 {
                append_section_header(
                    &list_panel,
                    if has_default_label {
                        "Default browser"
                    } else {
                        "Suggested browser"
                    },
                    6,
                )?;
            } else if idx == 1 {
                append_section_header(
                    &list_panel,
                    if ctx.browsers.len() <= 3 {
                        "Suggested browsers"
                    } else {
                        "Suggested apps"
                    },
                    12,
                )?;
            } else if idx == 3 && ctx.browsers.len() > 3 {
                append_section_header(&list_panel, "More options", 12)?;
            }

            let b_name = xml_escape(&browser.display_label());
            let row_xaml = format!(
                r##"
                <Button xmlns="http://schemas.microsoft.com/winfx/2006/xaml/presentation"
                        xmlns:x="http://schemas.microsoft.com/winfx/2006/xaml"
                        Background="Transparent"
                        BorderThickness="0"
                        Padding="0"
                        Margin="0"
                        Height="46"
                        CornerRadius="4"
                        UseSystemFocusVisuals="False"
                        HorizontalAlignment="Stretch"
                        HorizontalContentAlignment="Stretch"
                        VerticalContentAlignment="Stretch">
                    <Grid Height="46" VerticalAlignment="Stretch" HorizontalAlignment="Stretch">
                        <Border x:Name="SelBg" Visibility="Collapsed"
                                VerticalAlignment="Stretch" HorizontalAlignment="Stretch"
                                Background="{{ThemeResource SubtleFillColorSecondaryBrush}}"
                                CornerRadius="4" />
                        <Grid Padding="4,0,12,0" VerticalAlignment="Stretch">
                            <Grid.ColumnDefinitions>
                                <ColumnDefinition Width="15" />
                                <ColumnDefinition Width="38" />
                                <ColumnDefinition Width="*" />
                            </Grid.ColumnDefinitions>
                            <Border x:Name="AccentPill" Visibility="Collapsed"
                                    Grid.Column="0"
                                    Width="3" Height="16" CornerRadius="1.5"
                                    Background="{{ThemeResource AccentTextFillColorPrimaryBrush}}"
                                    HorizontalAlignment="Left" VerticalAlignment="Center" />
                            <Image x:Name="BrowserIcon" Grid.Column="1" Width="24" Height="24"
                                   HorizontalAlignment="Left" VerticalAlignment="Center" />
                            <TextBlock Grid.Column="2" Text="{b_name}" FontSize="14"
                                       VerticalAlignment="Center"
                                       TextTrimming="CharacterEllipsis" TextWrapping="NoWrap" />
                        </Grid>
                    </Grid>
                </Button>
            "##
            );

            let btn_fe: FrameworkElement = XamlReader::Load(&HSTRING::from(row_xaml))?.cast()?;
            if let Ok(img) = btn_fe.FindName(h!("BrowserIcon"))?.cast::<Image>()
                && let Some(wb) =
                    extract_browser_writeable_bitmap(&browser.icon_path, browser.icon_index, 36)
            {
                let _ = img.SetSource(&wb);
            }
            let sel_bg: UIElement = btn_fe.FindName(h!("SelBg"))?.cast()?;
            let accent_pill: UIElement = btn_fe.FindName(h!("AccentPill"))?.cast()?;
            let btn: Button = btn_fe.cast()?;

            // Click selects the row (just like Windows 11 Open With)
            {
                let upd = update_selection_visual.clone();
                btn.Click(move |_, _| {
                    upd(idx, false);
                    Ok(())
                })?
                .forget();
            }

            // Double-click launches immediately ("Just once")
            {
                let ctx_c = ctx.clone();
                btn.DoubleTapped(move |_, _| {
                    launch_selected(&ctx_c, idx, false);
                    Ok(())
                })?
                .forget();
            }

            row_handles.lock().unwrap().push(RowHandles {
                btn: btn.clone(),
                sel_bg,
                accent_pill,
            });
            list_panel.Children()?.Append(&btn.cast::<UIElement>()?)?;
        }

        update_selection_visual(0, false);
    }

    {
        let ctx_c = ctx.clone();
        let sel_c = selected_idx.clone();
        always_btn
            .Click(move |_, _| {
                launch_selected(&ctx_c, sel_c.load(Ordering::Relaxed), true);
                Ok(())
            })?
            .forget();
    }

    {
        let ctx_c = ctx.clone();
        let sel_c = selected_idx.clone();
        once_btn
            .Click(move |_, _| {
                launch_selected(&ctx_c, sel_c.load(Ordering::Relaxed), false);
                Ok(())
            })?
            .forget();
    }

    {
        let ctx_c = ctx.clone();
        let plt = private_link_txt.clone();
        private_link
            .Click(move |_, _| {
                let next = !ctx_c.private_mode.load(Ordering::Relaxed);
                ctx_c.private_mode.store(next, Ordering::Relaxed);
                let _ = plt.SetText(if next {
                    h!("Private mode: On")
                } else {
                    h!("Open in Private")
                });
                Ok(())
            })?
            .forget();
    }

    {
        let ctx_c = ctx.clone();
        let clt = copy_link_txt.clone();
        copy_link
            .Click(move |_, _| {
                if copy_to_clipboard(HWND(hwnd_raw as *mut _), &ctx_c.target_url) {
                    let _ = clt.SetText(h!("Copied!"));
                }
                Ok(())
            })?
            .forget();
    }

    {
        let win_c = win.clone();
        let exe_c = exe_path.clone();
        let cb = Arc::new(on_open_settings);
        let closed_c = closed_once.clone();
        settings_link
            .Click(move |_, _| {
                closed_c.store(true, Ordering::SeqCst);
                let _ = cb(exe_c.clone());
                let _ = win_c.Close();
                Ok(())
            })?
            .forget();
    }

    {
        let win_c = win.clone();
        let ctx_c = ctx.clone();
        let sel_c = selected_idx.clone();
        let plt = private_link_txt.clone();
        let clt = copy_link_txt.clone();
        let upd = update_selection_visual.clone();
        let ab = always_btn.clone();
        let ob = once_btn.clone();
        let closed_c = closed_once.clone();

        root.PreviewKeyDown(move |_, args| {
            let Ok(args) = args.ok() else {
                return Ok(());
            };
            let key = args.Key()?;
            let ctrl = is_key_down(VK_CONTROL);
            let shift = is_key_down(VK_SHIFT);

            let num_idx = match key {
                VirtualKey::Number1 | VirtualKey::NumberPad1 => Some(0),
                VirtualKey::Number2 | VirtualKey::NumberPad2 => Some(1),
                VirtualKey::Number3 | VirtualKey::NumberPad3 => Some(2),
                VirtualKey::Number4 | VirtualKey::NumberPad4 => Some(3),
                VirtualKey::Number5 | VirtualKey::NumberPad5 => Some(4),
                VirtualKey::Number6 | VirtualKey::NumberPad6 => Some(5),
                VirtualKey::Number7 | VirtualKey::NumberPad7 => Some(6),
                VirtualKey::Number8 | VirtualKey::NumberPad8 => Some(7),
                VirtualKey::Number9 | VirtualKey::NumberPad9 => Some(8),
                _ => None,
            };

            if let Some(idx) = num_idx {
                if idx < ctx_c.browsers.len() {
                    let _ = args.SetHandled(true);
                    launch_selected(&ctx_c, idx, false);
                }
                return Ok(());
            }

            match key {
                VirtualKey::Escape => {
                    let _ = args.SetHandled(true);
                    if !closed_c.swap(true, Ordering::SeqCst) {
                        let _ = win_c.Close();
                    }
                }
                VirtualKey::P => {
                    let _ = args.SetHandled(true);
                    let next = !ctx_c.private_mode.load(Ordering::Relaxed);
                    ctx_c.private_mode.store(next, Ordering::Relaxed);
                    let _ = plt.SetText(if next {
                        h!("Private mode: On")
                    } else {
                        h!("Open in Private")
                    });
                }
                VirtualKey::C if ctrl || !shift => {
                    if copy_to_clipboard(HWND(hwnd_raw as *mut _), &ctx_c.target_url) {
                        let _ = clt.SetText(h!("Copied!"));
                    }
                    let _ = args.SetHandled(true);
                }
                VirtualKey::Up => {
                    let len = ctx_c.browsers.len();
                    if len > 0 {
                        let cur = sel_c.load(Ordering::Relaxed);
                        let next = if cur == 0 { len - 1 } else { cur - 1 };
                        upd(next, true);
                        let _ = args.SetHandled(true);
                    }
                }
                VirtualKey::Down => {
                    let len = ctx_c.browsers.len();
                    if len > 0 {
                        let next = (sel_c.load(Ordering::Relaxed) + 1) % len;
                        upd(next, true);
                        let _ = args.SetHandled(true);
                    }
                }
                VirtualKey::Enter => {
                    let idx = sel_c.load(Ordering::Relaxed);
                    if idx < ctx_c.browsers.len() {
                        let ab_state = ab.FocusState().unwrap_or(FocusState::Unfocused);
                        let ob_state = ob.FocusState().unwrap_or(FocusState::Unfocused);
                        if ab_state == FocusState::Unfocused && ob_state == FocusState::Unfocused {
                            let _ = args.SetHandled(true);
                            launch_selected(&ctx_c, idx, false);
                        }
                    }
                }
                _ => {}
            }
            Ok(())
        })?
        .forget();
    }

    {
        let handles = row_handles.clone();
        root.Loaded(move |_, _| {
            if let Some(first) = handles.lock().unwrap().first() {
                let _ = first.btn.Focus(FocusState::Programmatic);
            }
            Ok(())
        })?
        .forget();
    }

    let timer_slot: Arc<Mutex<Option<DispatcherQueueTimer>>> = Arc::new(Mutex::new(None));
    {
        let closed_c = closed_once.clone();
        let timer_c = timer_slot.clone();
        win.Closed(move |_, _| {
            closed_c.store(true, Ordering::SeqCst);
            if let Ok(guard) = timer_c.lock()
                && let Some(t) = guard.as_ref()
            {
                let _ = t.Stop();
            }
            Ok(())
        })?
        .forget();
    }

    let auto_close = ctx
        .config
        .lock()
        .map(|c| c.auto_close_on_blur)
        .unwrap_or(true);
    if auto_close {
        let was_focused = Arc::new(AtomicBool::new(false));
        let launched_at = Instant::now();
        let init_mouse_down = unsafe {
            ((GetAsyncKeyState(VK_LBUTTON as i32) as u16 & 0x8000) != 0)
                || ((GetAsyncKeyState(VK_RBUTTON as i32) as u16 & 0x8000) != 0)
        };
        let prev_mouse_down = Arc::new(AtomicBool::new(init_mouse_down));

        let close_popup = {
            let win_c = win.clone();
            let closed_c = closed_once.clone();
            let timer_c = timer_slot.clone();
            move || {
                if !closed_c.swap(true, Ordering::SeqCst) {
                    if let Ok(guard) = timer_c.lock()
                        && let Some(t) = guard.as_ref()
                    {
                        let _ = t.Stop();
                    }
                    let _ = win_c.Close();
                }
            }
        };

        // 1) Top-level WinUI Window activation loss
        {
            let was_c = was_focused.clone();
            let drag_c = is_dragging.clone();
            let close_c = close_popup.clone();
            win.Activated(move |_, _| {
                let fg = unsafe { GetForegroundWindow() } as usize;
                if fg == hwnd_raw {
                    was_c.store(true, Ordering::SeqCst);
                    return Ok(());
                }
                if fg != 0
                    && !drag_c.load(Ordering::SeqCst)
                    && (was_c.load(Ordering::SeqCst)
                        || (fg != initial_fg
                            && launched_at.elapsed() >= Duration::from_millis(200)))
                {
                    close_c();
                }
                Ok(())
            })?
            .forget();
        }

        // 2) WinUI InputActivationListener (tracks WindowId focus across XAML islands)
        if let Ok(act_listener) = InputActivationListener::GetForWindowId(WindowId {
            Value: hwnd.0 as u64,
        }) {
            let was_c = was_focused.clone();
            let drag_c = is_dragging.clone();
            let close_c = close_popup.clone();
            if let Ok(rev) = act_listener.InputActivationChanged(move |sender, _| {
                let Some(listener) = sender.ok().ok() else {
                    return Ok(());
                };
                match listener.State() {
                    Ok(InputActivationState::Activated) => {
                        was_c.store(true, Ordering::SeqCst);
                    }
                    Ok(InputActivationState::Deactivated)
                        if !drag_c.load(Ordering::SeqCst)
                            && (was_c.load(Ordering::SeqCst)
                                || launched_at.elapsed() >= Duration::from_millis(200)) =>
                    {
                        close_c();
                    }
                    _ => {}
                }
                Ok(())
            }) {
                rev.forget();
            }
        }

        // 3) Native Windows App SDK popup light-dismiss action
        if let Ok(light_dismiss) = InputLightDismissAction::GetForWindowId(WindowId {
            Value: hwnd.0 as u64,
        }) {
            let drag_c = is_dragging.clone();
            let close_c = close_popup.clone();
            if let Ok(rev) = light_dismiss.Dismissed(move |_, _| {
                if drag_c.load(Ordering::SeqCst)
                    || launched_at.elapsed() < Duration::from_millis(200)
                {
                    return Ok(());
                }
                let mut pt = POINT::default();
                let mut rect = RECT::default();
                let (fg, inside) = unsafe {
                    GetCursorPos(&mut pt);
                    GetWindowRect(hwnd_raw as _, &mut rect);
                    let fg = GetForegroundWindow() as usize;
                    let inside = pt.x >= rect.left
                        && pt.x < rect.right
                        && pt.y >= rect.top
                        && pt.y < rect.bottom;
                    (fg, inside)
                };
                if !inside || (fg != 0 && fg != hwnd_raw) {
                    close_c();
                }
                Ok(())
            }) {
                rev.forget();
            }
        }

        // 4) Failsafe lightweight timer: handles Windows foreground-lock cases where another window
        //    already kept foreground behind the popup and the user taps back onto it.
        if let Ok(dq) = DispatcherQueue::GetForCurrentThread()
            && let Ok(timer) = dq.CreateTimer()
        {
            let _ = timer.SetInterval(windows_time::TimeSpan { duration: 500_000 }); // 50ms in 100ns units
            let _ = timer.SetIsRepeating(true);
            if let Ok(mut guard) = timer_slot.lock() {
                *guard = Some(timer.clone());
            }
            let was_c = was_focused;
            let drag_c = is_dragging;
            let prev_btn_c = prev_mouse_down;
            let closed_c = closed_once;
            let close_c = close_popup;
            if let Ok(rev) = timer.Tick(move |t, _| {
                if closed_c.load(Ordering::SeqCst) {
                    if let Ok(t_ref) = t.ok() {
                        let _ = t_ref.Stop();
                    }
                    return Ok(());
                }
                if drag_c.load(Ordering::SeqCst) {
                    return Ok(());
                }
                let fg = unsafe { GetForegroundWindow() } as usize;
                if fg == hwnd_raw {
                    was_c.store(true, Ordering::SeqCst);
                } else if fg != 0
                    && (was_c.load(Ordering::SeqCst)
                        || (initial_fg != 0
                            && fg != initial_fg
                            && launched_at.elapsed() >= Duration::from_millis(200)))
                {
                    close_c();
                    return Ok(());
                }

                let down = unsafe {
                    ((GetAsyncKeyState(VK_LBUTTON as i32) as u16 & 0x8000) != 0)
                        || ((GetAsyncKeyState(VK_RBUTTON as i32) as u16 & 0x8000) != 0)
                };
                let prev = prev_btn_c.swap(down, Ordering::SeqCst);
                if down && !prev && launched_at.elapsed() >= Duration::from_millis(200) {
                    let mut pt = POINT::default();
                    let mut rect = RECT::default();
                    let outside = unsafe {
                        GetCursorPos(&mut pt);
                        GetWindowRect(hwnd_raw as _, &mut rect) != 0
                            && (pt.x < rect.left
                                || pt.x >= rect.right
                                || pt.y < rect.top
                                || pt.y >= rect.bottom)
                    };
                    if outside {
                        close_c();
                    }
                }
                Ok(())
            }) {
                rev.forget();
            }
            let _ = timer.Start();
        }
    }

    win.SetContent(&root.cast::<UIElement>()?)?;
    win.Activate()?;
    bring_to_foreground(hwnd);
    Ok(())
}
