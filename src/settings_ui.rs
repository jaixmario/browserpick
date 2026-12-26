use crate::browsers::{discover_browsers, launch_browser};
use crate::config::{AppConfig, ThemeMode};
use crate::registry::{
    get_registration_status, open_default_apps_settings, register_app, unregister_app,
};
use crate::winui_app::{
    WindowOptions, bring_to_foreground, configure_winui_window, extract_browser_writeable_bitmap,
    theme_attr, titlebar_theme, xml_escape,
};
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use windows_core::{HSTRING, Interface, h};
use winui3::Microsoft::UI::Windowing::AppWindow;
use winui3::Microsoft::UI::Xaml::Controls::Primitives::ToggleButton;
use winui3::Microsoft::UI::Xaml::Controls::{Button, CheckBox, ComboBox, Image, StackPanel};
use winui3::Microsoft::UI::Xaml::Markup::XamlReader;
use winui3::Microsoft::UI::Xaml::{FrameworkElement, UIElement, Window};

struct SettingsController {
    win: Window,
    app_win: AppWindow,
    exe_path: PathBuf,
    config: Mutex<AppConfig>,
    toast_msg: Mutex<Option<(String, bool)>>,
    last_status_key: Mutex<String>,
}

impl SettingsController {
    fn render(self: &Arc<Self>) -> windows_core::Result<()> {
        let cfg = self.config.lock().unwrap().clone();
        let status = get_registration_status(&self.exe_path);
        *self.last_status_key.lock().unwrap() = format!(
            "{}:{}:{}:{}",
            status.is_registered,
            status.registered_exe_matches,
            status.is_default_http,
            status.is_default_https
        );
        let browsers = discover_browsers(&cfg, true);

        let (st_title, st_desc, st_bg, st_fg, st_glyph) = if status.is_fully_default() {
            (
                "Active Default Browser".to_string(),
                "BrowserPick handles http, https, and HTML links across Windows.".to_string(),
                "#1F10B981",
                "#34D399",
                "&#xE73E;",
            )
        } else if status.is_registered && !status.registered_exe_matches {
            (
                "Registration Path Outdated".to_string(),
                "Binary location changed since last registration. Click below to update."
                    .to_string(),
                "#26F59E0B",
                "#FBBF24",
                "&#xE7BA;",
            )
        } else if status.is_partially_default() {
            (
                "Partially Default (HTTP or HTTPS)".to_string(),
                "Only HTTP or HTTPS is assigned to BrowserPick. Open Default Apps to set both."
                    .to_string(),
                "#26F59E0B",
                "#FBBF24",
                "&#xE7BA;",
            )
        } else if status.is_registered {
            let current = status
                .https_prog_id
                .as_deref()
                .or(status.http_prog_id.as_deref())
                .unwrap_or("Another browser");
            (
                "Registered — Not Set as Default".to_string(),
                format!(
                    "Current HTTPS handler: {current}. Open Default Apps and click 'Set default'."
                ),
                "#26F59E0B",
                "#FBBF24",
                "&#xE946;",
            )
        } else {
            (
                "Not Registered Yet".to_string(),
                "Register BrowserPick in Windows (no admin needed) and pick it in Default Apps."
                    .to_string(),
                "#1864748B",
                "#94A3B8",
                "&#xE946;",
            )
        };

        let primary_label = if status.is_registered && status.registered_exe_matches {
            "Open Windows Default Apps"
        } else {
            "Register &amp; Open Default Apps"
        };
        let unreg_vis = if status.is_registered {
            "Visible"
        } else {
            "Collapsed"
        };
        let exe_esc = xml_escape(&format!("Binary: {}", self.exe_path.display()));
        let theme_s = theme_attr(cfg.theme);

        let toast_html = if let Some((msg, is_err)) = &*self.toast_msg.lock().unwrap() {
            let (bg, fg) = if *is_err {
                ("#24EF4444", "#FCA5A5")
            } else {
                ("#1F10B981", "#34D399")
            };
            format!(
                r##"<Border Background="{bg}" CornerRadius="6" Padding="12,8" Margin="0,0,0,4">
                       <TextBlock Text="{}" Foreground="{fg}" TextWrapping="Wrap" />
                   </Border>"##,
                xml_escape(msg)
            )
        } else {
            String::new()
        };

        let xaml = format!(
            r##"
            <Grid xmlns="http://schemas.microsoft.com/winfx/2006/xaml/presentation"
                  xmlns:x="http://schemas.microsoft.com/winfx/2006/xaml"
                  RequestedTheme="{theme_s}">
                <Grid.RowDefinitions>
                    <RowDefinition Height="42" />
                    <RowDefinition Height="*" />
                </Grid.RowDefinitions>

                <Grid x:Name="TitleBarRegion" Grid.Row="0" Background="Transparent" Padding="18,0">
                    <StackPanel Orientation="Horizontal" Spacing="8" VerticalAlignment="Center">
                        <FontIcon Glyph="&#xE774;" FontSize="15" Foreground="{{ThemeResource AccentTextFillColorPrimaryBrush}}" />
                        <TextBlock Text="BrowserPick — Setup &amp; Settings" Style="{{ThemeResource BodyStrongTextBlockStyle}}" VerticalAlignment="Center" />
                    </StackPanel>
                </Grid>

                <ScrollViewer Grid.Row="1" VerticalScrollBarVisibility="Auto">
                    <StackPanel Spacing="16" Padding="20,10,20,24">
                        {toast_html}

                        <Border Background="{{ThemeResource CardBackgroundFillColorDefaultBrush}}"
                                BorderBrush="{{ThemeResource CardStrokeColorDefaultBrush}}"
                                BorderThickness="1" CornerRadius="8" Padding="16">
                            <StackPanel Spacing="12">
                                <Grid ColumnSpacing="8">
                                    <Grid.ColumnDefinitions>
                                        <ColumnDefinition Width="*" />
                                        <ColumnDefinition Width="Auto" />
                                    </Grid.ColumnDefinitions>
                                    <Border Grid.Column="0" Background="{st_bg}" CornerRadius="6" Padding="10,6" HorizontalAlignment="Left">
                                        <StackPanel Orientation="Horizontal" Spacing="8">
                                            <FontIcon Glyph="{st_glyph}" FontSize="14" Foreground="{st_fg}" />
                                            <TextBlock Text="{}" FontWeight="SemiBold" Foreground="{st_fg}" VerticalAlignment="Center" />
                                        </StackPanel>
                                    </Border>
                                    <Button x:Name="RefreshBtn" Grid.Column="1" VerticalAlignment="Center">
                                        <StackPanel Orientation="Horizontal" Spacing="6">
                                            <FontIcon Glyph="&#xE72C;" FontSize="13" />
                                            <TextBlock Text="Refresh" />
                                        </StackPanel>
                                    </Button>
                                </Grid>

                                <TextBlock Text="{}" TextWrapping="Wrap" Foreground="{{ThemeResource TextFillColorSecondaryBrush}}" />
                                <TextBlock Text="{exe_esc}" FontFamily="Consolas" FontSize="11.5" Foreground="{{ThemeResource TextFillColorTertiaryBrush}}" TextTrimming="CharacterEllipsis" TextWrapping="NoWrap" />

                                <StackPanel Orientation="Horizontal" Spacing="8">
                                    <Button x:Name="RegisterBtn" Content="{primary_label}" Style="{{ThemeResource AccentButtonStyle}}" />
                                    <Button x:Name="TestPickerBtn" Content="Test Picker" />
                                    <Button x:Name="UnregisterBtn" Content="Unregister" Visibility="{unreg_vis}" />
                                </StackPanel>
                            </StackPanel>
                        </Border>

                        <TextBlock Text="Preferences" Style="{{ThemeResource SubtitleTextBlockStyle}}" />
                        <Border Background="{{ThemeResource CardBackgroundFillColorDefaultBrush}}"
                                BorderBrush="{{ThemeResource CardStrokeColorDefaultBrush}}"
                                BorderThickness="1" CornerRadius="8" Padding="16">
                            <StackPanel Spacing="10">
                                <ComboBox x:Name="ThemeCombo" Header="Appearance" Width="200">
                                    <ComboBoxItem Content="System default" />
                                    <ComboBoxItem Content="Dark" />
                                    <ComboBoxItem Content="Light" />
                                </ComboBox>
                                <CheckBox x:Name="ProfilesCheck" Content="Show browser profiles when multiple exist" />
                                <TextBlock Text="When unchecked, multi-profile browsers open like Windows system links (active window if open, else default)."
                                           FontSize="12" Margin="28,-6,0,2"
                                           Foreground="{{ThemeResource TextFillColorSecondaryBrush}}"
                                           TextWrapping="Wrap" />
                                <CheckBox x:Name="LegacyCheck" Content="Show legacy Internet Explorer" />
                                <CheckBox x:Name="AutoCloseCheck" Content="Auto-close link picker when clicking outside" />
                            </StackPanel>
                        </Border>

                        <TextBlock Text="Detected Browsers ({})" Style="{{ThemeResource SubtitleTextBlockStyle}}" />
                        <StackPanel x:Name="BrowsersPanel" Spacing="6" />

                        <TextBlock Text="Domain Routing Rules ({})" Style="{{ThemeResource SubtitleTextBlockStyle}}" />
                        <StackPanel x:Name="RulesPanel" Spacing="6" />

                        <Grid Margin="0,4,0,0">
                            <HyperlinkButton Content="BrowserPick • by jaideep (@jaixmario)"
                                             NavigateUri="https://github.com/jaixmario/browserpick"
                                             FontSize="12" Padding="2,4" />
                        </Grid>
                    </StackPanel>
                </ScrollViewer>
            </Grid>
        "##,
            xml_escape(&st_title),
            xml_escape(&st_desc),
            browsers.len(),
            cfg.domain_rules.len(),
        );

        let root: FrameworkElement = XamlReader::Load(&HSTRING::from(xaml))?.cast()?;
        if let Ok(tb_el) = root.FindName(h!("TitleBarRegion"))?.cast::<UIElement>() {
            let _ = self.win.SetExtendsContentIntoTitleBar(true);
            let _ = self.win.SetTitleBar(&tb_el);
        }
        if let Ok(tb) = self.app_win.TitleBar() {
            let _ = tb.SetPreferredTheme(titlebar_theme(cfg.theme));
        }

        if let Ok(btn) = root.FindName(h!("RegisterBtn"))?.cast::<Button>() {
            let me = self.clone();
            btn.Click(move |_, _| {
                match register_app(&me.exe_path) {
                    Ok(()) => {
                        open_default_apps_settings();
                        *me.toast_msg.lock().unwrap() = Some((
                            "Registered! Click 'Set default' in Windows Settings, then switch back here."
                                .to_string(),
                            false,
                        ));
                    }
                    Err(e) => {
                        *me.toast_msg.lock().unwrap() = Some((e, true));
                    }
                }
                let _ = me.render();
                Ok(())
            })?
            .forget();
        }

        if let Ok(btn) = root.FindName(h!("TestPickerBtn"))?.cast::<Button>() {
            let exe = self.exe_path.clone();
            btn.Click(move |_, _| {
                let _ = Command::new(&exe)
                    .arg("--picker")
                    .arg("https://github.com/jaixmario/browserpick")
                    .stdin(Stdio::null())
                    .stdout(Stdio::null())
                    .stderr(Stdio::null())
                    .spawn();
                Ok(())
            })?
            .forget();
        }

        if let Ok(btn) = root.FindName(h!("RefreshBtn"))?.cast::<Button>() {
            let me = self.clone();
            btn.Click(move |_, _| {
                *me.toast_msg.lock().unwrap() = Some((
                    "Refreshed default browser status and installed browsers.".to_string(),
                    false,
                ));
                let _ = me.render();
                Ok(())
            })?
            .forget();
        }

        if let Ok(btn) = root.FindName(h!("UnregisterBtn"))?.cast::<Button>() {
            let me = self.clone();
            btn.Click(move |_, _| {
                match unregister_app() {
                    Ok(()) => {
                        *me.toast_msg.lock().unwrap() = Some((
                            "Removed BrowserPick registration from Windows.".to_string(),
                            false,
                        ));
                    }
                    Err(e) => {
                        *me.toast_msg.lock().unwrap() = Some((e, true));
                    }
                }
                let _ = me.render();
                Ok(())
            })?
            .forget();
        }

        if let Ok(combo) = root.FindName(h!("ThemeCombo"))?.cast::<ComboBox>() {
            let idx = match cfg.theme {
                ThemeMode::System => 0,
                ThemeMode::Dark => 1,
                ThemeMode::Light => 2,
            };
            let _ = combo.SetSelectedIndex(idx);
            let me = self.clone();
            combo
                .SelectionChanged(move |sender, _| {
                    if let Ok(s) = sender.ok()
                        && let Ok(cb) = s.cast::<ComboBox>()
                    {
                        let new_theme = match cb.SelectedIndex().unwrap_or(0) {
                            1 => ThemeMode::Dark,
                            2 => ThemeMode::Light,
                            _ => ThemeMode::System,
                        };
                        let changed = {
                            let mut c = me.config.lock().unwrap();
                            if c.theme != new_theme {
                                c.theme = new_theme;
                                let _ = c.save();
                                true
                            } else {
                                false
                            }
                        };
                        if changed {
                            let _ = me.render();
                        }
                    }
                    Ok(())
                })?
                .forget();
        }

        if let Ok(chk) = root.FindName(h!("ProfilesCheck"))?.cast::<CheckBox>() {
            let _ = chk.SetIsChecked(Some(cfg.show_profiles));
            let me = self.clone();
            chk.Checked(move |_, _| {
                {
                    let mut c = me.config.lock().unwrap();
                    c.show_profiles = true;
                    let _ = c.save();
                }
                let _ = me.render();
                Ok(())
            })?
            .forget();
            let me2 = self.clone();
            chk.Unchecked(move |_, _| {
                {
                    let mut c = me2.config.lock().unwrap();
                    c.show_profiles = false;
                    let _ = c.save();
                }
                let _ = me2.render();
                Ok(())
            })?
            .forget();
        }

        if let Ok(chk) = root.FindName(h!("LegacyCheck"))?.cast::<CheckBox>() {
            let _ = chk.SetIsChecked(Some(cfg.show_legacy_browsers));
            let me = self.clone();
            chk.Checked(move |_, _| {
                {
                    let mut c = me.config.lock().unwrap();
                    c.show_legacy_browsers = true;
                    let _ = c.save();
                }
                let _ = me.render();
                Ok(())
            })?
            .forget();
            let me2 = self.clone();
            chk.Unchecked(move |_, _| {
                {
                    let mut c = me2.config.lock().unwrap();
                    c.show_legacy_browsers = false;
                    let _ = c.save();
                }
                let _ = me2.render();
                Ok(())
            })?
            .forget();
        }

        if let Ok(chk) = root.FindName(h!("AutoCloseCheck"))?.cast::<CheckBox>() {
            let _ = chk.SetIsChecked(Some(cfg.auto_close_on_blur));
            let me = self.clone();
            chk.Checked(move |_, _| {
                let mut c = me.config.lock().unwrap();
                c.auto_close_on_blur = true;
                let _ = c.save();
                Ok(())
            })?
            .forget();
            let me2 = self.clone();
            chk.Unchecked(move |_, _| {
                let mut c = me2.config.lock().unwrap();
                c.auto_close_on_blur = false;
                let _ = c.save();
                Ok(())
            })?
            .forget();
        }

        if let Ok(panel) = root.FindName(h!("BrowsersPanel"))?.cast::<StackPanel>() {
            if browsers.is_empty() {
                let empty_xaml = r##"
                    <Border xmlns="http://schemas.microsoft.com/winfx/2006/xaml/presentation"
                            Background="{ThemeResource CardBackgroundFillColorDefaultBrush}"
                            BorderBrush="{ThemeResource CardStrokeColorDefaultBrush}"
                            BorderThickness="1" CornerRadius="8" Padding="14">
                        <TextBlock Text="No browsers detected on this machine." Foreground="{ThemeResource TextFillColorSecondaryBrush}" />
                    </Border>
                "##;
                let el: UIElement = XamlReader::Load(&HSTRING::from(empty_xaml))?.cast()?;
                panel.Children()?.Append(&el)?;
            } else {
                for browser in browsers {
                    let legacy_off = browser.is_legacy && !cfg.show_legacy_browsers;
                    let hidden = cfg.is_browser_hidden(&browser.id) || legacy_off;
                    let vis_label = if legacy_off {
                        "Legacy Off"
                    } else if hidden {
                        "Hidden"
                    } else {
                        "Visible"
                    };
                    let opacity = if hidden { "0.55" } else { "1.0" };
                    let b_name = xml_escape(&browser.display_label());
                    let b_path = xml_escape(&format!(
                        "{} • {}",
                        browser.source,
                        browser.exe_path.display()
                    ));

                    let row_xaml = format!(
                        r##"
                        <Border xmlns="http://schemas.microsoft.com/winfx/2006/xaml/presentation"
                                xmlns:x="http://schemas.microsoft.com/winfx/2006/xaml"
                                Background="{{ThemeResource CardBackgroundFillColorDefaultBrush}}"
                                BorderBrush="{{ThemeResource CardStrokeColorDefaultBrush}}"
                                BorderThickness="1" CornerRadius="8" Padding="12,8" Opacity="{opacity}">
                            <Grid ColumnSpacing="10">
                                <Grid.ColumnDefinitions>
                                    <ColumnDefinition Width="28" />
                                    <ColumnDefinition Width="*" />
                                    <ColumnDefinition Width="Auto" />
                                    <ColumnDefinition Width="Auto" />
                                </Grid.ColumnDefinitions>
                                <Image x:Name="IconImg" Grid.Column="0" Width="28" Height="28" VerticalAlignment="Center" />
                                <StackPanel Grid.Column="1" VerticalAlignment="Center" Spacing="1">
                                    <TextBlock Text="{b_name}" Style="{{ThemeResource BodyStrongTextBlockStyle}}" TextTrimming="CharacterEllipsis" TextWrapping="NoWrap" />
                                    <TextBlock Text="{b_path}" Style="{{ThemeResource CaptionTextBlockStyle}}" Foreground="{{ThemeResource TextFillColorSecondaryBrush}}" TextTrimming="CharacterEllipsis" TextWrapping="NoWrap" />
                                </StackPanel>
                                <ToggleButton x:Name="VisToggle" Grid.Column="2" Content="{vis_label}" MinWidth="84" VerticalAlignment="Center" />
                                <Button x:Name="OpenBtn" Grid.Column="3" Content="Open" VerticalAlignment="Center" />
                            </Grid>
                        </Border>
                    "##
                    );

                    let row_fe: FrameworkElement =
                        XamlReader::Load(&HSTRING::from(row_xaml))?.cast()?;
                    if let Ok(img) = row_fe.FindName(h!("IconImg"))?.cast::<Image>()
                        && let Some(wb) = extract_browser_writeable_bitmap(
                            &browser.icon_path,
                            browser.icon_index,
                            40,
                        )
                    {
                        let _ = img.SetSource(&wb);
                    }

                    if let Ok(vt) = row_fe.FindName(h!("VisToggle"))?.cast::<ToggleButton>() {
                        let _ = vt.SetIsChecked(Some(!hidden));
                        let me = self.clone();
                        let b_id = browser.id.clone();
                        vt.Click(move |_, _| {
                            {
                                let mut c = me.config.lock().unwrap();
                                if legacy_off {
                                    c.show_legacy_browsers = true;
                                } else {
                                    let cur = c.is_browser_hidden(&b_id);
                                    c.set_browser_hidden(&b_id, !cur);
                                }
                                let _ = c.save();
                            }
                            let _ = me.render();
                            Ok(())
                        })?
                        .forget();
                    }

                    if let Ok(ob) = row_fe.FindName(h!("OpenBtn"))?.cast::<Button>() {
                        let me = self.clone();
                        let b_clone = browser.clone();
                        ob.Click(move |_, _| {
                            if let Err(e) = launch_browser(
                                &b_clone,
                                "https://github.com/jaixmario/browserpick",
                                false,
                            ) {
                                *me.toast_msg.lock().unwrap() = Some((e, true));
                                let _ = me.render();
                            }
                            Ok(())
                        })?
                        .forget();
                    }

                    panel.Children()?.Append(&row_fe.cast::<UIElement>()?)?;
                }
            }
        }

        if let Ok(panel) = root.FindName(h!("RulesPanel"))?.cast::<StackPanel>() {
            if cfg.domain_rules.is_empty() {
                let empty_xaml = r##"
                    <Border xmlns="http://schemas.microsoft.com/winfx/2006/xaml/presentation"
                            Background="{ThemeResource CardBackgroundFillColorDefaultBrush}"
                            BorderBrush="{ThemeResource CardStrokeColorDefaultBrush}"
                            BorderThickness="1" CornerRadius="8" Padding="14">
                        <TextBlock Text="No automatic rules yet. Click 'Always' in the link picker to add one."
                                   TextWrapping="Wrap"
                                   Foreground="{ThemeResource TextFillColorSecondaryBrush}" />
                    </Border>
                "##;
                let el: UIElement = XamlReader::Load(&HSTRING::from(empty_xaml))?.cast()?;
                panel.Children()?.Append(&el)?;
            } else {
                for (domain, rule) in cfg.domain_rules {
                    let desc = xml_escape(&if rule.private_mode {
                        format!("{domain}  →  {} (Private)", rule.browser_name)
                    } else {
                        format!("{domain}  →  {}", rule.browser_name)
                    });
                    let row_xaml = format!(
                        r##"
                        <Border xmlns="http://schemas.microsoft.com/winfx/2006/xaml/presentation"
                                xmlns:x="http://schemas.microsoft.com/winfx/2006/xaml"
                                Background="{{ThemeResource CardBackgroundFillColorDefaultBrush}}"
                                BorderBrush="{{ThemeResource CardStrokeColorDefaultBrush}}"
                                BorderThickness="1" CornerRadius="8" Padding="12,8">
                            <Grid ColumnSpacing="10">
                                <Grid.ColumnDefinitions>
                                    <ColumnDefinition Width="*" />
                                    <ColumnDefinition Width="Auto" />
                                </Grid.ColumnDefinitions>
                                <TextBlock Grid.Column="0" Text="{desc}" VerticalAlignment="Center" TextTrimming="CharacterEllipsis" />
                                <Button x:Name="RemoveBtn" Grid.Column="1" Content="Remove" />
                            </Grid>
                        </Border>
                    "##
                    );
                    let row_fe: FrameworkElement =
                        XamlReader::Load(&HSTRING::from(row_xaml))?.cast()?;
                    if let Ok(rb) = row_fe.FindName(h!("RemoveBtn"))?.cast::<Button>() {
                        let me = self.clone();
                        let d_key = domain.clone();
                        rb.Click(move |_, _| {
                            {
                                let mut c = me.config.lock().unwrap();
                                c.domain_rules.remove(&d_key);
                                let _ = c.save();
                            }
                            let _ = me.render();
                            Ok(())
                        })?
                        .forget();
                    }
                    panel.Children()?.Append(&row_fe.cast::<UIElement>()?)?;
                }
            }
        }

        self.win.SetContent(&root.cast::<UIElement>()?)?;
        Ok(())
    }
}

