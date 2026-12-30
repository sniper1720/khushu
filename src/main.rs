mod adkar;
mod audio;
mod autostart;
mod background;
mod calendar;
mod config;
mod home_ui;
mod location;
mod mawaqit;
mod mawaqit_decoder;
mod nav_ui;
mod notifications;
mod pages;
mod platform;
mod qibla;
mod qibla_ui;
mod quran;
mod reciter_ui;
mod settings_ui;
mod time;
mod timer_controller;
mod tz_dialog;
mod welcome;

use qibla::CompassManager;

mod i18n;
use crate::i18n::tr;
use crate::platform::{is_flatpak, is_sandboxed};
use adw::prelude::*;
use adw::{Application, ApplicationWindow, HeaderBar};
use config::AppConfig;

use gtk4 as gtk;
use libadwaita as adw;
use std::cell::{Cell, RefCell};
use std::rc::Rc;
use timer_controller::start_prayer_timer;

use gtk::Button;

pub(crate) const APP_ID: &str = match option_env!("APP_ID") {
    Some(id) => id,
    None => "io.github.sniper1720.khushu",
};

pub(crate) const USER_AGENT: &str = concat!(env!("CARGO_PKG_NAME"), "/", env!("CARGO_PKG_VERSION"));

fn connect_notify_blocked<T, F>(
    target: &T,
    property: Option<&str>,
    f: F,
) -> gtk4::glib::SignalHandlerId
where
    T: gtk4::glib::prelude::ObjectExt,
    F: Fn(&T, &gtk4::glib::ParamSpec) + 'static,
{
    target.connect_notify_local(property, move |source, pspec| {
        let _guard = source.freeze_notify();
        f(source, pspec);
    })
}

/// Every `AppConfig` property name whose change should trigger a view refresh.
/// Views subscribe via [`connect_to_properties`]; the set is declared here once
/// instead of being re-listed per view.
pub(crate) const CONFIG_REFRESH_PROPERTIES: &[&str] = &[
    "location",
    "language",
    "prayer-times-source",
    "method",
    "madhab",
    "timezone-mode",
    "high-latitude-rule",
    "polar-estimation-method",
];

/// The subset of `CONFIG_REFRESH_PROPERTIES` that changes the raw prayer-angle
/// engine itself. A change here must rebuild the `PrayerEngine`; the remaining
/// refresh properties only need the schedule/label layer recomputed.
///
/// `location` is a single token covering the whole location triad, so a
/// city-label-only change is treated as prayer-engine-invalidating too. That is
/// accepted: a pure label rename wasting one cheap prayer engine rebuild is
/// benign, and it is the inherent cost of collapsing three per-field properties
/// into one. If a future feature needs latitude-only, longitude-only, or
/// city-only reactivity, split `location` back into per-field properties and
/// reintroduce flags to coalesce the burst.
pub(crate) const PRAYER_ENGINE_INVALIDATING_PROPERTIES: &[&str] = &[
    "location",
    "method",
    "madhab",
    "high-latitude-rule",
    "polar-estimation-method",
];

/// The subset of `CONFIG_REFRESH_PROPERTIES` that only needs the schedule and
/// label layer recomputed. It is disjoint from
/// [`PRAYER_ENGINE_INVALIDATING_PROPERTIES`], so a property change triggers
/// either a prayer engine rebuild or a schedule recompute, never both.
pub(crate) const SCHEDULE_REFRESH_PROPERTIES: &[&str] =
    &["language", "prayer-times-source", "timezone-mode"];

/// Subscribes `callback` to each property name in `properties`.
///
/// Wraps `connect_notify_blocked` so the reactive property set is declared in
/// one place per call site rather than hand-listed in each view. Returns the
/// handler ids so a caller that needs to disconnect (for example on teardown)
/// can do so; callers that keep the target for the app lifetime can ignore it.
pub(crate) fn connect_to_properties(
    target: &AppConfig,
    properties: &[&str],
    callback: impl Fn() + 'static + Clone,
) -> Vec<gtk::glib::SignalHandlerId> {
    properties
        .iter()
        .map(|&property| {
            connect_notify_blocked(target, Some(property), {
                let callback = callback.clone();
                move |_, _| callback()
            })
        })
        .collect()
}

fn main() {
    env_logger::init();
    gtk::disable_setlocale();

    let is_sandboxed = is_sandboxed();

    if !is_sandboxed {
        gtk::glib::set_prgname(Some("khushu"));
    } else {
        gtk::glib::set_prgname(Some(APP_ID));
    }

    gtk::glib::set_application_name("Khushu");

    gtk::gio::resources_register_include!("khushu-resources.gresource")
        .expect("Failed to register embedded resources");

    let config = AppConfig::load();

    {
        if let Some(ref path) = config.adhan_sound_path()
            && !path.starts_with("assets/")
            && !std::path::Path::new(path).exists()
        {
            log::info!("Resetting stale custom audio path: {path}");
            config.set_adhan_sound_path(None);
            config.save();
        }
    }

    crate::i18n::init_startup_locale(&config.language());

    adw::init().expect("Failed to initialize Libadwaita");
    crate::i18n::bind_startup_domains();
    crate::i18n::update_locale(&config.language());
    crate::audio::preload_builtin_audio();

    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .expect("Failed to create Tokio runtime");
    let _runtime_guard = runtime.enter();

    if !is_flatpak() {
        crate::autostart::sync(config.autostart());
    }

    let application = Application::builder()
        .application_id(APP_ID)
        .flags(gtk::gio::ApplicationFlags::HANDLES_COMMAND_LINE)
        .build();
    application.set_default();

    let app_hold = Rc::new(RefCell::new(None));

    let config_startup = config.clone();
    let app_startup_clone = application.clone();
    application.connect_startup(move |_| {
        let style_manager = adw::StyleManager::default();
        match config_startup.theme() {
            config::ThemeMode::Light => {
                style_manager.set_color_scheme(adw::ColorScheme::ForceLight)
            }
            config::ThemeMode::Dark => style_manager.set_color_scheme(adw::ColorScheme::PreferDark),
            config::ThemeMode::System => style_manager.set_color_scheme(adw::ColorScheme::Default),
        }

        if let Some(display) = gtk::gdk::Display::default() {
            let theme = gtk::IconTheme::for_display(&display);
            theme.add_resource_path("/io/github/sniper1720/khushu/icons/hicolor");
        }

        let quit_action = gtk::gio::SimpleAction::new("quit", None);
        let app_clone = app_startup_clone.clone();
        quit_action.connect_activate(move |_, _| {
            app_clone.quit();
        });
        app_startup_clone.add_action(&quit_action);
        app_startup_clone.set_accels_for_action("app.quit", &["<Ctrl>Q"]);

        let open_action = gtk::gio::SimpleAction::new("open-main", None);
        let app_clone_open = app_startup_clone.clone();
        open_action.connect_activate(move |_, _| {
            app_clone_open.activate();
        });
        app_startup_clone.add_action(&open_action);

        for (action_name, origin) in [
            (
                crate::notifications::STOP_PRAYER_ADHAN_ACTION,
                crate::audio::AdhanOrigin::PrayerTime,
            ),
            (
                crate::notifications::STOP_TEST_ADHAN_ACTION,
                crate::audio::AdhanOrigin::TestNotification,
            ),
        ] {
            let stop_action = gtk::gio::SimpleAction::new(action_name, None);
            stop_action.connect_activate(move |_, _| {
                crate::audio::stop_adhan_for_origin(origin);
                log::info!("Adhan stopped via {action_name} action.");
            });
            app_startup_clone.add_action(&stop_action);
        }

        let previous_playback = Cell::new(crate::audio::playback_state());
        let playback_state_changed: Rc<dyn Fn(crate::audio::PlaybackState)> =
            Rc::new(move |state| {
                crate::background::update_tray_prayer_adhan_playing(matches!(
                    state,
                    crate::audio::PlaybackState::Adhan(crate::audio::AdhanOrigin::PrayerTime)
                ));
                let previous = previous_playback.replace(state);
                if let Some(kind) =
                    crate::notifications::withdrawn_notification_for_transition(previous, state)
                {
                    crate::notifications::withdraw_adhan_notification(kind);
                }
            });
        crate::audio::register_playback_state_callback(&playback_state_changed);

        app_startup_clone.connect_shutdown(move |_| {
            // The callback registry holds only a weak reference; this capture keeps it alive.
            let _playback_state_callback = &playback_state_changed;
            crate::notifications::withdraw_adhan_notifications();
        });
    });

    let app_hold_cmd = app_hold.clone();
    let config_for_cli = config.clone();
    application.connect_command_line(move |app, cli| {
        let args = cli.arguments();
        let mut is_background = false;

        for arg in args.iter().skip(1) {
            if let Some(arg_str) = arg.to_str()
                && arg_str == "--background"
            {
                is_background = true;
            }
        }

        if !is_background {
            app.activate();
        } else {
            *app_hold_cmd.borrow_mut() = Some(app.hold());
            let config_for_background = config_for_cli.clone();
            let config_for_tray = config_for_background.clone();
            crate::timer_controller::start_prayer_timer(config_for_background, move |state| {
                let panel_label_text = if config_for_tray.tray_countdown_label() {
                    state.panel_label_text().to_string()
                } else {
                    String::new()
                };
                crate::background::update_tray_status(state.tray_status_text, panel_label_text);
            });
            crate::background::setup_background();
        }

        0.into()
    });

    let config_activate = config.clone();
    let app_hold_activate = app_hold.clone();
    application.connect_activate(move |app| {
        if crate::i18n::is_rtl(&config_activate.language()) {
            gtk::Widget::set_default_direction(gtk::TextDirection::Rtl);
        } else {
            gtk::Widget::set_default_direction(gtk::TextDirection::Ltr);
        }

        apply_font_css(&config_activate);

        if !config_activate.is_configured() {
            let app_clone = app.clone();
            let config_welcome = config_activate.clone();
            let config_main = config_activate.clone();
            let app_hold_welcome = app_hold_activate.clone();

            welcome::build_welcome_window(app, config_welcome, move || {
                let _ = app_hold_welcome.borrow_mut().take();
                build_main_ui(&app_clone, config_main.clone());
            });
        } else if let Some(win) = app
            .active_window()
            .or_else(|| app.windows().first().cloned())
        {
            win.present();
        } else {
            let config_main = config_activate.clone();
            let _ = app_hold_activate.borrow_mut().take();
            build_main_ui(app, config_main);
            if let Some(win) = app
                .active_window()
                .or_else(|| app.windows().first().cloned())
            {
                win.present();
            }
        }
    });
    application.run();
}