pub fn show_settings_window(exe_path: PathBuf) -> windows_core::Result<()> {
    let config = AppConfig::load();
    let theme = config.theme;
    let win = Window::new()?;
    let (hwnd, app_win) = configure_winui_window(
        &win,
        WindowOptions {
            title: "BrowserPick — Setup & Settings",
            width_dip: 680.0,
            height_dip: 740.0,
            always_on_top: false,
            resizable: true,
            titlebar: None,
            theme,
            borderless_acrylic: false,
        },
    )?;

    let ctrl = Arc::new(SettingsController {
        win: win.clone(),
        app_win,
        exe_path,
        config: Mutex::new(config),
        toast_msg: Mutex::new(None),
        last_status_key: Mutex::new(String::new()),
    });
    ctrl.render()?;

    let was_activated = Arc::new(AtomicBool::new(false));
    {
        let ctrl_c = ctrl.clone();
        let was_c = was_activated.clone();
        win.Activated(move |_, _| {
            if was_c.swap(true, Ordering::SeqCst) {
                let st = get_registration_status(&ctrl_c.exe_path);
                let key = format!(
                    "{}:{}:{}:{}",
                    st.is_registered,
                    st.registered_exe_matches,
                    st.is_default_http,
                    st.is_default_https
                );
                if *ctrl_c.last_status_key.lock().unwrap() != key {
                    let _ = ctrl_c.render();
                }
            }
            Ok(())
        })?
        .forget();
    }

    win.Activate()?;
    bring_to_foreground(hwnd);
    Ok(())
}