fn build_main_ui(app: &Application, config: AppConfig) {
    let (loc_tx, loc_rx) = std::sync::mpsc::channel::<location::LocationUpdate>();
    let pending_auto_location: Rc<RefCell<Option<gtk::glib::JoinHandle<()>>>> =
        Rc::new(RefCell::new(None));

    let request_auto_location: Rc<dyn Fn(&AppConfig)> = {
        let sender = loc_tx.clone();
        let pending_auto_location = pending_auto_location.clone();
        Rc::new(move |config: &AppConfig| {
            // Cancel any in-flight request before deciding whether this change needs a new one.
            if let Some(handle) = pending_auto_location.borrow_mut().take() {
                handle.abort();
            }
            if !crate::location::should_fetch_auto_location(config) {
                return;
            }
            let sender = sender.clone();
            let language = config.language();
            let requested_mode = config.location_mode();
            let requested_source = config.prayer_times_source();
            let handle = gtk::glib::spawn_future_local(async move {
                if let Ok((latitude, longitude, city_name)) =
                    location::fetch_auto_location(&language).await
                {
                    let _ = sender.send(location::LocationUpdate {
                        latitude,
                        longitude,
                        city_name: Some(city_name),
                        requested_mode,
                        requested_source,
                    });
                }
            });
            *pending_auto_location.borrow_mut() = Some(handle);
        })
    };
    request_auto_location(&config);

    {
        let request_auto_location_mode = request_auto_location.clone();
        connect_notify_blocked(&config, Some("location-mode"), move |config, _| {
            request_auto_location_mode(config);
        });
    }

    {
        let request_auto_location_source = request_auto_location.clone();
        connect_notify_blocked(&config, Some("prayer-times-source"), move |config, _| {
            request_auto_location_source(config);
        });
    }

    let current_language = Rc::new(RefCell::new(config.language()));

    let split_view = adw::OverlaySplitView::new();
    split_view.set_overflow(gtk::Overflow::Hidden);

    let header_bar = HeaderBar::new();
    let initial_title = tr("Prayer Times");
    let window_title = adw::WindowTitle::new(&initial_title, "");
    header_bar.set_title_widget(Some(&window_title));

    let menu_btn = Button::from_icon_name("open-menu-symbolic");
    menu_btn.set_tooltip_text(Some(&tr("Toggle Sidebar")));
    menu_btn.update_property(&[gtk::accessible::Property::Label(&tr("Toggle Sidebar"))]);
    header_bar.pack_start(&menu_btn);

    let split_view_clone = split_view.clone();
    menu_btn.connect_clicked(move |_| {
        let is_shown = split_view_clone.shows_sidebar();
        split_view_clone.set_show_sidebar(!is_shown);
    });

    let toolbar_view = adw::ToolbarView::new();
    toolbar_view.add_top_bar(&header_bar);
    toolbar_view.set_content(Some(&split_view));
    toolbar_view.set_overflow(gtk::Overflow::Hidden);

    let compass_manager = Rc::new(CompassManager::new());
    compass_manager.start_monitoring();

    let window = ApplicationWindow::builder()
        .application(app)
        .title(tr("Khushu"))
        .icon_name("io.github.sniper1720.khushu")
        .default_width(1000)
        .default_height(700)
        .width_request(360)
        .height_request(294)
        .content(&toolbar_view)
        .build();

    let breakpoint = adw::Breakpoint::new(adw::BreakpointCondition::new_length(
        adw::BreakpointConditionLengthType::MaxWidth,
        600.0,
        adw::LengthUnit::Sp,
    ));
    breakpoint.add_setter(&split_view, "collapsed", Some(&true.to_value()));
    window.add_breakpoint(breakpoint);

    let compass_manager_close = compass_manager.clone();
    window.connect_close_request(move |win| {
        compass_manager_close.stop();
        win.set_visible(false);
        crate::background::setup_background();
        gtk::glib::Propagation::Stop
    });

    let compass_manager_visible = compass_manager.clone();
    window.connect_notify_local(Some("visible"), move |win, _| {
        if win.is_visible() {
            compass_manager_visible.restart();
        }
    });

    let view_stack = adw::ViewStack::new();
    view_stack.set_hhomogeneous(false);
    view_stack.set_vhomogeneous(false);
    view_stack.set_vexpand(true);
    view_stack.set_hexpand(true);
    let view_stack_rc = Rc::new(view_stack);

    let sidebar_list = nav_ui::build_sidebar(&split_view);

    let pages_context = pages::build_pages(pages::PagesParams {
        view_stack: view_stack_rc.clone(),
        split_view: split_view.clone(),
        current_language: current_language.clone(),
        config: config.clone(),
        loc_tx: loc_tx.clone(),
        loc_rx,
        pending_auto_location: pending_auto_location.clone(),
        compass_manager: compass_manager.clone(),
        window: window.clone(),
        sidebar_list: sidebar_list.clone(),
        window_title: window_title.clone(),
    });

    nav_ui::connect_sidebar_navigation(
        &sidebar_list,
        view_stack_rc.clone(),
        &window_title,
        current_language.clone(),
        &split_view,
        &window,
        config.clone(),
    );

    let hero = pages_context.hero_label.clone();
    let hijri = pages_context.hijri_label.clone();
    let location_label = pages_context.location_label.clone();
    let list_box = pages_context.list_box.clone();

    let config_for_tray = config.clone();
    start_prayer_timer(config.clone(), move |state| {
        use timer_controller::PrayerState;
        let panel_label_text = if config_for_tray.tray_countdown_label() {
            state.panel_label_text().to_string()
        } else {
            String::new()
        };
        let PrayerState {
            hero_text,
            hijri_text,
            location_text,
            next_prayer_name,
            tray_status_text,
            is_iqamah,
            ..
        } = state;
        crate::background::update_tray_status(tray_status_text, panel_label_text);

        if is_iqamah {
            hero.add_css_class("warning");
        } else {
            hero.remove_css_class("warning");
        }
        hero.set_label(&hero_text);
        hijri.set_label(&hijri_text);
        location_label.set_label(&location_text);

        let mut child = list_box.first_child();
        while let Some(row) = child {
            if row.widget_name() == next_prayer_name {
                row.add_css_class("accent");
            } else {
                row.remove_css_class("accent");
            }
            child = row.next_sibling();
        }
    });

    window.present();
}

fn show_about_window(parent: &impl IsA<gtk::Widget>) {
    let about = adw::AboutDialog::builder()
        .application_name(tr("Khushu"))
        .application_icon("io.github.sniper1720.khushu")
        .developer_name(tr("Djalel Oukid (sniper1720)"))
        .version(env!("CARGO_PKG_VERSION"))
        .comments(tr("An all-in-one Muslim app for Linux"))
        .website("https://github.com/sniper1720/khushu")
        .issue_url("https://github.com/sniper1720/khushu/issues")
        .copyright(tr("© 2026 Djalel Oukid"))
        .license_type(gtk::License::Gpl30)
        .developers(vec![tr("Djalel Oukid (sniper1720)")])
        .translator_credits(tr("translator-credits"))
        .build();

    about.add_legal_section(
            &tr("Location Policy"),
            None,
            gtk::License::Custom,
            Some(&tr("Auto mode: XDG Desktop Portal (GeoClue), then Nominatim (OpenStreetMap) to name the place. City search: Nominatim (OpenStreetMap). Connected Mosque: mawaqit.net, then Nominatim to name the mosque city. Manual mode: no location network traffic.")),
        );
    about.add_legal_section(
        &tr("Privacy Policy"),
        None,
        gtk::License::Custom,
        Some(&tr(
            "Prayer times are calculated on this device in Calculated (Offline) mode. Connected Mosque mode fetches them from mawaqit.net. No analytics, no telemetry, no accounts.",
        )),
    );
    about.add_legal_section(
        &tr("Quran Text, Translations & Recitations"),
        None,
        gtk::License::Custom,
        Some(&tr("Arabic text from Tanzil.net. English, French, Spanish, and Turkish translations from Tanzil.net. Indonesian translation from QuranEnc.com (Encyclopedia of the Noble Quran). Recitation audio provided by VerseByVerse Quran.")),
    );
    about.add_legal_section(
        &tr("Quran Translations Disclaimer"),
        None,
        gtk::License::Custom,
        Some(&tr("No translation of Quran can be a hundred percent accurate, nor it can be used as a replacement of the Quran text. We got Quran translations from Tanzil.net and QuranEnc.com websites, we cannot guarantee their authenticity and/or accuracy. Please use them at your own discretion.")),
    );
    about.present(Some(parent));
}

pub fn generate_font_css(
    ui_font: Option<&str>,
    arabic_font: Option<&str>,
    quran_font: Option<&str>,
    arabic_px: f64,
    trans_px: f64,
    line_height: f64,
) -> String {
    let mut css = String::new();

    if let Some(family) = ui_font.filter(|font| !font.is_empty()) {
        css.push_str(&format!(
            "window, popover.background {{ font-family: {family}, sans-serif; }}\n"
        ));
    }

    if let Some(family) = arabic_font.filter(|font| !font.is_empty()) {
        css.push_str(&format!(
            ".arabic-text {{ font-family: {family}, sans-serif; }}\n"
        ));
    }

    let quran_family = quran_font
        .filter(|font| !font.is_empty())
        .unwrap_or("'Amiri Quran'");
    css.push_str(&format!(
        ".marker-row {{ padding: 8px 12px; }}\n\
.quran-highlight {{ background-color: alpha(@accent_bg_color, 0.25); border-radius: 12px; }}\n\
.quran-highlight.quran-search-flash {{ animation-name: khushu-search-flash; animation-duration: 2s; }}\n\
@keyframes khushu-search-flash {{ 0% {{ background-color: alpha(@accent_bg_color, 0.60); }} 100% {{ background-color: alpha(@accent_bg_color, 0.25); }} }}\n\
.quran-arabic {{ font-family: {quran_family}, sans-serif; font-size: {arabic_px}px; line-height: {line_height}; }}\n\
.quran-translation {{ font-size: {trans_px}px; line-height: {line_height}; }}\n\
.quran-arabic-caption {{ font-family: {quran_family}, sans-serif; }}\n"
    ));

    css
}

pub fn apply_font_css(config: &crate::config::AppConfig) {
    use std::cell::RefCell;

    thread_local! {
        static FONT_PROVIDER: RefCell<Option<gtk::CssProvider>> = const { RefCell::new(None) };
    }

    FONT_PROVIDER.with(|cell| {
        let mut provider_opt = cell.borrow_mut();

        if provider_opt.is_none() {
            let provider = gtk::CssProvider::new();
            gtk::style_context_add_provider_for_display(
                &gtk::gdk::Display::default().expect("Could not get default display"),
                &provider,
                gtk::STYLE_PROVIDER_PRIORITY_APPLICATION,
            );
            *provider_opt = Some(provider);
        }

        if let Some(provider) = provider_opt.as_ref() {
            let arabic_px = config.quran_arabic_font_px().clamp(16.0, 40.0);
            let trans_px = config.quran_translation_font_px().clamp(10.0, 28.0);
            let line_height = config.quran_line_height().clamp(1.0, 2.6);

            let css = generate_font_css(
                config.ui_font_family().as_deref(),
                config.arabic_font_family().as_deref(),
                config.quran_font_family().as_deref(),
                arabic_px,
                trans_px,
                line_height,
            );
            provider.load_from_data(&css);
            add_calendar_compact_styles();
        }
    });
}

pub fn add_calendar_compact_styles() {
    thread_local! {
        static CALENDAR_PROVIDER: std::cell::RefCell<Option<gtk::CssProvider>> = const { std::cell::RefCell::new(None) };
    }

    CALENDAR_PROVIDER.with(|cell| {
        let mut provider_opt = cell.borrow_mut();
        if provider_opt.is_none() {
            let provider = gtk::CssProvider::new();
            gtk::style_context_add_provider_for_display(
                &gtk::gdk::Display::default().expect("Could not get default display"),
                &provider,
                gtk::STYLE_PROVIDER_PRIORITY_APPLICATION,
            );
            *provider_opt = Some(provider);
        }
        if let Some(provider) = provider_opt.as_ref() {
            let css = "\
.calendar-grid button { min-height: 24px; min-width: 24px; font-size: 0.9em; padding: 0; }\
.calendar-grid.compact-calendar button { min-height: 20px; min-width: 20px; font-size: 0.8em; }\
.calendar-grid.compact-calendar .dim-label { font-size: 0.8em; }\
";
            provider.load_from_data(css);
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_generate_font_css_system_defaults() {
        let css = generate_font_css(None, None, None, 22.0, 14.0, 1.0);
        assert!(!css.contains("window { font-family:"));
        assert!(!css.contains(".arabic-text { font-family:"));
        assert!(css.contains(".quran-arabic { font-family: 'Amiri Quran', sans-serif;"));
        assert!(css.contains(".quran-arabic-caption { font-family: 'Amiri Quran', sans-serif;"));
    }

    #[test]
    fn test_generate_font_css_custom_ui_font() {
        let css = generate_font_css(Some("CustomFont"), None, None, 22.0, 14.0, 1.0);
        assert!(css.contains("window, popover.background { font-family: CustomFont, sans-serif;"));
        assert!(!css.contains(".arabic-text { font-family:"));
    }

    #[test]
    fn test_generate_font_css_custom_arabic_font() {
        let css = generate_font_css(None, Some("Amiri"), None, 22.0, 14.0, 1.0);
        assert!(!css.contains("window { font-family:"));
        assert!(css.contains(".arabic-text { font-family: Amiri, sans-serif;"));
    }

    #[test]
    fn test_generate_font_css_custom_quran_font() {
        let css = generate_font_css(None, None, Some("Uthmani"), 22.0, 14.0, 1.5);
        assert!(css.contains(".quran-arabic { font-family: Uthmani, sans-serif;"));
        assert!(css.contains(".quran-arabic-caption { font-family: Uthmani, sans-serif;"));
        assert!(css.contains("font-size: 22px"));
        assert!(css.contains("line-height: 1.5"));
        assert!(css.contains(".quran-translation { font-size: 14px"));
    }

    #[test]
    fn test_generate_font_css_no_direction_rules() {
        let css = generate_font_css(Some("A"), Some("B"), Some("C"), 22.0, 14.0, 1.0);
        assert!(!css.contains("direction:"));
        assert!(!css.contains("rtl"));
    }
}
