use std::cell::{Cell, RefCell};
use std::path::PathBuf;
use std::rc::Rc;

use chrono::Datelike;

use adw::prelude::*;
use adw::{ComboRow, PreferencesGroup};
use gtk::{Button, ListBox, StringList};
use gtk4 as gtk;
use libadwaita as adw;

use crate::audio::{AdhanOrigin, PlaybackState};
use crate::config::{
    AppConfig, CalculationMethod, HighLatitudeChoice, LocationMode, MadhabChoice,
    PolarEstimationMethod, PrayerTimesSource, TimezoneMode,
};
use crate::i18n::tr;
use crate::location;
use crate::notifications;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct SettingsAudioButtonView {
    stopping: bool,
    sensitive: bool,
}

fn settings_audio_button_view(
    playback_state: crate::audio::PlaybackState,
    own_origin: crate::audio::AdhanOrigin,
) -> SettingsAudioButtonView {
    match playback_state {
        crate::audio::PlaybackState::Adhan(active_origin) if active_origin == own_origin => {
            SettingsAudioButtonView {
                stopping: true,
                sensitive: true,
            }
        }
        crate::audio::PlaybackState::Adhan(_) => SettingsAudioButtonView {
            stopping: false,
            sensitive: false,
        },
        crate::audio::PlaybackState::Idle | crate::audio::PlaybackState::Recitation => {
            SettingsAudioButtonView {
                stopping: false,
                sensitive: true,
            }
        }
    }
}

fn apply_settings_audio_button_view(
    button: &Button,
    view: SettingsAudioButtonView,
    idle_label: &str,
) {
    let label = if view.stopping {
        tr("Stop Adhan")
    } else {
        idle_label.to_string()
    };
    button.set_label(&label);
    button.set_sensitive(view.sensitive);
    button.update_property(&[gtk::accessible::Property::Label(&label)]);
}

thread_local! {
    static OPEN_FONTS_SETTINGS: RefCell<Option<Rc<dyn Fn()>>> = const { RefCell::new(None) };
}

pub fn register_open_fonts_settings(callback: Rc<dyn Fn()>) {
    OPEN_FONTS_SETTINGS.with(|cell| *cell.borrow_mut() = Some(callback));
}

pub fn open_fonts_settings() {
    OPEN_FONTS_SETTINGS.with(|cell| {
        if let Some(callback) = cell.borrow().clone() {
            callback();
        }
    });
}

pub fn find_toast_overlay(window: &adw::ApplicationWindow) -> Option<adw::ToastOverlay> {
    window
        .content()
        .as_ref()
        .and_then(find_toast_overlay_in_widget)
}

pub fn find_toast_overlay_in_widget(root: &gtk::Widget) -> Option<adw::ToastOverlay> {
    fn search(widget: &gtk::Widget) -> Option<adw::ToastOverlay> {
        if let Some(overlay) = widget.downcast_ref::<adw::ToastOverlay>() {
            return Some(overlay.clone());
        }
        let mut child = widget.first_child();
        while let Some(child_widget) = child {
            if let Some(found) = search(&child_widget) {
                return Some(found);
            }
            child = child_widget.next_sibling();
        }
        None
    }
    search(root)
}

/// Builds the "Connected Mosque" status subtitle from a cached Mawaqit schedule.
pub fn mawaqit_status_subtitle(
    cache: &crate::config::MawaqitCache,
    language: &str,
    today: chrono::NaiveDate,
) -> String {
    if published_times_for(cache, today).is_none() {
        return tr("No schedule for today. Refresh now.");
    }
    let timezone = cache.timezone.clone().unwrap_or_default();
    let timezone_label = if timezone.is_empty() {
        String::new()
    } else {
        location::localized_time_zone_label(&timezone, language)
    };
    if timezone_label.is_empty() {
        format!("{} • {}", tr("Last updated"), cache.fetched_on)
    } else {
        format!(
            "{} • {} • {}",
            timezone_label,
            tr("Last updated"),
            cache.fetched_on
        )
    }
}

fn mawaqit_status_title(cache: &crate::config::MawaqitCache) -> String {
    cache
        .mosque_name
        .as_deref()
        .map(str::trim)
        .filter(|name| !name.is_empty())
        .unwrap_or(cache.url.as_str())
        .to_string()
}

/// Restores button sensitivity on drop, including when the request is aborted.
struct RestoreButtonSensitivity(Button);

impl RestoreButtonSensitivity {
    fn disable_until_dropped(button: &Button) -> Self {
        button.set_sensitive(false);
        Self(button.clone())
    }
}

impl Drop for RestoreButtonSensitivity {
    fn drop(&mut self) {
        self.0.set_sensitive(true);
    }
}

fn apply_sound_combo_state(combo: &ComboRow, preset_files: &[String], current_path: Option<&str>) {
    if let Some(path) = current_path {
        let path_obj = PathBuf::from(path);
        if let Some(name) = path_obj
            .file_name()
            .and_then(|file_name| file_name.to_str())
            && let Some(pos) = preset_files
                .iter()
                .position(|preset| preset.as_str() == name)
        {
            // Entries 0 (Default) and 1 (Custom File...) precede the preset files.
            combo.set_selected((pos + 2) as u32);
        } else {
            combo.set_selected(1);
        }
        combo.set_subtitle(path);
    } else {
        combo.set_selected(0);
        combo.set_subtitle(&tr("Using builtin default"));
    }
}

fn finish_entry_row_interaction(row: &adw::EntryRow) {
    if let Some(root) = row.root() {
        root.set_focus(Option::<&gtk::Widget>::None);
    }
}

struct FontSettingRow {
    row: adw::ActionRow,
    font_button: gtk::FontDialogButton,
    reset_btn: Button,
    dialog: gtk::FontDialog,
    default_desc: gtk::pango::FontDescription,
    default_subtitle_key: Option<&'static str>,
}

fn apply_font_row_subtitle(
    row: &adw::ActionRow,
    family: Option<&str>,
    default_subtitle_key: Option<&'static str>,
) {
    if let Some(family) = family.filter(|family| !family.is_empty()) {
        row.set_subtitle(family);
    } else if let Some(key) = default_subtitle_key {
        row.set_subtitle(&tr(key));
    } else {
        row.set_subtitle("");
    }
}

fn system_font_description() -> gtk::pango::FontDescription {
    let name = gtk::Settings::default()
        .and_then(|settings| settings.gtk_font_name())
        .map(|font_name| font_name.to_string())
        .unwrap_or_else(|| "Cantarell 11".to_string());
    gtk::pango::FontDescription::from_string(&name)
}

fn set_font_row_state(state: &FontSettingRow, current: Option<&str>) {
    match current {
        Some(family) => {
            state
                .font_button
                .set_font_desc(&gtk::pango::FontDescription::from_string(family));
            state.reset_btn.set_sensitive(true);
        }
        None => {
            state.font_button.set_font_desc(&state.default_desc);
            state.reset_btn.set_sensitive(false);
        }
    }
}

struct FontRowOptions {
    dialog_title: String,
    row_title: String,
    default_subtitle_key: Option<&'static str>,
    default_desc: gtk::pango::FontDescription,
    current: Option<String>,
}

type FontFamilySetter = dyn Fn(&AppConfig, Option<String>);

fn setup_font_setting_row(
    config: &AppConfig,
    fonts_group: &PreferencesGroup,
    options: FontRowOptions,
    apply_family: impl Fn(&AppConfig, Option<String>) + 'static,
) -> FontSettingRow {
    let dialog = gtk::FontDialog::builder()
        .title(options.dialog_title)
        .build();
    let font_button = gtk::FontDialogButton::new(Some(dialog.clone()));
    font_button.set_level(gtk::FontLevel::Family);
    font_button.set_valign(gtk::Align::Center);
    let restore_label = tr("Restore to default");
    let reset_btn = Button::builder()
        .icon_name("edit-undo-symbolic")
        .tooltip_text(restore_label.clone())
        .has_frame(false)
        .valign(gtk::Align::Center)
        .build();
    reset_btn.update_property(&[gtk::accessible::Property::Label(&restore_label)]);

    let font_row = adw::ActionRow::builder().title(options.row_title).build();
    font_row.set_activatable_widget(Some(&font_button));
    font_row.add_suffix(&font_button);
    font_row.add_suffix(&reset_btn);

    apply_font_row_subtitle(
        &font_row,
        options.current.as_deref(),
        options.default_subtitle_key,
    );
    let state = FontSettingRow {
        row: font_row.clone(),
        font_button: font_button.clone(),
        reset_btn: reset_btn.clone(),
        dialog: dialog.clone(),
        default_desc: options.default_desc,
        default_subtitle_key: options.default_subtitle_key,
    };
    set_font_row_state(&state, options.current.as_deref());
    fonts_group.add(&font_row);

    let setter: Rc<FontFamilySetter> = Rc::new(apply_family);
    let suppress = Rc::new(Cell::new(false));

    let config_for_pick = config.clone();
    let font_row_pick = font_row.clone();
    let reset_pick = reset_btn.clone();
    let setter_pick = setter.clone();
    let suppress_pick = suppress.clone();
    let default_subtitle_key_pick = options.default_subtitle_key;
    font_button.connect_font_desc_notify(move |button| {
        if suppress_pick.get() {
            return;
        }
        if let Some(family) = button.font_desc().and_then(|fd| fd.family()) {
            let family = family.to_string();
            setter_pick(&config_for_pick, Some(family.clone()));
            config_for_pick.save();
            crate::apply_font_css(&config_for_pick);
            apply_font_row_subtitle(&font_row_pick, Some(&family), default_subtitle_key_pick);
            reset_pick.set_sensitive(true);
        }
    });

    let config_for_reset = config.clone();
    let reset_reset = reset_btn.clone();
    let font_btn_reset = font_button.clone();
    let setter_reset = setter;
    let default_desc_reset = state.default_desc.clone();
    let suppress_reset = suppress;
    let font_row_reset = font_row.clone();
    let default_subtitle_key_reset = state.default_subtitle_key;
    reset_btn.connect_clicked(move |_| {
        suppress_reset.set(true);
        setter_reset(&config_for_reset, None);
        config_for_reset.save();
        crate::apply_font_css(&config_for_reset);
        font_btn_reset.set_font_desc(&default_desc_reset);
        apply_font_row_subtitle(&font_row_reset, None, default_subtitle_key_reset);
        reset_reset.set_sensitive(false);
        suppress_reset.set(false);
    });

    state
}

fn append_settings_section_heading(
    settings_box: &gtk::Box,
    title: &str,
    description: Option<&str>,
    margin_top: i32,
) -> (gtk::Label, Option<gtk::Label>) {
    let heading = gtk::Label::builder()
        .label(title)
        .css_classes(["title-4"])
        .halign(gtk::Align::Start)
        .xalign(0.0)
        .margin_top(margin_top)
        .margin_bottom(if description.is_some() { 4 } else { 12 })
        .build();
    settings_box.append(&heading);

    let desc_label = if let Some(desc) = description {
        let label = gtk::Label::builder()
            .label(desc)
            .css_classes(["dim-label"])
            .hexpand(true)
            .halign(gtk::Align::Fill)
            .xalign(0.0)
            .wrap(true)
            .wrap_mode(gtk::pango::WrapMode::Word)
            .margin_bottom(12)
            .build();
        settings_box.append(&label);
        Some(label)
    } else {
        None
    };

    (heading, desc_label)
}

/// The two user-facing notices about how the displayed prayer times were
/// estimated, kept together because both read the same `PrayerResult`: the
/// latitude-substitution banner and the local relative estimation toast memory.
pub struct PrayerEstimationNotices {
    pub latitude_substitution_banner: adw::Banner,
    pub local_relative_estimation_blocked_prev: std::cell::Cell<bool>,
}

pub struct SettingsUiParams<'a> {
    pub settings_box: &'a gtk::Box,
    pub config: AppConfig,
    pub list_box_rc: Rc<ListBox>,
    pub estimation_notices: Rc<PrayerEstimationNotices>,
    pub window: &'a adw::ApplicationWindow,
    pub current_language: Rc<RefCell<String>>,
    pub loc_tx: std::sync::mpsc::Sender<crate::location::LocationUpdate>,
    pub pending_auto_location: Rc<RefCell<Option<gtk::glib::JoinHandle<()>>>>,
    pub refresh_calendar: Rc<dyn Fn()>,
}

pub struct SettingsUiContext {
    pub config: AppConfig,
    pub sync_lock: Rc<std::cell::Cell<bool>>,

    pub general_heading: gtk::Label,
    pub general_desc: gtk::Label,
    pub language_row: ComboRow,
    pub language_model: gtk::StringList,
    pub theme_row: ComboRow,
    pub theme_model: gtk::StringList,
    pub time_format_row: ComboRow,
    pub time_format_model: gtk::StringList,
    pub autostart_toggle: adw::SwitchRow,
    pub panel_label_toggle: adw::SwitchRow,

    pub fonts_heading: gtk::Label,
    pub fonts_desc: gtk::Label,
    pub ui_font_row: adw::ActionRow,
    pub ui_font_reset: Button,
    pub ui_font_dialog: gtk::FontDialog,
    pub arabic_font_row: adw::ActionRow,
    pub arabic_font_reset: Button,
    pub arabic_font_dialog: gtk::FontDialog,
    pub quran_font_row: adw::ActionRow,
    pub quran_font_reset: Button,
    pub quran_font_dialog: gtk::FontDialog,

    pub prayer_setup_heading: gtk::Label,
    pub prayer_setup_desc: gtk::Label,
    pub location_group: PreferencesGroup,
    pub mode_row: ComboRow,
    pub mode_model: gtk::StringList,
    pub latitude_row: adw::SpinRow,
    pub longitude_row: adw::SpinRow,
    pub status_row: adw::ActionRow,
    pub city_row: adw::EntryRow,
    pub city_button: Button,
    pub auto_row: adw::ActionRow,
    pub auto_button: Button,
    pub source_row: ComboRow,
    pub source_model: gtk::StringList,
    pub url_row: adw::EntryRow,
    pub auto_refresh_row: adw::SwitchRow,
    pub mawaqit_status_row: adw::ActionRow,
    pub refresh_button: Button,

    pub travel_group: PreferencesGroup,
    pub timezone_mode_row: ComboRow,
    pub timezone_mode_model: gtk::StringList,
    pub timezone_named_row: adw::ActionRow,
    pub timezone_offset_row: adw::SpinRow,

    pub calc_group: PreferencesGroup,
    pub hijri_row: adw::SpinRow,
    pub method_row: ComboRow,
    pub method_model: gtk::StringList,
    pub madhab_row: ComboRow,
    pub madhab_model: gtk::StringList,
    pub high_latitude_row: ComboRow,
    pub high_latitude_model: gtk::StringList,
    pub polar_row: ComboRow,
    pub polar_model: gtk::StringList,
    pub high_latitude_polar_group: PreferencesGroup,

    pub iqamah_group: PreferencesGroup,
    pub iqamah_rows: Vec<adw::SpinRow>,

    pub notif_audio_heading: gtk::Label,
    pub notif_audio_desc: gtk::Label,
    pub notify_toggle: adw::SwitchRow,
    pub notify_time: adw::SpinRow,
    pub iqamah_notify_toggle: adw::SwitchRow,
    pub adkar_toggle: adw::SwitchRow,
    pub adhan_only_toggle: adw::SwitchRow,
    pub test_notification_button: Button,

    pub sound_combo: ComboRow,
    pub sound_model: gtk::StringList,
    pub preset_files: Vec<String>,
    pub sound_restoring: Rc<Cell<bool>>,
    pub mute_toggle: adw::SwitchRow,
    pub volume_row: adw::SpinRow,
    pub test_audio_button: Button,
}

impl SettingsUiContext {
    /// Re-renders the Location Mode group and syncs the mode and timezone
    /// rows from the config. Under Connected Mosque the Location Mode group
    /// is hidden and the timezone rows show the effective mosque timezone
    /// disabled; the user's stored mode and timezone are never overwritten.
    /// Selection sets are guarded by `sync_lock` so the handlers do not
    /// re-enter and mutate config.
    fn sync_location_and_timezone(&self, language: &str) {
        let config = &self.config;
        let is_mawaqit = config.prayer_times_source() == crate::config::PrayerTimesSource::Mawaqit;
        let mode = config.location_mode();

        self.sync_lock.set(true);

        self.mode_row.set_visible(!is_mawaqit);
        self.latitude_row
            .set_visible(!is_mawaqit && mode == LocationMode::Manual);
        self.longitude_row
            .set_visible(!is_mawaqit && mode == LocationMode::Manual);
        self.city_row
            .set_visible(!is_mawaqit && mode == LocationMode::City);
        self.auto_row
            .set_visible(!is_mawaqit && mode == LocationMode::Auto);
        if is_mawaqit {
            self.status_row.set_visible(false);
        }
        if !is_mawaqit {
            self.mode_row.set_selected(match mode {
                LocationMode::Manual => 0,
                LocationMode::City => 1,
                LocationMode::Auto => 2,
            });
            if mode == LocationMode::Manual {
                let latitude = config.latitude();
                let longitude = config.longitude();
                if (self.latitude_row.adjustment().value() - latitude).abs() > 1e-4 {
                    self.latitude_row.adjustment().set_value(latitude);
                }
                if (self.longitude_row.adjustment().value() - longitude).abs() > 1e-4 {
                    self.longitude_row.adjustment().set_value(longitude);
                }
            } else if mode == LocationMode::City {
                let city_name = config.active_location().city_name;
                if let Some(label) = location::display_city_label(city_name.as_deref(), language)
                    && self.city_row.text() != label
                {
                    self.city_row.set_text(&label);
                }
            } else if mode == LocationMode::Auto {
                let auto_mode_city = config.active_location().city_name;
                let subtitle = auto_mode_city
                    .as_deref()
                    .filter(|name| !name.is_empty())
                    .map(location::short_city_with_country)
                    .unwrap_or_default();
                if self.auto_row.subtitle().as_deref() != Some(subtitle.as_str()) {
                    self.auto_row.set_subtitle(&subtitle);
                }
            }
        }

        let effective = crate::time::effective_timezone(config);
        match &effective {
            TimezoneMode::Auto => {
                self.timezone_mode_row.set_selected(0);
                self.timezone_named_row.set_visible(false);
                self.timezone_offset_row.set_visible(false);
            }
            TimezoneMode::Named(name) => {
                self.timezone_mode_row.set_selected(1);
                self.timezone_named_row.set_visible(true);
                self.timezone_offset_row.set_visible(false);
                let label = location::localized_time_zone_label(name, language);
                self.timezone_named_row.set_subtitle(&if label.is_empty() {
                    name.clone()
                } else {
                    label
                });
            }
            TimezoneMode::UtcOffset(_) => {
                self.timezone_mode_row.set_selected(2);
                self.timezone_named_row.set_visible(false);
                self.timezone_offset_row.set_visible(true);
            }
        }

        self.timezone_mode_row.set_sensitive(!is_mawaqit);
        self.timezone_named_row.set_sensitive(!is_mawaqit);
        self.timezone_offset_row.set_sensitive(!is_mawaqit);
        for iqamah_row in &self.iqamah_rows {
            iqamah_row.set_sensitive(!is_mawaqit);
        }

        self.sync_lock.set(false);
    }
}

// Sensitivity of the high-latitude rules, derived from the calculation method
// and the stored latitude.
struct HighLatitudeRowState {
    high_latitude_sensitive: bool,
    polar_sensitive: bool,
}

// Moonsighting Committee ignores both rules, so its rows are shown insensitive
// rather than hidden. Reading no locale and touching no widget keeps this pure,
// so the state matrix can be pinned by unit tests.
fn high_latitude_row_state(config: &AppConfig) -> HighLatitudeRowState {
    let is_moonsighting = config.method() == CalculationMethod::MoonsightingCommittee;
    let latitude_zone = config.latitude_zone();
    HighLatitudeRowState {
        high_latitude_sensitive: !is_moonsighting && latitude_zone >= 2,
        polar_sensitive: !is_moonsighting && latitude_zone >= 3,
    }
}

pub fn setup_settings_ui<'a>(
    params: SettingsUiParams<'a>,
) -> (adw::ComboRow, Rc<RefCell<SettingsUiContext>>) {
    let SettingsUiParams {
        settings_box,
        config,
        list_box_rc,
        estimation_notices,
        window,
        current_language,
        loc_tx,
        pending_auto_location,
        refresh_calendar,
    } = params;
    let selected_language = current_language.borrow().clone();

    // Guard against handler re-entry while the UI is programmatically synced,
    // so setting a combo selection never mutates config.
    let sync_lock = Rc::new(std::cell::Cell::new(false));
    // Each asynchronous request keeps its handle so a newer request can cancel it.
    let pending_city_search: Rc<RefCell<Option<gtk::glib::JoinHandle<()>>>> =
        Rc::new(RefCell::new(None));
    let pending_mawaqit_fetch: Rc<RefCell<Option<gtk::glib::JoinHandle<()>>>> =
        Rc::new(RefCell::new(None));
    let pending_mawaqit_city: Rc<RefCell<Option<gtk::glib::JoinHandle<()>>>> =
        Rc::new(RefCell::new(None));
    // Late-bound so the internal handlers can trigger a full location/timezone
    // sync once the context exists.
    let ctx_slot: Rc<RefCell<Option<Rc<RefCell<SettingsUiContext>>>>> = Rc::new(RefCell::new(None));
    let sync_closure_current_language = current_language.clone();
    let trigger_sync_closures = ctx_slot.clone();
    let trigger_sync = Rc::new(move || {
        if let Some(ctx) = trigger_sync_closures.borrow().as_ref() {
            let language = sync_closure_current_language.borrow().clone();
            ctx.borrow().sync_location_and_timezone(&language);
        }
    });
    let trigger_sync_for_source = trigger_sync.clone();
    let trigger_sync_for_fetch = trigger_sync.clone();

    let (general_heading, general_desc) = append_settings_section_heading(
        settings_box,
        &tr("General"),
        Some(&tr("Customize the app's appearance and startup behavior.")),
        0,
    );
    let general_desc = general_desc.expect("general section description label");

    let general_group = PreferencesGroup::new();
    general_group.set_margin_bottom(24);
    settings_box.append(&general_group);

    let language_model = StringList::new(&[
        &tr("System Default"),
        &tr("English"),
        &tr("Arabic"),
        &tr("French"),
        &tr("Spanish"),
        &tr("Turkish"),
        &tr("Indonesian"),
    ]);
    let language_row = ComboRow::builder()
        .title(tr("Language"))
        .model(&language_model)
        .build();

    language_row.set_selected(crate::i18n::language_index_from_code(
        selected_language.as_str(),
    ));

    general_group.add(&language_row);

    let theme_model = StringList::new(&[&tr("System Default"), &tr("Light"), &tr("Dark")]);
    let theme_row = ComboRow::builder()
        .title(tr("Theme"))
        .model(&theme_model)
        .build();

    match config.theme() {
        crate::config::ThemeMode::Light => theme_row.set_selected(1),
        crate::config::ThemeMode::Dark => theme_row.set_selected(2),
        _ => theme_row.set_selected(0),
    }

    let config_for_theme = config.clone();
    theme_row.connect_selected_notify(move |row| {
        let new_theme = match row.selected() {
            1 => crate::config::ThemeMode::Light,
            2 => crate::config::ThemeMode::Dark,
            _ => crate::config::ThemeMode::System,
        };

        let style_manager = adw::StyleManager::default();
        style_manager.set_color_scheme(match new_theme {
            crate::config::ThemeMode::Light => adw::ColorScheme::ForceLight,
            crate::config::ThemeMode::Dark => adw::ColorScheme::PreferDark,
            crate::config::ThemeMode::System => adw::ColorScheme::Default,
        });
        config_for_theme.set_theme(new_theme);
        config_for_theme.save();
    });
    general_group.add(&theme_row);

    let time_format_model = StringList::new(&[&tr("Auto"), &tr("24-hour"), &tr("12-hour")]);
    let time_format_row = ComboRow::builder()
        .title(tr("Time Format"))
        .subtitle(tr(
            "Auto follows the time convention of your selected language.",
        ))
        .model(&time_format_model)
        .build();

    match config.time_format() {
        crate::config::TimeFormat::Auto => time_format_row.set_selected(0),
        crate::config::TimeFormat::Hours24 => time_format_row.set_selected(1),
        crate::config::TimeFormat::Hours12 => time_format_row.set_selected(2),
    }

    let config_for_time_format = config.clone();
    let list_box_for_time_format = list_box_rc.clone();
    let notices_time_format = estimation_notices.clone();
    let window_for_time_format = window.clone();
    time_format_row.connect_selected_notify(move |row| {
        let new_format = match row.selected() {
            1 => crate::config::TimeFormat::Hours24,
            2 => crate::config::TimeFormat::Hours12,
            _ => crate::config::TimeFormat::Auto,
        };
        config_for_time_format.set_time_format(new_format);
        config_for_time_format.save();
        if let Some(prayer_result) = refresh_prayers(
            &config_for_time_format,
            &list_box_for_time_format,
            &notices_time_format,
        ) {
            update_local_relative_estimation_toast(
                &notices_time_format,
                &prayer_result,
                &window_for_time_format,
            );
        }
    });
    general_group.add(&time_format_row);

    let autostart_toggle = adw::SwitchRow::builder()
        .title(tr("Start Automatically"))
        .subtitle(tr("Run Khushu in the background when you log in."))
        .build();
    autostart_toggle.set_active(config.autostart());
    let config_autostart = config.clone();

    let window_autostart = window.clone();
    autostart_toggle.connect_active_notify(move |row| {
        let is_active = row.is_active();
        let was_active = !is_active;
        config_autostart.set_autostart(is_active);
        config_autostart.save();

        if let Some(handle) = crate::autostart::sync(is_active) {
            let row_ref = row.clone();
            let window_ref = window_autostart.clone();
            let config_future = config_autostart.clone();
            gtk::glib::spawn_future_local(async move {
                let granted = handle.await.unwrap_or(false);
                if !granted && is_active {
                    row_ref.set_active(was_active);
                    config_future.set_autostart(was_active);
                    config_future.save();
                    crate::autostart::sync(was_active);
                    if let Some(overlay) = find_toast_overlay(&window_ref) {
                        overlay
                            .add_toast(adw::Toast::new(&tr("Autostart was denied by the system.")));
                    }
                }
            });
        }
    });
    general_group.add(&autostart_toggle);

    let panel_label_toggle = adw::SwitchRow::builder()
        // TRANSLATORS: Settings row. The label appears on GNOME with the AppIndicator extension.
        .title(tr("Show Countdown Next to Tray Icon"))
        .subtitle(tr(
            // TRANSLATORS: Settings row subtitle. The label appears on GNOME with the AppIndicator extension. "Panel" means the GNOME top bar.
            "Shows the next prayer and time beside the icon on GNOME with the AppIndicator extension. Takes panel space.",
        ))
        .build();
    panel_label_toggle.set_active(config.tray_countdown_label());
    let config_panel_label = config.clone();
    panel_label_toggle.connect_active_notify(move |row| {
        config_panel_label.set_tray_countdown_label(row.is_active());
        config_panel_label.save();
    });
    general_group.add(&panel_label_toggle);

    let (fonts_heading, fonts_desc) = append_settings_section_heading(
        settings_box,
        &tr("Fonts"),
        Some(&tr(
            "Choose the fonts used across the app. 'System default' follows your desktop font settings.",
        )),
        24,
    );
    let fonts_desc = fonts_desc.expect("fonts section description label");

    let fonts_group = PreferencesGroup::new();
    fonts_group.set_margin_top(0);
    fonts_group.set_margin_bottom(24);
    settings_box.append(&fonts_group);

    let system_desc = system_font_description();
    let amiri_quran_desc = gtk::pango::FontDescription::from_string("Amiri Quran");

    let ui_font_row = setup_font_setting_row(
        &config,
        &fonts_group,
        FontRowOptions {
            dialog_title: tr("Select Interface Font"),
            row_title: tr("UI Font"),
            default_subtitle_key: None,
            default_desc: system_desc.clone(),
            current: config.ui_font_family(),
        },
        |config, font_family| config.set_ui_font_family(font_family),
    );

    let arabic_font_row = setup_font_setting_row(
        &config,
        &fonts_group,
        FontRowOptions {
            dialog_title: tr("Select Arabic Font"),
            row_title: tr("Arabic Font"),
            default_subtitle_key: Some("Used for Arabic content, such as the adkar texts."),
            default_desc: system_desc,
            current: config.arabic_font_family(),
        },
        |config, font_family| config.set_arabic_font_family(font_family),
    );

    let quran_font_row = setup_font_setting_row(
        &config,
        &fonts_group,
        FontRowOptions {
            dialog_title: tr("Select Quran Font"),
            row_title: tr("Quran Font"),
            default_subtitle_key: Some(
                "Must support Uthmani Quran script; otherwise verses may render incorrectly.",
            ),
            default_desc: amiri_quran_desc,
            current: config.quran_font_family(),
        },
        |config, font_family| config.set_quran_font_family(font_family),
    );

    let (prayer_setup_heading, prayer_setup_desc) = append_settings_section_heading(
        settings_box,
        &tr("Prayer Setup"),
        Some(&tr(
            "Set your location, prayer times source, timezone, calculation methods, and Iqamah delays for each prayer.",
        )),
        24,
    );
    let prayer_setup_desc = prayer_setup_desc.expect("prayer setup description label");

    let location_group = PreferencesGroup::builder()
        .title(gtk::glib::markup_escape_text(&tr("Location & Source")))
        .description(gtk::glib::markup_escape_text(&tr(
            "Set your location and choose the prayer times data source.",
        )))
        .build();
    location_group.set_margin_top(0);
    location_group.set_margin_bottom(24);
    settings_box.append(&location_group);

    let modes_strings = [
        tr("Manual Coordinates"),
        tr("City Selection"),
        tr("Auto (GPS/Network)"),
    ];
    let modes_slices: Vec<&str> = modes_strings.iter().map(|item| item.as_str()).collect();
    let modes = StringList::new(&modes_slices);
    let mode_row = ComboRow::builder()
        .title(tr("Location Mode"))
        .model(&modes)
        .build();

    let current_mode = config.location_mode();
    mode_row.set_selected(match current_mode {
        LocationMode::Manual => 0,
        LocationMode::City => 1,
        LocationMode::Auto => 2,
    });

    let latitude_row = adw::SpinRow::builder()
        .title(tr("Latitude"))
        .adjustment(&gtk::Adjustment::new(
            config.latitude(),
            -90.0,
            90.0,
            0.01,
            0.0,
            0.0,
        ))
        .digits(4)
        .build();

    let config_latitude = config.clone();
    let list_box_latitude = list_box_rc.clone();
    let notices_latitude = estimation_notices.clone();
    let window_latitude = window.clone();
    let sync_lock_latitude = sync_lock.clone();
    latitude_row
        .adjustment()
        .connect_value_changed(move |adjustment| {
            if sync_lock_latitude.get() {
                return;
            }
            let latitude = adjustment.value();
            config_latitude.set_latitude(latitude);
            config_latitude.save();
            if let Some(prayer_result) =
                refresh_prayers(&config_latitude, &list_box_latitude, &notices_latitude)
            {
                update_local_relative_estimation_toast(
                    &notices_latitude,
                    &prayer_result,
                    &window_latitude,
                );
            }
        });

    let longitude_row = adw::SpinRow::builder()
        .title(tr("Longitude"))
        .adjustment(&gtk::Adjustment::new(
            config.longitude(),
            -180.0,
            180.0,
            0.01,
            0.0,
            0.0,
        ))
        .digits(4)
        .build();

    let config_longitude = config.clone();
    let list_box_longitude = list_box_rc.clone();
    let notices_longitude = estimation_notices.clone();
    let window_longitude = window.clone();
    let sync_lock_longitude = sync_lock.clone();
    longitude_row
        .adjustment()
        .connect_value_changed(move |adjustment| {
            if sync_lock_longitude.get() {
                return;
            }
            let longitude = adjustment.value();
            config_longitude.set_longitude(longitude);
            config_longitude.save();
            if let Some(prayer_result) =
                refresh_prayers(&config_longitude, &list_box_longitude, &notices_longitude)
            {
                update_local_relative_estimation_toast(
                    &notices_longitude,
                    &prayer_result,
                    &window_longitude,
                );
            }
        });

    let status_row = adw::ActionRow::builder()
        .title(tr("Location Status"))
        .visible(false)
        .build();
    status_row.add_css_class("error");
    let status_row_clone = status_row.clone();
    let status_row_clone2 = status_row.clone();

    let city_row = adw::EntryRow::builder().title(tr("City Search")).build();

    if config.location_mode() == LocationMode::City {
        let label = location::display_city_label(
            config.active_location().city_name.as_deref(),
            &selected_language,
        );
        if let Some(text) = label {
            city_row.set_text(&text);
        }
    }

    let city_button = Button::with_label(&tr("Search"));
    city_button.set_valign(gtk::Align::Center);
    city_button.set_halign(gtk::Align::End);
    city_button.set_hexpand(false);
    city_button.set_vexpand(false);
    let city_tx = loc_tx.clone();
    let current_language_search = current_language.clone();
    let pending_city_search_for_request = pending_city_search.clone();
    let config_for_city_request = config.clone();

    let city_row_clone = city_row.clone();
    let status_row_c = status_row_clone.clone();
    let perform_search = Rc::new(move || {
        if let Some(handle) = pending_city_search_for_request.borrow_mut().take() {
            handle.abort();
        }
        let query = city_row_clone.text().to_string();
        if query.trim().is_empty() {
            return;
        }

        let language = current_language_search.borrow().clone();

        city_row_clone.remove_css_class("error");
        city_row_clone.remove_css_class("success");
        status_row_c.set_visible(false);

        let sender = city_tx.clone();
        let city_row_for_update = city_row_clone.clone();
        let status_row_async_c = status_row_c.clone();
        let requested_mode = config_for_city_request.location_mode();
        let requested_source = config_for_city_request.prayer_times_source();
        let config_for_completion = config_for_city_request.clone();
        let current_language_for_completion = current_language_search.clone();

        let handle = gtk::glib::spawn_future_local(async move {
            let search_result = location::search_city(&query, &language).await;
            if let Err(err) = &search_result {
                log::error!("City search failed: {}", err);
            }
            // Recheck the active choice after the await so a mode, source, or language change cannot leave a stale row.
            let matches_active_choice = config_for_completion.location_mode() == requested_mode
                && config_for_completion.prayer_times_source() == requested_source
                && *current_language_for_completion.borrow() == language;
            if !matches_active_choice {
                return;
            }
            match search_result {
                Ok((latitude, longitude, name, _timezone)) => {
                    let _ = sender.send(location::LocationUpdate {
                        latitude,
                        longitude,
                        city_name: Some(name.clone()),
                        requested_mode,
                        requested_source,
                    });
                    city_row_for_update.set_text(&location::short_city_with_country(&name));
                    city_row_for_update.add_css_class("success");
                    status_row_async_c.set_visible(false);
                }
                Err(err) => {
                    city_row_for_update.add_css_class("error");
                    status_row_async_c.set_subtitle(&tr(&err));
                    status_row_async_c.set_visible(true);
                }
            }
        });
        *pending_city_search_for_request.borrow_mut() = Some(handle);
    });

    let search_fn = perform_search.clone();
    city_row.connect_entry_activated(move |row| {
        search_fn();
        finish_entry_row_interaction(row);
    });

    let search_fn_btn = perform_search.clone();
    city_button.connect_clicked(move |_| {
        search_fn_btn();
    });

    city_row.add_suffix(&city_button);

    let auto_row = adw::ActionRow::builder()
        .title(tr("Auto Detection"))
        .build();
    if let Some(name) = &config.active_location().city_name {
        auto_row.set_subtitle(&location::short_city_with_country(name));
    }
    let auto_button = Button::with_label(&tr("Update Now"));
    auto_button.set_valign(gtk::Align::Center);
    auto_button.set_halign(gtk::Align::End);
    auto_button.set_hexpand(false);
    auto_button.set_vexpand(false);

    let auto_tx = loc_tx.clone();
    let auto_row_clone = auto_row.clone();
    let status_row_auto = status_row_clone2;
    let current_language_auto = current_language.clone();
    let pending_auto_location_for_request = pending_auto_location.clone();
    let config_for_auto_request = config.clone();

    let auto_button_click = auto_button.clone();
    auto_button.connect_clicked(move |_| {
        if let Some(handle) = pending_auto_location_for_request.borrow_mut().take() {
            handle.abort();
        }
        let button_sensitivity =
            RestoreButtonSensitivity::disable_until_dropped(&auto_button_click);
        auto_row_clone.remove_css_class("error");
        auto_row_clone.remove_css_class("success");
        status_row_auto.set_visible(false);

        let sender = auto_tx.clone();
        let auto_row_for_update = auto_row_clone.clone();
        let status_for_update = status_row_auto.clone();

        let language = current_language_auto.borrow().clone();
        let requested_mode = config_for_auto_request.location_mode();
        let requested_source = config_for_auto_request.prayer_times_source();
        let config_for_completion = config_for_auto_request.clone();
        let current_language_for_completion = current_language_auto.clone();

        let handle = gtk::glib::spawn_future_local(async move {
            let _button_sensitivity = button_sensitivity;
            let auto_result = location::fetch_auto_location(&language).await;
            let matches_active_choice = config_for_completion.location_mode() == requested_mode
                && config_for_completion.prayer_times_source() == requested_source
                && *current_language_for_completion.borrow() == language;
            if !matches_active_choice {
                return;
            }
            match auto_result {
                Ok((latitude, longitude, name)) => {
                    let _ = sender.send(location::LocationUpdate {
                        latitude,
                        longitude,
                        city_name: Some(name.clone()),
                        requested_mode,
                        requested_source,
                    });
                    auto_row_for_update.set_subtitle(&location::short_city_with_country(&name));
                    auto_row_for_update.add_css_class("success");
                }
                Err(err) => {
                    log::error!("Auto-location failed: {}", err);
                    auto_row_for_update.add_css_class("error");
                    status_for_update.set_subtitle(&tr(&err));
                    status_for_update.set_visible(true);
                }
            }
        });
        *pending_auto_location_for_request.borrow_mut() = Some(handle);
    });

    auto_row.add_suffix(&auto_button);

    let source_items = [tr("Calculated (Offline)"), tr("Connected Mosque (URL)")];
    let source_refs: Vec<&str> = source_items.iter().map(|item| item.as_str()).collect();
    let source_model = StringList::new(&source_refs);
    let source_row = ComboRow::builder()
        .title(tr("Prayer Times Source"))
        .model(&source_model)
        .build();
    source_row.set_selected(match config.prayer_times_source() {
        PrayerTimesSource::Calculated => 0,
        PrayerTimesSource::Mawaqit => 1,
    });
    location_group.add(&source_row);

    let url_row = adw::EntryRow::builder()
        .title(tr("Connected Mosque URL (mawaqit.net)"))
        .visible(config.prayer_times_source() == PrayerTimesSource::Mawaqit)
        .build();
    if let Some(url) = &config.mawaqit_url() {
        url_row.set_text(url);
    } else if let Some(cache) = config.mawaqit_cache().as_ref() {
        url_row.set_text(&cache.url);
    }
    location_group.add(&url_row);

    let auto_refresh_row = adw::SwitchRow::builder()
        .title(tr("Auto refresh daily"))
        .subtitle(tr(
            "Refresh mosque prayer times once per day while the app is open.",
        ))
        .visible(config.prayer_times_source() == PrayerTimesSource::Mawaqit)
        .build();
    auto_refresh_row.set_active(config.mawaqit_auto_refresh_daily());
    location_group.add(&auto_refresh_row);

    let mawaqit_status_row = adw::ActionRow::builder()
        .title(tr("Connected Mosque"))
        .visible(config.prayer_times_source() == PrayerTimesSource::Mawaqit)
        .build();
    if let Some(cache) = config.mawaqit_cache().as_ref() {
        let title = mawaqit_status_title(cache);
        mawaqit_status_row.set_subtitle(&mawaqit_status_subtitle(
            cache,
            &selected_language,
            crate::time::effective_today(&config),
        ));
        mawaqit_status_row.set_title(&title);
    } else {
        mawaqit_status_row.set_subtitle(&tr("Not configured"));
    }

    let refresh_button = Button::with_label(&tr("Refresh now"));
    refresh_button.set_valign(gtk::Align::Center);
    refresh_button.set_halign(gtk::Align::End);
    mawaqit_status_row.add_suffix(&refresh_button);
    location_group.add(&mawaqit_status_row);

    location_group.add(&mode_row);
    location_group.add(&latitude_row);
    location_group.add(&longitude_row);
    location_group.add(&city_row);
    location_group.add(&auto_row);
    location_group.add(&status_row);

    let config_for_auto = config.clone();
    auto_refresh_row.connect_active_notify(move |row| {
        config_for_auto.set_mawaqit_auto_refresh_daily(row.is_active());
        config_for_auto.save();
    });

    let config_for_source = config.clone();
    let list_box_for_source = list_box_rc.clone();
    let notices_for_source = estimation_notices.clone();
    let url_row_for_source = url_row.clone();
    let auto_row_for_source = auto_refresh_row.clone();
    let status_for_source = mawaqit_status_row.clone();
    let refresh_button_for_source = refresh_button.clone();
    let window_for_source = window.clone();
    let sync_lock_for_source = sync_lock.clone();
    source_row.connect_selected_notify(move |row| {
        if sync_lock_for_source.get() {
            return;
        }
        let show = row.selected() == 1;
        config_for_source.set_prayer_times_source(if show {
            crate::config::PrayerTimesSource::Mawaqit
        } else {
            crate::config::PrayerTimesSource::Calculated
        });
        config_for_source.save();
        url_row_for_source.set_visible(show);
        auto_row_for_source.set_visible(show);
        status_for_source.set_visible(show);
        refresh_button_for_source.set_visible(show);
        trigger_sync_for_source();
        if let Some(prayer_result) = refresh_prayers(
            &config_for_source,
            &list_box_for_source,
            &notices_for_source,
        ) {
            update_local_relative_estimation_toast(
                &notices_for_source,
                &prayer_result,
                &window_for_source,
            );
        }
    });

    let config_for_fetch = config.clone();
    let list_box_for_fetch = list_box_rc.clone();
    let notices_for_fetch = estimation_notices.clone();
    let status_for_fetch = mawaqit_status_row.clone();
    let url_row_for_fetch = url_row.clone();
    let loc_tx_for_fetch = loc_tx.clone();
    let current_language_for_fetch = current_language.clone();
    let refresh_calendar_for_fetch = refresh_calendar.clone();
    let window_for_fetch = window.clone();
    let pending_mawaqit_fetch_for_request = pending_mawaqit_fetch.clone();
    let pending_mawaqit_city_for_request = pending_mawaqit_city.clone();
    let do_fetch: Rc<dyn Fn()> = Rc::new(move || {
        // A new attempt owns the status row even if its URL is empty or the old fetch is still in flight.
        if let Some(handle) = pending_mawaqit_fetch_for_request.borrow_mut().take() {
            handle.abort();
        }
        if let Some(handle) = pending_mawaqit_city_for_request.borrow_mut().take() {
            handle.abort();
        }
        let url_text = url_row_for_fetch.text().to_string();
        if url_text.trim().is_empty() {
            status_for_fetch.set_subtitle(&tr("Invalid Mawaqit URL"));
            status_for_fetch.add_css_class("error");
            return;
        }
        status_for_fetch.remove_css_class("error");
        status_for_fetch.set_subtitle(&tr("Fetching..."));
        let manual_fetch_guard = crate::mawaqit::ManualFetchGuard::begin();
        let config_for_mawaqit_save = config_for_fetch.clone();
        let requested_mode = config_for_mawaqit_save.location_mode();
        let requested_source = config_for_mawaqit_save.prayer_times_source();
        let list_box = list_box_for_fetch.clone();
        let notices_save = notices_for_fetch.clone();
        let status = status_for_fetch.clone();
        let sender = loc_tx_for_fetch.clone();
        let refresh_calendar_fetch = refresh_calendar_for_fetch.clone();
        let window_bg = window_for_fetch.clone();
        let trigger_sync_fetch = trigger_sync_for_fetch.clone();
        let url_row_for_fetch_result = url_row_for_fetch.clone();
        let pending_mawaqit_city_for_resolve = pending_mawaqit_city_for_request.clone();
        let language_for_fetch = current_language_for_fetch.clone();
        let handle = gtk::glib::spawn_future_local(async move {
            let _manual_fetch_guard = manual_fetch_guard;
            let fetch_result = crate::mawaqit::fetch_mawaqit_cache(&url_text).await;
            let language = language_for_fetch.borrow().clone();
            if url_row_for_fetch_result.text() != url_text {
                if let Some(cache) = config_for_mawaqit_save.mawaqit_cache().as_ref() {
                    let title = mawaqit_status_title(cache);
                    status.set_title(&title);
                    status.set_subtitle(&mawaqit_status_subtitle(
                        cache,
                        &language,
                        crate::time::effective_today(&config_for_mawaqit_save),
                    ));
                } else {
                    status.set_title(&tr("Connected Mosque"));
                    status.set_subtitle(&tr("Not configured"));
                }
                status.remove_css_class("error");
                return;
            }
            match fetch_result {
                Ok(cache) => {
                    config_for_mawaqit_save.set_mawaqit_url(Some(cache.url.clone()));
                    config_for_mawaqit_save.set_mawaqit_cache(Some(cache.clone()));
                    let request_is_current = config_for_mawaqit_save.prayer_times_source()
                        == requested_source
                        && config_for_mawaqit_save.location_mode() == requested_mode;
                    let mut fetched_coordinates: Option<(f64, f64)> = None;
                    if request_is_current
                        && let (Some(latitude), Some(longitude)) = (cache.latitude, cache.longitude)
                    {
                        config_for_mawaqit_save.set_latitude(latitude);
                        config_for_mawaqit_save.set_longitude(longitude);
                        fetched_coordinates = Some((latitude, longitude));
                    }
                    config_for_mawaqit_save.save();
                    if let (Some(latitude), Some(longitude)) = (cache.latitude, cache.longitude) {
                        let config_for_mawaqit_resolve = config_for_mawaqit_save.clone();
                        let inner_sender = sender.clone();
                        let language_for_city = language.clone();
                        let resolved_url = cache.url.clone();
                        let resolve_mode = requested_mode.clone();
                        let resolve_source = requested_source.clone();
                        let resolve_handle = gtk::glib::spawn_future_local(async move {
                            if let Some(name) = crate::location::resolve_mawaqit_city(
                                latitude,
                                longitude,
                                &language_for_city,
                            )
                            .await
                            {
                                if config_for_mawaqit_resolve.mawaqit_url().as_deref()
                                    != Some(resolved_url.as_str())
                                {
                                    return;
                                }
                                if let Some(mut stored_cache) =
                                    config_for_mawaqit_resolve.mawaqit_cache()
                                {
                                    stored_cache.resolved_city = Some(name);
                                    config_for_mawaqit_resolve
                                        .set_mawaqit_cache(Some(stored_cache));
                                    config_for_mawaqit_resolve.save();
                                }
                                let _ = inner_sender.send(location::LocationUpdate {
                                    latitude,
                                    longitude,
                                    city_name: None,
                                    requested_mode: resolve_mode,
                                    requested_source: resolve_source,
                                });
                            }
                        });
                        *pending_mawaqit_city_for_resolve.borrow_mut() = Some(resolve_handle);
                    }
                    if let Some((latitude, longitude)) = fetched_coordinates {
                        let _ = sender.send(location::LocationUpdate {
                            latitude,
                            longitude,
                            city_name: None,
                            requested_mode,
                            requested_source,
                        });
                    }
                    let title = mawaqit_status_title(&cache);
                    status.set_title(&title);
                    status.set_subtitle(&mawaqit_status_subtitle(
                        &cache,
                        &language,
                        crate::time::effective_today(&config_for_mawaqit_save),
                    ));
                    status.remove_css_class("error");
                    if let Some(prayer_result) =
                        refresh_prayers(&config_for_mawaqit_save, &list_box, &notices_save)
                    {
                        update_local_relative_estimation_toast(
                            &notices_save,
                            &prayer_result,
                            &window_bg,
                        );
                    }
                    refresh_calendar_fetch();
                    trigger_sync_fetch();
                }
                Err(err) => {
                    status.add_css_class("error");
                    status.set_subtitle(&tr(&err));
                }
            }
        });
        *pending_mawaqit_fetch_for_request.borrow_mut() = Some(handle);
    });

    let do_fetch_btn = do_fetch.clone();
    refresh_button.connect_clicked(move |_| {
        do_fetch_btn();
    });
    let do_fetch_entry = do_fetch.clone();
    url_row.connect_entry_activated(move |row| {
        do_fetch_entry();
        finish_entry_row_interaction(row);
    });

    let travel_group = PreferencesGroup::builder()
        .title(gtk::glib::markup_escape_text(&tr("Timezone & Travel")))
        .description(gtk::glib::markup_escape_text(&tr(
            "Override the timezone for prayer time calculations.",
        )))
        .build();
    travel_group.set_margin_top(12);
    travel_group.set_margin_bottom(24);
    settings_box.append(&travel_group);

    let timezone_mode_strings = [
        tr("Automatic (System)"),
        tr("Custom Timezone (IANA)"),
        tr("Manual UTC Offset"),
    ];
    let timezone_mode_slices: Vec<&str> = timezone_mode_strings
        .iter()
        .map(|item| item.as_str())
        .collect();
    let timezone_modes = StringList::new(&timezone_mode_slices);
    let timezone_mode_row = ComboRow::builder()
        .title(tr("Timezone Mode"))
        .subtitle(tr("How prayer times are adjusted for your timezone."))
        .model(&timezone_modes)
        .build();

    let current_timezone_mode = config.timezone_mode();
    let timezone_init_selected = match &current_timezone_mode {
        TimezoneMode::Auto => 0u32,
        TimezoneMode::Named(_) => 1,
        TimezoneMode::UtcOffset(_) => 2,
    };
    timezone_mode_row.set_selected(timezone_init_selected);
    travel_group.add(&timezone_mode_row);

    let timezone_named_init = match &current_timezone_mode {
        TimezoneMode::Named(timezone_name) => timezone_name.clone(),
        _ => location::system_time_zone_id().unwrap_or_default(),
    };

    let timezone_named_label =
        location::localized_time_zone_label(&timezone_named_init, &selected_language);
    let timezone_named_row = adw::ActionRow::builder()
        .title(tr("IANA Timezone"))
        .subtitle(if timezone_named_label.is_empty() {
            &timezone_named_init
        } else {
            &timezone_named_label
        })
        .activatable(true)
        .visible(timezone_init_selected == 1)
        .build();
    timezone_named_row.add_prefix(&gtk::Image::from_icon_name("mark-location-symbolic"));
    let timezone_named_arrow = gtk::Image::from_icon_name("go-next-symbolic");
    timezone_named_row.add_suffix(&timezone_named_arrow);
    travel_group.add(&timezone_named_row);

    let config_for_timezone_named = config.clone();
    let list_box_timezone_named = list_box_rc.clone();
    let notices_timezone_named = estimation_notices.clone();
    let timezone_mode_row_for_apply = timezone_mode_row.clone();
    let timezone_gesture_click = gtk::GestureClick::builder()
        .button(gtk::gdk::BUTTON_PRIMARY)
        .build();
    let timezone_named_row_for_gesture = timezone_named_row.clone();
    let window_timezone_gesture = window.clone();
    let config_for_timezone_dialog = config_for_timezone_named.clone();
    let list_box_timezone_gesture = list_box_timezone_named.clone();
    let current_language_tz_gesture = current_language.clone();
    timezone_gesture_click.connect_pressed(move |_, _, _, _| {
        if timezone_mode_row_for_apply.selected() != 1 {
            return;
        }
        let on_select = {
            let config_for_tz = config_for_timezone_dialog.clone();
            let list_box_timezone_gesture_c = list_box_timezone_gesture.clone();
            let win = window_timezone_gesture.clone();
            let row = timezone_named_row_for_gesture.clone();
            let language_rc = current_language_tz_gesture.clone();
            let notices_tz_gesture = notices_timezone_named.clone();
            Rc::new(move |zone: &str| {
                let language = language_rc.borrow().clone();
                let label = location::localized_time_zone_label(zone, &language);
                let subtitle = if label.is_empty() {
                    zone.to_string()
                } else {
                    label
                };
                row.set_subtitle(&subtitle);
                config_for_tz.set_timezone_mode(TimezoneMode::Named(zone.to_string()));
                config_for_tz.save();
                if let Some(prayer_result) = refresh_prayers(
                    &config_for_tz,
                    &list_box_timezone_gesture_c,
                    &notices_tz_gesture,
                ) {
                    update_local_relative_estimation_toast(
                        &notices_tz_gesture,
                        &prayer_result,
                        &win,
                    );
                }
            })
        };
        let root_parent = timezone_named_row_for_gesture
            .root()
            .and_then(|root| root.downcast::<adw::ApplicationWindow>().ok());
        if let Some(parent_window) = root_parent {
            let language = current_language_tz_gesture.borrow().clone();
            crate::tz_dialog::open_tz_dialog(&parent_window, on_select, &language);
        }
    });
    timezone_named_row.add_controller(timezone_gesture_click);

    let timezone_offset_adjustment = gtk::Adjustment::new(0.0, -12.0, 14.0, 0.5, 0.0, 0.0);
    if let TimezoneMode::UtcOffset(mins) = &current_timezone_mode {
        timezone_offset_adjustment.set_value(*mins as f64 / 60.0);
    }
    let timezone_offset_row = adw::SpinRow::builder()
        .title(tr("UTC Offset (hours)"))
        .subtitle(tr("Example: +2.0 for UTC+2, -5.0 for UTC-5"))
        .adjustment(&timezone_offset_adjustment)
        .digits(1)
        .visible(timezone_init_selected == 2)
        .build();
    travel_group.add(&timezone_offset_row);

    let timezone_named_vis = timezone_named_row.clone();
    let timezone_offset_vis = timezone_offset_row.clone();
    let config_for_timezone_mode = config.clone();
    let list_box_timezone = list_box_rc.clone();
    let notices_timezone = estimation_notices.clone();
    let timezone_offset_adjustment_for_mode = timezone_offset_adjustment.clone();
    let window_timezone = window.clone();
    let sync_lock_for_timezone_mode = sync_lock.clone();
    timezone_mode_row.connect_selected_notify(move |combo| {
        if sync_lock_for_timezone_mode.get() {
            return;
        }
        let selected_index = combo.selected();
        timezone_named_vis.set_visible(selected_index == 1);
        timezone_offset_vis.set_visible(selected_index == 2);
        let new_mode = match selected_index {
            1 => {
                let existing = match config_for_timezone_mode.timezone_mode() {
                    TimezoneMode::Named(name) if !name.trim().is_empty() => Some(name),
                    _ => None,
                };
                if let Some(name) = existing {
                    TimezoneMode::Named(name)
                } else if let Some(name) = location::system_time_zone_id() {
                    TimezoneMode::Named(name)
                } else {
                    TimezoneMode::Auto
                }
            }
            2 => {
                TimezoneMode::UtcOffset((timezone_offset_adjustment_for_mode.value() * 60.0) as i32)
            }
            _ => TimezoneMode::Auto,
        };
        config_for_timezone_mode.set_timezone_mode(new_mode);
        config_for_timezone_mode.save();
        if let Some(prayer_result) = refresh_prayers(
            &config_for_timezone_mode,
            &list_box_timezone,
            &notices_timezone,
        ) {
            update_local_relative_estimation_toast(
                &notices_timezone,
                &prayer_result,
                &window_timezone,
            );
        }
    });

    let config_for_timezone_offset = config.clone();
    let list_box_timezone_offset = list_box_rc.clone();
    let notices_timezone_offset = estimation_notices.clone();
    let window_timezone_offset = window.clone();
    timezone_offset_adjustment.connect_value_changed(move |adjustment| {
        if let TimezoneMode::UtcOffset(_) = config_for_timezone_offset.timezone_mode() {
            config_for_timezone_offset.set_timezone_mode(crate::config::TimezoneMode::UtcOffset(
                (adjustment.value() * 60.0) as i32,
            ));
            config_for_timezone_offset.save();
            if let Some(prayer_result) = refresh_prayers(
                &config_for_timezone_offset,
                &list_box_timezone_offset,
                &notices_timezone_offset,
            ) {
                update_local_relative_estimation_toast(
                    &notices_timezone_offset,
                    &prayer_result,
                    &window_timezone_offset,
                );
            }
        }
    });

    let calc_group = PreferencesGroup::builder()
        .title(gtk::glib::markup_escape_text(&tr("Calculation")))
        .build();
    calc_group.set_margin_top(12);
    calc_group.set_margin_bottom(24);
    settings_box.append(&calc_group);

    let hijri_offset_adjustment =
        gtk::Adjustment::new(config.hijri_offset() as f64, -2.0, 2.0, 1.0, 0.0, 0.0);
    let hijri_row = adw::SpinRow::builder()
        .title(tr("Hijri Date Correction"))
        .subtitle(tr("Adjust Hijri date by +/- days"))
        .adjustment(&hijri_offset_adjustment)
        .digits(0)
        .build();

    let config_hijri = config.clone();
    let refresh_calendar_hijri = refresh_calendar.clone();
    hijri_offset_adjustment.connect_value_changed(move |adjustment| {
        config_hijri.set_hijri_offset(adjustment.value() as i64);
        config_hijri.save();
        refresh_calendar_hijri();
    });
    calc_group.add(&hijri_row);

    let methods_strings = [
        tr("MWL"),
        tr("ISNA"),
        tr("Egypt"),
        tr("Makkah"),
        tr("Karachi"),
        tr("Dubai"),
        tr("MoonsightingCommittee"),
        tr("Kuwait"),
        tr("Qatar"),
        tr("Singapore"),
        tr("Turkey"),
        tr("KEMENAG"),
        tr("France (UOIF)"),
        tr("Algeria"),
    ];
    let methods_slices: Vec<&str> = methods_strings.iter().map(|item| item.as_str()).collect();
    let methods = StringList::new(&methods_slices);
    let method_row = ComboRow::builder()
        .title(tr("Calculation Method"))
        .model(&methods)
        .build();

    let current_method = config.method();
    method_row.set_selected(match current_method {
        CalculationMethod::MWL => 0,
        CalculationMethod::ISNA => 1,
        CalculationMethod::Egypt => 2,
        CalculationMethod::Makkah => 3,
        CalculationMethod::Karachi => 4,
        CalculationMethod::Dubai => 5,
        CalculationMethod::MoonsightingCommittee => 6,
        CalculationMethod::Kuwait => 7,
        CalculationMethod::Qatar => 8,
        CalculationMethod::Singapore => 9,
        CalculationMethod::Turkey => 10,
        CalculationMethod::Kemenag => 11,
        CalculationMethod::France => 12,
        CalculationMethod::Algeria => 13,
    });

    let config_method = config.clone();
    let list_box_method = list_box_rc.clone();
    let notices_method = estimation_notices.clone();
    let window_method = window.clone();
    method_row.connect_selected_notify(move |combo| {
        let method = match combo.selected() {
            0 => CalculationMethod::MWL,
            1 => CalculationMethod::ISNA,
            2 => CalculationMethod::Egypt,
            3 => CalculationMethod::Makkah,
            4 => CalculationMethod::Karachi,
            5 => CalculationMethod::Dubai,
            6 => CalculationMethod::MoonsightingCommittee,
            7 => CalculationMethod::Kuwait,
            8 => CalculationMethod::Qatar,
            9 => CalculationMethod::Singapore,
            10 => CalculationMethod::Turkey,
            11 => CalculationMethod::Kemenag,
            12 => CalculationMethod::France,
            13 => CalculationMethod::Algeria,
            _ => CalculationMethod::MWL,
        };
        config_method.set_method(method);
        config_method.save();
        if let Some(prayer_result) =
            refresh_prayers(&config_method, &list_box_method, &notices_method)
        {
            update_local_relative_estimation_toast(&notices_method, &prayer_result, &window_method);
        }
    });
    calc_group.add(&method_row);

    let latitude_row_visibility = latitude_row.clone();
    let longitude_row_visibility = longitude_row.clone();
    let city_row_visibility = city_row.clone();
    let auto_row_visibility = auto_row.clone();

    let update_visibility = Rc::new(move |mode: &LocationMode| {
        latitude_row_visibility.set_visible(*mode == LocationMode::Manual);
        longitude_row_visibility.set_visible(*mode == LocationMode::Manual);
        city_row_visibility.set_visible(*mode == LocationMode::City);
        auto_row_visibility.set_visible(*mode == LocationMode::Auto);
    });

    update_visibility(&current_mode);

    let update_vis_clone = update_visibility.clone();
    let config_mode = config.clone();
    let list_box_mode = list_box_rc.clone();
    let notices_mode = estimation_notices.clone();
    let source_row_for_mode = source_row.clone();
    let url_row_for_mode = url_row.clone();
    let auto_row_for_mode = auto_refresh_row.clone();
    let status_row_for_mode = mawaqit_status_row.clone();
    let refresh_button_for_mode = refresh_button.clone();
    let window_mode = window.clone();
    let sync_lock_for_mode = sync_lock.clone();
    let trigger_sync_for_mode = trigger_sync.clone();
    mode_row.connect_selected_notify(move |combo| {
        if sync_lock_for_mode.get() {
            return;
        }
        let mode = match combo.selected() {
            0 => LocationMode::Manual,
            1 => LocationMode::City,
            2 => LocationMode::Auto,
            _ => LocationMode::Manual,
        };
        let was_mawaqit = config_mode.prayer_times_source() == PrayerTimesSource::Mawaqit;
        if was_mawaqit {
            config_mode.set_prayer_times_source(crate::config::PrayerTimesSource::Calculated);
        }
        config_mode.set_location_mode(mode.clone());
        config_mode.save();
        if was_mawaqit {
            source_row_for_mode.set_selected(0);
            url_row_for_mode.set_visible(false);
            auto_row_for_mode.set_visible(false);
            status_row_for_mode.set_visible(false);
            refresh_button_for_mode.set_visible(false);
        }
        update_vis_clone(&mode);
        if let Some(prayer_result) = refresh_prayers(&config_mode, &list_box_mode, &notices_mode) {
            update_local_relative_estimation_toast(&notices_mode, &prayer_result, &window_mode);
        }
        trigger_sync_for_mode();
    });

    let madhab_strings = [tr("Shafi (Maliki/Hanbali)"), tr("Hanafi")];
    let madhab_slices: Vec<&str> = madhab_strings.iter().map(|item| item.as_str()).collect();
    let madhabs = StringList::new(&madhab_slices);
    let madhab_row = ComboRow::builder()
        .title(tr("Asr Calculation (Madhab)"))
        .model(&madhabs)
        .build();

    let current_madhab = config.madhab();
    if current_madhab == MadhabChoice::Hanafi {
        madhab_row.set_selected(1);
    } else {
        madhab_row.set_selected(0);
    }

    let config_madhab = config.clone();
    let list_box_madhab = list_box_rc.clone();
    let notices_madhab = estimation_notices.clone();
    let window_madhab = window.clone();
    madhab_row.connect_selected_notify(move |combo| {
        let index = combo.selected();
        let madhab_choice = if index == 1 {
            MadhabChoice::Hanafi
        } else {
            MadhabChoice::Shafi
        };
        config_madhab.set_madhab(madhab_choice);
        config_madhab.save();
        if let Some(prayer_result) =
            refresh_prayers(&config_madhab, &list_box_madhab, &notices_madhab)
        {
            update_local_relative_estimation_toast(&notices_madhab, &prayer_result, &window_madhab);
        }
    });
    calc_group.add(&madhab_row);

    let high_latitude_strings = [
        tr("Auto (Recommended)"),
        tr("Middle of the Night"),
        tr("Seventh of the Night"),
        tr("Twilight Angle"),
        tr("Local Relative Estimation"),
    ];
    let high_latitude_slices: Vec<&str> = high_latitude_strings
        .iter()
        .map(|item| item.as_str())
        .collect();
    let high_latitude_model = StringList::new(&high_latitude_slices);
    let high_latitude_row = ComboRow::builder()
        .title(tr("Fajr/Isha Approximation"))
        .model(&high_latitude_model)
        .build();

    match config.high_latitude_rule() {
        HighLatitudeChoice::Auto => high_latitude_row.set_selected(0),
        HighLatitudeChoice::MiddleOfTheNight => high_latitude_row.set_selected(1),
        HighLatitudeChoice::SeventhOfTheNight => high_latitude_row.set_selected(2),
        HighLatitudeChoice::TwilightAngle => high_latitude_row.set_selected(3),
        HighLatitudeChoice::LocalRelativeEstimation => high_latitude_row.set_selected(4),
    }

    let config_high_latitude = config.clone();
    let list_box_high_latitude = list_box_rc.clone();
    let notices_high_latitude = estimation_notices.clone();
    let window_high_latitude = window.clone();
    let high_latitude_updating = Rc::new(Cell::new(false));
    let high_latitude_updating_inner = high_latitude_updating.clone();
    high_latitude_row.connect_selected_notify(move |combo| {
        if high_latitude_updating_inner.get() {
            return;
        }
        let choice = match combo.selected() {
            0 => HighLatitudeChoice::Auto,
            1 => HighLatitudeChoice::MiddleOfTheNight,
            2 => HighLatitudeChoice::SeventhOfTheNight,
            3 => HighLatitudeChoice::TwilightAngle,
            4 => HighLatitudeChoice::LocalRelativeEstimation,
            _ => HighLatitudeChoice::Auto,
        };
        config_high_latitude.set_high_latitude_rule(choice);
        config_high_latitude.save();
        if let Some(prayer_result) = refresh_prayers(
            &config_high_latitude,
            &list_box_high_latitude,
            &notices_high_latitude,
        ) {
            if prayer_result.local_relative_estimation_blocked {
                high_latitude_updating_inner.set(true);
                combo.set_selected(0);
                high_latitude_updating_inner.set(false);
                config_high_latitude.set_high_latitude_rule(HighLatitudeChoice::Auto);
                config_high_latitude.save();
            }
            update_local_relative_estimation_toast(
                &notices_high_latitude,
                &prayer_result,
                &window_high_latitude,
            );
        }
    });

    let polar_strings = [tr("Nearest Latitude"), tr("Reference Latitude 45°")];
    let polar_slices: Vec<&str> = polar_strings.iter().map(|item| item.as_str()).collect();
    let polar_model = StringList::new(&polar_slices);
    let polar_row = ComboRow::builder()
        .title(tr("Polar Estimation Method"))
        .model(&polar_model)
        .build();

    match config.polar_estimation_method() {
        PolarEstimationMethod::NearestLatitude => polar_row.set_selected(0),
        PolarEstimationMethod::Reference45 => polar_row.set_selected(1),
    }

    let config_for_polar_estimation = config.clone();
    let list_box_pf = list_box_rc.clone();
    let notices_pf = estimation_notices.clone();
    let window_pf = window.clone();
    polar_row.connect_selected_notify(move |combo| {
        let choice = if combo.selected() == 0 {
            PolarEstimationMethod::NearestLatitude
        } else {
            PolarEstimationMethod::Reference45
        };
        config_for_polar_estimation.set_polar_estimation_method(choice);
        config_for_polar_estimation.save();
        if let Some(prayer_result) =
            refresh_prayers(&config_for_polar_estimation, &list_box_pf, &notices_pf)
        {
            update_local_relative_estimation_toast(&notices_pf, &prayer_result, &window_pf);
        }
    });
    // These two rules move out of the Calculation group. A group description can
    // only describe what the whole group is about, and Calculation also holds the
    // Hijri correction, the calculation method, and the Asr madhab. A ComboRow
    // cannot carry the explanation either: its subtitle shares a horizontal band
    // with the selected value and the drop-down arrow, so a long translation
    // squeezes the value until it ellipsizes.
    //
    // The group stays visible in every configuration and its rows go insensitive
    // when they do not apply, so greyed always means the same thing.
    let high_latitude_polar_group = PreferencesGroup::builder()
        .title(gtk::glib::markup_escape_text(&tr("High-Latitude & Polar Zones")))
        .description(gtk::glib::markup_escape_text(&tr(
            "How Fajr and Isha are estimated when the twilight angle is not reachable, and the fallback used where the sun never rises or sets.",
        )))
        .build();
    high_latitude_polar_group.set_margin_top(12);
    high_latitude_polar_group.set_margin_bottom(24);
    high_latitude_polar_group.add(&high_latitude_row);
    high_latitude_polar_group.add(&polar_row);
    settings_box.append(&high_latitude_polar_group);

    let high_latitude_row_clone = high_latitude_row.clone();
    let polar_row_clone = polar_row.clone();
    let update_high_latitude_rows = Rc::new(move |config: &AppConfig| {
        let state = high_latitude_row_state(config);
        high_latitude_row_clone.set_sensitive(state.high_latitude_sensitive);
        polar_row_clone.set_sensitive(state.polar_sensitive);
    });
    update_high_latitude_rows(&config);

    let update_high_latitude_rows_listen = update_high_latitude_rows.clone();
    let config_calculation = config.clone();
    crate::connect_to_properties(&config, crate::CONFIG_REFRESH_PROPERTIES, move || {
        update_high_latitude_rows_listen(&config_calculation)
    });

    let iqamah_group = PreferencesGroup::builder()
        .title(gtk::glib::markup_escape_text(&tr("Iqamah Delays")))
        .description(gtk::glib::markup_escape_text(&tr(
            "Minutes to wait after the Adhan before the Iqamah (second call to prayer).",
        )))
        .build();
    iqamah_group.set_margin_top(12);
    iqamah_group.set_margin_bottom(24);
    settings_box.append(&iqamah_group);

    let (notif_audio_heading, notif_audio_desc) = append_settings_section_heading(
        settings_box,
        &tr("Notifications & Audio"),
        Some(&tr(
            "Choose when and how you receive prayer reminders and the Adhan sound.",
        )),
        24,
    );
    let notif_audio_desc = notif_audio_desc.expect("notifications description label");

    let notif_group = PreferencesGroup::new();
    notif_group.set_margin_top(0);
    notif_group.set_margin_bottom(12);
    settings_box.append(&notif_group);

    let notify_toggle = adw::SwitchRow::builder()
        .title(tr("Pre-Prayer Alert"))
        .subtitle(tr("Get notified before the prayer time."))
        .build();
    notify_toggle.set_active(config.pre_prayer_notify());

    let iqamah_notify_toggle = adw::SwitchRow::builder()
        .title(tr("Iqamah Alert"))
        .subtitle(tr("Get notified when it's time for Iqamah."))
        .build();
    let adkar_toggle = adw::SwitchRow::builder()
        .title(tr("Adkar"))
        .subtitle(tr("Morning, evening, and night invocation reminders."))
        .build();

    iqamah_notify_toggle.set_active(config.iqamah_notify());
    adkar_toggle.set_active(config.adkar_notification_enabled());

    let notify_toggle_for_sync = notify_toggle.clone();
    let iqamah_toggle_for_sync = iqamah_notify_toggle.clone();
    let adkar_toggle_for_sync = adkar_toggle.clone();

    let adhan_only_toggle = adw::SwitchRow::builder()
        .title(tr("Adhan Only Mode"))
        .subtitle(tr(
            "Show only the Adhan notification. Disables all other notifications.",
        ))
        .build();
    adhan_only_toggle.set_active(config.adhan_only_mode());

    let sync_ui = move |enabled: bool| {
        notify_toggle_for_sync.set_sensitive(!enabled);
        iqamah_toggle_for_sync.set_sensitive(!enabled);
        adkar_toggle_for_sync.set_sensitive(!enabled);
        if enabled {
            notify_toggle_for_sync.set_active(false);
            iqamah_toggle_for_sync.set_active(false);
            adkar_toggle_for_sync.set_active(false);
        } else {
            notify_toggle_for_sync.set_active(true);
            iqamah_toggle_for_sync.set_active(true);
            adkar_toggle_for_sync.set_active(true);
        }
    };

    notify_toggle.set_sensitive(!config.adhan_only_mode());
    iqamah_notify_toggle.set_sensitive(!config.adhan_only_mode());
    adkar_toggle.set_sensitive(!config.adhan_only_mode());

    let config_for_adhan_only = config.clone();
    adhan_only_toggle.connect_active_notify(move |row| {
        let enabled = row.is_active();
        config_for_adhan_only.set_adhan_only_mode(enabled);
        if enabled {
            config_for_adhan_only.set_pre_prayer_notify(false);
            config_for_adhan_only.set_iqamah_notify(false);
            config_for_adhan_only.set_adkar_notification_enabled(false);
        } else {
            config_for_adhan_only.set_pre_prayer_notify(true);
            config_for_adhan_only.set_iqamah_notify(true);
            config_for_adhan_only.set_adkar_notification_enabled(true);
        }
        config_for_adhan_only.save();
        sync_ui(enabled);
    });

    notif_group.add(&notify_toggle);

    let notify_time = adw::SpinRow::builder()
        .title(tr("Alert Time"))
        .subtitle(tr("Minutes before prayer"))
        .adjustment(&gtk::Adjustment::new(
            config.pre_prayer_minutes() as f64,
            1.0,
            60.0,
            1.0,
            5.0,
            0.0,
        ))
        .digits(0)
        .build();

    let config_for_pre_prayer_minutes = config.clone();
    notify_time
        .adjustment()
        .connect_value_changed(move |adjustment| {
            let new_minutes = adjustment.value() as u32;
            config_for_pre_prayer_minutes.set_pre_prayer_minutes(new_minutes);
            config_for_pre_prayer_minutes.save();
        });
    notif_group.add(&notify_time);

    let time_row_clone = notify_time.clone();
    notify_toggle.connect_active_notify(move |row| {
        time_row_clone.set_visible(row.is_active());
    });
    notify_time.set_visible(config.pre_prayer_notify());

    notif_group.add(&iqamah_notify_toggle);
    notif_group.add(&adkar_toggle);
    notif_group.add(&adhan_only_toggle);

    let config_notify = config.clone();
    notify_toggle.connect_active_notify(move |row| {
        config_notify.set_pre_prayer_notify(row.is_active());
        config_notify.save();
    });

    let config_for_iqamah_notify = config.clone();
    iqamah_notify_toggle.connect_active_notify(move |row| {
        config_for_iqamah_notify.set_iqamah_notify(row.is_active());
        config_for_iqamah_notify.save();
    });

    let config_adkar = config.clone();
    adkar_toggle.connect_active_notify(move |row| {
        config_adkar.set_adkar_notification_enabled(row.is_active());
        config_adkar.save();
    });

    let test_notification_button = Button::builder()
        .label(tr("Test Notification"))
        .margin_top(12)
        .build();

    let config_for_test_notification = config.clone();
    let test_notification_update: Rc<dyn Fn(PlaybackState)> = Rc::new({
        let button = test_notification_button.clone();
        move |playback_state| {
            let view = settings_audio_button_view(playback_state, AdhanOrigin::TestNotification);
            apply_settings_audio_button_view(&button, view, &tr("Test Notification"));
        }
    });
    test_notification_update(crate::audio::playback_state());
    crate::audio::register_playback_state_callback(&test_notification_update);
    let test_notification_update_for_click = test_notification_update.clone();
    test_notification_button.connect_clicked(move |_| {
        let playback_state = crate::audio::playback_state();
        test_notification_update_for_click(playback_state);
        match playback_state {
            PlaybackState::Adhan(AdhanOrigin::TestNotification) => {
                crate::audio::stop_adhan_for_origin(AdhanOrigin::TestNotification);
            }
            PlaybackState::Adhan(_) => {}
            PlaybackState::Idle | PlaybackState::Recitation => {
                notifications::show_notification(
                    &tr("It's time for"),
                    &tr("This is a test notification from Khushu. May your prayers be accepted."),
                    notifications::NotificationKind::TestAdhan,
                    &tr("Open Khushu"),
                    Some(&tr("Stop Adhan")),
                );
                if !config_for_test_notification.adhan_muted() {
                    let path = config_for_test_notification
                        .adhan_sound_path()
                        .unwrap_or_else(|| "assets/audio/Madinah.mp3".to_string());
                    crate::audio::play_adhan(
                        &path,
                        config_for_test_notification.adhan_volume(),
                        AdhanOrigin::TestNotification,
                    );
                }
            }
        }
    });

    notif_group.add(&test_notification_button);

    let mut iqamah_rows = Vec::new();
    for (prayer_name, default_mins) in crate::config::DEFAULT_IQAMAH_MINUTES {
        let current = config
            .iqamah_minutes()
            .get(prayer_name)
            .copied()
            .unwrap_or(default_mins);
        let iqamah_adjustment = gtk::Adjustment::new(current as f64, 0.0, 60.0, 1.0, 5.0, 0.0);
        let iq_row = adw::SpinRow::builder()
            .title(tr(prayer_name))
            .subtitle(tr("Minutes"))
            .adjustment(&iqamah_adjustment)
            .digits(0)
            .build();
        iqamah_rows.push(iq_row.clone());
        iqamah_group.add(&iq_row);

        let config_for_iqamah_minutes = config.clone();
        let prayer_key = prayer_name.to_string();
        iqamah_adjustment.connect_value_changed(move |adjustment| {
            let mut mins = config_for_iqamah_minutes.iqamah_minutes();
            mins.insert(prayer_key.clone(), adjustment.value() as u32);
            config_for_iqamah_minutes.set_iqamah_minutes(mins);
            config_for_iqamah_minutes.save();
        });
    }

    let audio_group = PreferencesGroup::new();
    audio_group.set_margin_bottom(12);
    settings_box.append(&audio_group);

    let preset_files: Vec<String> = vec!["Madinah.mp3".to_string(), "Makkah.mp3".to_string()];

    let mut preset_labels: Vec<String> = Vec::new();
    preset_labels.push(tr("Default"));
    preset_labels.push(tr("Custom File..."));
    for name in &preset_files {
        preset_labels.push(adhan_preset_label(name));
    }

    let label_refs: Vec<&str> = preset_labels.iter().map(|item| item.as_str()).collect();
    let model = gtk::StringList::new(&label_refs);

    let sound_combo = ComboRow::builder()
        .title(tr("Adhan Sound"))
        .model(&model)
        .build();

    apply_sound_combo_state(
        &sound_combo,
        &preset_files,
        config.adhan_sound_path().as_deref(),
    );

    let window_clone_sound = window.clone();
    let config_sound = config.clone();
    let preset_files_clone = preset_files.clone();
    let sound_restoring_for_combo = Rc::new(Cell::new(false));
    let sound_dialog_generation = Rc::new(Cell::new(0_u64));

    let sound_restoring_for_notify = sound_restoring_for_combo.clone();
    let sound_generation_for_notify = sound_dialog_generation.clone();
    let config_for_sound_notify = config_sound.clone();
    sound_combo.connect_selected_notify(move |combo| {
        if sound_restoring_for_notify.get() {
            return;
        }
        let generation = sound_generation_for_notify.get().wrapping_add(1);
        sound_generation_for_notify.set(generation);
        let index = combo.selected() as usize;

        if index == 0 {
            config_for_sound_notify.set_adhan_sound_path(None);
            config_for_sound_notify.save();
            combo.set_subtitle(&tr("Using builtin default"));
        } else if index == 1 {
            // Restore the committed selection while the chooser is open so a
            // canceled or invalid pick never leaves Custom File displayed.
            sound_restoring_for_notify.set(true);
            apply_sound_combo_state(
                combo,
                &preset_files_clone,
                config_for_sound_notify.adhan_sound_path().as_deref(),
            );
            sound_restoring_for_notify.set(false);

            let file_filter = gtk::FileFilter::new();
            file_filter.set_name(Some(&tr("Audio Files")));
            file_filter.add_mime_type("audio/mpeg");
            file_filter.add_mime_type("audio/mp3");
            file_filter.add_mime_type("audio/ogg");

            let filters = gtk::gio::ListStore::new::<gtk::FileFilter>();
            filters.append(&file_filter);

            let dialog = gtk::FileDialog::builder()
                .title(tr("Select Adhan Sound"))
                .modal(true)
                .filters(&filters)
                .build();

            let combo_dialog = combo.clone();
            let parent_window = window_clone_sound.clone();
            let presets_for_dialog = preset_files_clone.clone();
            let config_for_dialog = config_for_sound_notify.clone();
            let restoring_for_dialog = sound_restoring_for_notify.clone();
            let generation_for_dialog = sound_generation_for_notify.clone();

            gtk::glib::spawn_future_local(async move {
                let Ok(file) = dialog.open_future(Some(&parent_window)).await else {
                    return;
                };
                let Some(path_str) = file
                    .path()
                    .and_then(|path| path.to_str().map(str::to_string))
                else {
                    return;
                };
                if generation_for_dialog.get() != generation {
                    return;
                }
                if !crate::audio::validate_audio_file(&path_str) {
                    if generation_for_dialog.get() == generation
                        && let Some(overlay) = find_toast_overlay(&parent_window)
                    {
                        overlay.add_toast(adw::Toast::new(&tr(
                            "File not usable or unsupported format",
                        )));
                    }
                    return;
                }
                if generation_for_dialog.get() != generation {
                    return;
                }
                config_for_dialog.set_adhan_sound_path(Some(path_str.clone()));
                config_for_dialog.save();
                restoring_for_dialog.set(true);
                apply_sound_combo_state(&combo_dialog, &presets_for_dialog, Some(&path_str));
                restoring_for_dialog.set(false);
            });
        } else {
            let mut path = PathBuf::from("assets/audio");
            let Some(file_name) = preset_files_clone.get(index - 2) else {
                return;
            };
            path.push(file_name);
            if let Some(path_str) = path.to_str() {
                config_for_sound_notify.set_adhan_sound_path(Some(path_str.to_string()));
                config_for_sound_notify.save();
                combo.set_subtitle(path_str);
            }
        }
    });

    audio_group.add(&sound_combo);

    let mute_toggle = adw::SwitchRow::builder()
        .title(tr("Mute Adhan"))
        .subtitle(tr("Silence the Adhan sound at prayer time."))
        .build();
    mute_toggle.set_active(config.adhan_muted());
    let config_mute = config.clone();
    mute_toggle.connect_active_notify(move |row| {
        config_mute.set_adhan_muted(row.is_active());
        config_mute.save();
    });
    audio_group.add(&mute_toggle);

    let volume_adjustment = gtk::Adjustment::new(
        (config.adhan_volume() * 100.0) as f64,
        0.0,
        100.0,
        5.0,
        10.0,
        0.0,
    );
    let volume_row = adw::SpinRow::builder()
        .title(tr("Adhan Volume"))
        .subtitle(tr("Volume level (0–100%)"))
        .adjustment(&volume_adjustment)
        .digits(0)
        .build();
    volume_row.set_visible(!config.adhan_muted());

    let config_vol = config.clone();
    volume_adjustment.connect_value_changed(move |adjustment| {
        config_vol.set_adhan_volume((adjustment.value() / 100.0) as f32);
        config_vol.save();
    });
    audio_group.add(&volume_row);

    let volume_row_clone = volume_row.clone();
    mute_toggle.connect_active_notify(move |row| {
        volume_row_clone.set_visible(!row.is_active());
    });

    let test_audio_button = Button::builder()
        .label(tr("Preview Adhan"))
        .margin_top(8)
        .build();

    let config_test = config.clone();
    let preview_adhan_update: Rc<dyn Fn(PlaybackState)> = Rc::new({
        let button = test_audio_button.clone();
        move |playback_state| {
            let view = settings_audio_button_view(playback_state, AdhanOrigin::Preview);
            apply_settings_audio_button_view(&button, view, &tr("Preview Adhan"));
        }
    });
    preview_adhan_update(crate::audio::playback_state());
    crate::audio::register_playback_state_callback(&preview_adhan_update);
    let preview_adhan_update_for_click = preview_adhan_update.clone();
    test_audio_button.connect_clicked(move |_| {
        let playback_state = crate::audio::playback_state();
        preview_adhan_update_for_click(playback_state);
        match playback_state {
            PlaybackState::Adhan(AdhanOrigin::Preview) => {
                crate::audio::stop_adhan_for_origin(AdhanOrigin::Preview);
            }
            PlaybackState::Adhan(_) => {}
            PlaybackState::Idle | PlaybackState::Recitation => {
                if config_test.adhan_muted() {
                    return;
                }
                let path = config_test
                    .adhan_sound_path()
                    .unwrap_or_else(|| "assets/audio/Madinah.mp3".to_string());
                crate::audio::play_adhan(&path, config_test.adhan_volume(), AdhanOrigin::Preview);
            }
        }
    });
    audio_group.add(&test_audio_button);

    let ctx = SettingsUiContext {
        config: config.clone(),
        sync_lock: sync_lock.clone(),

        general_heading,
        general_desc,
        language_row: language_row.clone(),
        language_model: language_model.clone(),
        theme_row: theme_row.clone(),
        theme_model: theme_model.clone(),
        time_format_row: time_format_row.clone(),
        time_format_model: time_format_model.clone(),
        autostart_toggle,
        panel_label_toggle,

        fonts_heading,
        fonts_desc,
        ui_font_row: ui_font_row.row.clone(),
        ui_font_reset: ui_font_row.reset_btn.clone(),
        ui_font_dialog: ui_font_row.dialog.clone(),
        arabic_font_row: arabic_font_row.row.clone(),
        arabic_font_reset: arabic_font_row.reset_btn.clone(),
        arabic_font_dialog: arabic_font_row.dialog.clone(),
        quran_font_row: quran_font_row.row.clone(),
        quran_font_reset: quran_font_row.reset_btn.clone(),
        quran_font_dialog: quran_font_row.dialog.clone(),

        prayer_setup_heading,
        prayer_setup_desc,
        location_group: location_group.clone(),
        mode_row: mode_row.clone(),
        mode_model: modes.clone(),
        latitude_row: latitude_row.clone(),
        longitude_row: longitude_row.clone(),
        status_row: status_row.clone(),
        city_row: city_row.clone(),
        city_button: city_button.clone(),
        auto_row: auto_row.clone(),
        auto_button: auto_button.clone(),
        source_row: source_row.clone(),
        source_model: source_model.clone(),
        url_row: url_row.clone(),
        auto_refresh_row: auto_refresh_row.clone(),
        mawaqit_status_row: mawaqit_status_row.clone(),
        refresh_button: refresh_button.clone(),

        travel_group: travel_group.clone(),
        timezone_mode_row: timezone_mode_row.clone(),
        timezone_mode_model: timezone_modes.clone(),
        timezone_named_row: timezone_named_row.clone(),
        timezone_offset_row: timezone_offset_row.clone(),

        calc_group: calc_group.clone(),
        hijri_row: hijri_row.clone(),
        method_row: method_row.clone(),
        method_model: methods.clone(),
        madhab_row: madhab_row.clone(),
        madhab_model: madhabs.clone(),
        high_latitude_row: high_latitude_row.clone(),
        high_latitude_model: high_latitude_model.clone(),
        polar_row: polar_row.clone(),
        polar_model: polar_model.clone(),
        high_latitude_polar_group: high_latitude_polar_group.clone(),

        iqamah_group: iqamah_group.clone(),
        iqamah_rows,

        notif_audio_heading,
        notif_audio_desc,
        notify_toggle: notify_toggle.clone(),
        notify_time: notify_time.clone(),
        iqamah_notify_toggle: iqamah_notify_toggle.clone(),
        adkar_toggle: adkar_toggle.clone(),
        adhan_only_toggle: adhan_only_toggle.clone(),
        test_notification_button: test_notification_button.clone(),

        sound_combo: sound_combo.clone(),
        sound_model: model.clone(),
        preset_files,
        sound_restoring: sound_restoring_for_combo,
        mute_toggle: mute_toggle.clone(),
        volume_row: volume_row.clone(),
        test_audio_button,
    };

    let ctx = Rc::new(RefCell::new(ctx));
    *ctx_slot.borrow_mut() = Some(ctx.clone());
    ctx.borrow().sync_location_and_timezone(&selected_language);

    (language_row, ctx)
}

pub fn update_settings_ui_lang(ctx: &SettingsUiContext, language: &str) {
    let app_config = &ctx.config;

    ctx.general_heading.set_label(&tr("General"));
    ctx.general_desc
        .set_label(&tr("Customize the app's appearance and startup behavior."));

    ctx.language_row.set_title(&tr("Language"));
    let language_items = [
        tr("System Default"),
        tr("English"),
        tr("Arabic"),
        tr("French"),
        tr("Spanish"),
        tr("Turkish"),
        tr("Indonesian"),
    ];
    let language_refs: Vec<&str> = language_items.iter().map(|item| item.as_str()).collect();
    ctx.language_model
        .splice(0, ctx.language_model.n_items(), &language_refs);

    ctx.theme_row.set_title(&tr("Theme"));
    let theme_items = [tr("System Default"), tr("Light"), tr("Dark")];
    let theme_refs: Vec<&str> = theme_items.iter().map(|item| item.as_str()).collect();
    ctx.theme_model
        .splice(0, ctx.theme_model.n_items(), &theme_refs);

    ctx.time_format_row.set_title(&tr("Time Format"));
    ctx.time_format_row.set_subtitle(&tr(
        "Auto follows the time convention of your selected language.",
    ));
    let time_format_items = [tr("Auto"), tr("24-hour"), tr("12-hour")];
    let time_format_refs: Vec<&str> = time_format_items.iter().map(|item| item.as_str()).collect();
    ctx.time_format_model
        .splice(0, ctx.time_format_model.n_items(), &time_format_refs);

    ctx.autostart_toggle.set_title(&tr("Start Automatically"));
    ctx.autostart_toggle
        .set_subtitle(&tr("Run Khushu in the background when you log in."));

    ctx.panel_label_toggle
        .set_title(&tr("Show Countdown Next to Tray Icon"));
    ctx.panel_label_toggle
        .set_subtitle(&tr("Shows the next prayer and time beside the icon on GNOME with the AppIndicator extension. Takes panel space."));

    ctx.fonts_heading.set_label(&tr("Fonts"));
    ctx.fonts_desc.set_label(&tr(
        "Choose the fonts used across the app. 'System default' follows your desktop font settings.",
    ));

    ctx.ui_font_row.set_title(&tr("UI Font"));
    let restore_font_label = tr("Restore to default");
    ctx.ui_font_reset
        .set_tooltip_text(Some(&restore_font_label));
    ctx.ui_font_reset
        .update_property(&[gtk::accessible::Property::Label(&restore_font_label)]);
    ctx.ui_font_dialog.set_title(&tr("Select Interface Font"));
    apply_font_row_subtitle(
        &ctx.ui_font_row,
        app_config.ui_font_family().as_deref(),
        None,
    );

    ctx.arabic_font_row.set_title(&tr("Arabic Font"));
    ctx.arabic_font_reset
        .set_tooltip_text(Some(&restore_font_label));
    ctx.arabic_font_reset
        .update_property(&[gtk::accessible::Property::Label(&restore_font_label)]);
    ctx.arabic_font_dialog.set_title(&tr("Select Arabic Font"));
    apply_font_row_subtitle(
        &ctx.arabic_font_row,
        app_config.arabic_font_family().as_deref(),
        Some("Used for Arabic content, such as the adkar texts."),
    );

    ctx.quran_font_row.set_title(&tr("Quran Font"));
    ctx.quran_font_reset
        .set_tooltip_text(Some(&restore_font_label));
    ctx.quran_font_reset
        .update_property(&[gtk::accessible::Property::Label(&restore_font_label)]);
    ctx.quran_font_dialog.set_title(&tr("Select Quran Font"));
    apply_font_row_subtitle(
        &ctx.quran_font_row,
        app_config.quran_font_family().as_deref(),
        Some("Must support Uthmani Quran script; otherwise verses may render incorrectly."),
    );

    ctx.prayer_setup_heading.set_label(&tr("Prayer Setup"));
    ctx.prayer_setup_desc.set_label(&tr("Set your location, prayer times source, timezone, calculation methods, and Iqamah delays for each prayer."));

    ctx.location_group
        .set_title(&gtk::glib::markup_escape_text(&tr("Location & Source")));
    ctx.location_group
        .set_description(Some(&gtk::glib::markup_escape_text(&tr(
            "Set your location and choose the prayer times data source.",
        ))));

    let mode_items = [
        tr("Manual Coordinates"),
        tr("City Selection"),
        tr("Auto (GPS/Network)"),
    ];
    let mode_refs: Vec<&str> = mode_items.iter().map(|item| item.as_str()).collect();
    ctx.mode_model
        .splice(0, ctx.mode_model.n_items(), &mode_refs);
    ctx.mode_row.set_title(&tr("Location Mode"));

    ctx.latitude_row.set_title(&tr("Latitude"));
    ctx.longitude_row.set_title(&tr("Longitude"));

    ctx.status_row.set_title(&tr("Location Status"));

    ctx.city_row.set_title(&tr("City Search"));
    ctx.city_button.set_label(&tr("Search"));

    if app_config.location_mode() == crate::config::LocationMode::City
        && let Some(text) =
            location::display_city_label(app_config.city_name().as_deref(), language)
    {
        ctx.city_row.set_text(&text);
    }

    ctx.auto_row.set_title(&tr("Auto Detection"));
    ctx.auto_button.set_label(&tr("Update Now"));

    if app_config.location_mode() == crate::config::LocationMode::Auto
        && let Some(name) = &app_config.city_name()
    {
        ctx.auto_row
            .set_subtitle(&location::short_city_with_country(name));
    }

    let source_items = [tr("Calculated (Offline)"), tr("Connected Mosque (URL)")];
    let source_refs: Vec<&str> = source_items.iter().map(|item| item.as_str()).collect();
    ctx.source_model
        .splice(0, ctx.source_model.n_items(), &source_refs);
    ctx.source_row.set_title(&tr("Prayer Times Source"));

    ctx.url_row
        .set_title(&tr("Connected Mosque URL (mawaqit.net)"));

    ctx.auto_refresh_row.set_title(&tr("Auto refresh daily"));
    ctx.auto_refresh_row.set_subtitle(&tr(
        "Refresh mosque prayer times once per day while the app is open.",
    ));

    if crate::mawaqit::manual_fetch_in_flight() {
        if let Some(cache) = app_config.mawaqit_cache().as_ref() {
            ctx.mawaqit_status_row
                .set_title(&mawaqit_status_title(cache));
        } else {
            ctx.mawaqit_status_row.set_title(&tr("Connected Mosque"));
        }
        ctx.mawaqit_status_row.remove_css_class("error");
        ctx.mawaqit_status_row.set_subtitle(&tr("Fetching..."));
    } else if let Some(cache) = app_config.mawaqit_cache().as_ref() {
        let title = mawaqit_status_title(cache);
        ctx.mawaqit_status_row.set_title(&title);
        ctx.mawaqit_status_row
            .set_subtitle(&mawaqit_status_subtitle(
                cache,
                language,
                crate::time::effective_today(app_config),
            ));
        ctx.mawaqit_status_row.remove_css_class("error");
    } else {
        ctx.mawaqit_status_row.set_title(&tr("Connected Mosque"));
        ctx.mawaqit_status_row.set_subtitle(&tr("Not configured"));
        ctx.mawaqit_status_row.remove_css_class("error");
    }
    ctx.refresh_button.set_label(&tr("Refresh now"));

    ctx.travel_group
        .set_title(&gtk::glib::markup_escape_text(&tr("Timezone & Travel")));
    ctx.travel_group
        .set_description(Some(&gtk::glib::markup_escape_text(&tr(
            "Override the timezone for prayer time calculations.",
        ))));

    let timezone_mode_items = [
        tr("Automatic (System)"),
        tr("Custom Timezone (IANA)"),
        tr("Manual UTC Offset"),
    ];
    let timezone_mode_refs: Vec<&str> = timezone_mode_items
        .iter()
        .map(|item| item.as_str())
        .collect();
    ctx.timezone_mode_model
        .splice(0, ctx.timezone_mode_model.n_items(), &timezone_mode_refs);
    ctx.timezone_mode_row.set_title(&tr("Timezone Mode"));
    ctx.timezone_mode_row
        .set_subtitle(&tr("How prayer times are adjusted for your timezone."));

    ctx.timezone_named_row.set_title(&tr("IANA Timezone"));
    let current_timezone = match app_config.timezone_mode() {
        TimezoneMode::Named(name) => name,
        _ => location::system_time_zone_id().unwrap_or_default(),
    };
    let timezone_label = location::localized_time_zone_label(&current_timezone, language);
    ctx.timezone_named_row
        .set_subtitle(if timezone_label.is_empty() {
            &current_timezone
        } else {
            &timezone_label
        });

    ctx.timezone_offset_row.set_title(&tr("UTC Offset (hours)"));
    ctx.timezone_offset_row
        .set_subtitle(&tr("Example: +2.0 for UTC+2, -5.0 for UTC-5"));

    ctx.calc_group
        .set_title(&gtk::glib::markup_escape_text(&tr("Calculation")));

    ctx.hijri_row.set_title(&tr("Hijri Date Correction"));
    ctx.hijri_row
        .set_subtitle(&tr("Adjust Hijri date by +/- days"));

    let method_items = [
        tr("MWL"),
        tr("ISNA"),
        tr("Egypt"),
        tr("Makkah"),
        tr("Karachi"),
        tr("Dubai"),
        tr("MoonsightingCommittee"),
        tr("Kuwait"),
        tr("Qatar"),
        tr("Singapore"),
        tr("Turkey"),
        tr("KEMENAG"),
        tr("France (UOIF)"),
        tr("Algeria"),
    ];
    let method_refs: Vec<&str> = method_items.iter().map(|item| item.as_str()).collect();
    ctx.method_model
        .splice(0, ctx.method_model.n_items(), &method_refs);
    ctx.method_row.set_title(&tr("Calculation Method"));

    let madhab_items = [tr("Shafi (Maliki/Hanbali)"), tr("Hanafi")];
    let madhab_refs: Vec<&str> = madhab_items.iter().map(|item| item.as_str()).collect();
    ctx.madhab_model
        .splice(0, ctx.madhab_model.n_items(), &madhab_refs);
    ctx.madhab_row.set_title(&tr("Asr Calculation (Madhab)"));

    ctx.high_latitude_row
        .set_title(&tr("Fajr/Isha Approximation"));
    let high_latitude_items = [
        tr("Auto (Recommended)"),
        tr("Middle of the Night"),
        tr("Seventh of the Night"),
        tr("Twilight Angle"),
        tr("Local Relative Estimation"),
    ];
    let high_latitude_refs: Vec<&str> = high_latitude_items
        .iter()
        .map(|item| item.as_str())
        .collect();
    ctx.high_latitude_model
        .splice(0, ctx.high_latitude_model.n_items(), &high_latitude_refs);

    ctx.polar_row.set_title(&tr("Polar Estimation Method"));
    let polar_items = [tr("Nearest Latitude"), tr("Reference Latitude 45°")];
    let polar_refs: Vec<&str> = polar_items.iter().map(|item| item.as_str()).collect();
    ctx.polar_model
        .splice(0, ctx.polar_model.n_items(), &polar_refs);

    ctx.high_latitude_polar_group
        .set_title(&gtk::glib::markup_escape_text(&tr(
            "High-Latitude & Polar Zones",
        )));
    ctx.high_latitude_polar_group
        .set_description(Some(&gtk::glib::markup_escape_text(&tr(
            "How Fajr and Isha are estimated when the twilight angle is not reachable, and the fallback used where the sun never rises or sets.",
        ))));

    ctx.iqamah_group
        .set_title(&gtk::glib::markup_escape_text(&tr("Iqamah Delays")));
    ctx.iqamah_group
        .set_description(Some(&gtk::glib::markup_escape_text(&tr(
            "Minutes to wait after the Adhan before the Iqamah (second call to prayer).",
        ))));

    let prayer_names = ["Fajr", "Dhuhr", "Asr", "Maghrib", "Isha"];
    for (prayer_index, name) in prayer_names.iter().enumerate() {
        if let Some(row) = ctx.iqamah_rows.get(prayer_index) {
            row.set_title(&tr(name));
            row.set_subtitle(&tr("Minutes"));
        }
    }

    ctx.notif_audio_heading
        .set_label(&tr("Notifications & Audio"));
    ctx.notif_audio_desc.set_label(&tr(
        "Choose when and how you receive prayer reminders and the Adhan sound.",
    ));

    ctx.notify_toggle.set_title(&tr("Pre-Prayer Alert"));
    ctx.notify_toggle
        .set_subtitle(&tr("Get notified before the prayer time."));

    ctx.notify_time.set_title(&tr("Alert Time"));
    ctx.notify_time.set_subtitle(&tr("Minutes before prayer"));

    ctx.iqamah_notify_toggle.set_title(&tr("Iqamah Alert"));
    ctx.iqamah_notify_toggle
        .set_subtitle(&tr("Get notified when it's time for Iqamah."));

    ctx.adkar_toggle.set_title(&tr("Adkar"));
    ctx.adkar_toggle
        .set_subtitle(&tr("Morning, evening, and night invocation reminders."));

    ctx.adhan_only_toggle.set_title(&tr("Adhan Only Mode"));
    ctx.adhan_only_toggle.set_subtitle(&tr(
        "Show only the Adhan notification. Disables all other notifications.",
    ));

    let playback_state = crate::audio::playback_state();
    apply_settings_audio_button_view(
        &ctx.test_notification_button,
        settings_audio_button_view(playback_state, AdhanOrigin::TestNotification),
        &tr("Test Notification"),
    );

    let mut preset_labels: Vec<String> = Vec::new();
    preset_labels.push(tr("Default"));
    preset_labels.push(tr("Custom File..."));
    for name in &ctx.preset_files {
        preset_labels.push(adhan_preset_label(name));
    }
    let preset_refs: Vec<&str> = preset_labels.iter().map(|item| item.as_str()).collect();
    ctx.sound_restoring.set(true);
    ctx.sound_model
        .splice(0, ctx.sound_model.n_items(), &preset_refs);
    ctx.sound_combo.set_title(&tr("Adhan Sound"));

    apply_sound_combo_state(
        &ctx.sound_combo,
        &ctx.preset_files,
        ctx.config.adhan_sound_path().as_deref(),
    );
    ctx.sound_restoring.set(false);

    ctx.mute_toggle.set_title(&tr("Mute Adhan"));
    ctx.mute_toggle
        .set_subtitle(&tr("Silence the Adhan sound at prayer time."));

    ctx.volume_row.set_title(&tr("Adhan Volume"));
    ctx.volume_row.set_subtitle(&tr("Volume level (0–100%)"));

    apply_settings_audio_button_view(
        &ctx.test_audio_button,
        settings_audio_button_view(playback_state, AdhanOrigin::Preview),
        &tr("Preview Adhan"),
    );

    ctx.sync_location_and_timezone(language);
}

fn adhan_preset_label(file_name: &str) -> String {
    let stem = std::path::Path::new(file_name)
        .file_stem()
        .and_then(|os_str| os_str.to_str())
        .unwrap_or(file_name);
    match stem {
        "Makkah" => tr("Makkah Adhan"),
        "Madinah" => tr("Madinah Adhan"),
        _ => stem.to_string(),
    }
}

fn published_times_for(
    cache: &crate::config::MawaqitCache,
    today: chrono::NaiveDate,
) -> Option<[String; 6]> {
    if cache.year != today.year() {
        return None;
    }
    cache
        .months
        .get(today.month0() as usize)?
        .get(&today.day())
        .cloned()
}

pub fn refresh_prayers(
    config: &AppConfig,
    list_box: &ListBox,
    notices: &PrayerEstimationNotices,
) -> Option<crate::time::PrayerResult> {
    while let Some(child) = list_box.first_child() {
        list_box.remove(&child);
    }

    let today = crate::time::effective_today(config);
    if let Ok(prayer_result) = crate::time::schedule_for_display(config, today) {
        notices
            .latitude_substitution_banner
            .set_revealed(prayer_result.latitude_substitution_active);
        // Connected Mosque publishes wall-clock strings; format them through the
        // locale-aware Time Format path without timezone conversion so the
        // displayed time matches the mosque.
        let published_times =
            if config.prayer_times_source() == crate::config::PrayerTimesSource::Mawaqit {
                config
                    .mawaqit_cache()
                    .and_then(|cache| published_times_for(&cache, today))
            } else {
                None
            };

        // The statuses are keyed only on the rows mawaqit covers: Fajr,
        // Maghrib, and Isha. Sunrise, Dhuhr, and Asr carry None because the
        // crate has no status arm for them (they fall through to `_ => Actual`
        // internally), so a blanket read would fabricate a provenance those
        // rows do not have.
        let prayers = [
            (
                "Fajr",
                prayer_result.schedule.fajr,
                0,
                Some(prayer_result.fajr_time_status),
            ),
            ("Sunrise", prayer_result.schedule.shurooq, 1, None),
            ("Dhuhr", prayer_result.schedule.dhuhr, 2, None),
            ("Asr", prayer_result.schedule.asr, 3, None),
            (
                "Maghrib",
                prayer_result.schedule.maghrib,
                4,
                Some(prayer_result.maghrib_time_status),
            ),
            (
                "Isha",
                prayer_result.schedule.isha,
                5,
                Some(prayer_result.isha_time_status),
            ),
        ];

        for (name, time, published_idx, status) in prayers {
            let subtitle = match &published_times {
                Some(times) => location::format_published_time(
                    &times[published_idx],
                    &config.language(),
                    config.time_format(),
                ),
                None => {
                    location::localized_time_only(time, &config.language(), config.time_format())
                }
            };
            let display_name = crate::time::prayer_display_name(name, today);
            let row = adw::ActionRow::builder()
                .title(tr(&display_name))
                .subtitle(&subtitle)
                .name(name)
                .build();
            if let Some(msgid) = status_label(status) {
                row.add_suffix(
                    &gtk::Label::builder()
                        .label(tr(msgid))
                        .css_classes(["dim-label", "caption"])
                        .build(),
                );
            }
            list_box.append(&row);
        }
        if false {
            // Translation extraction markers: these msgids are passed to tr()
            // as variables (the title and the label above), which xgettext
            // cannot follow from literal call sites.
            // TRANSLATORS: Marks a prayer time a rule produced, because the
            // defining solar event never occurs at this latitude.
            tr("Estimated");
            // TRANSLATORS: Marks a prayer time a rule displaced from the
            // defining solar event.
            tr("Alternative");
            tr("Fajr");
            tr("Dhuhr");
            tr("Jumua");
            tr("Asr");
            tr("Maghrib");
            tr("Isha");
            tr("Sunrise");
        }
        Some(prayer_result)
    } else {
        notices.latitude_substitution_banner.set_revealed(false);
        if config.prayer_times_source() == crate::config::PrayerTimesSource::Mawaqit {
            let placeholder = adw::ActionRow::builder()
                .title(tr("Prayer times unavailable"))
                .subtitle(tr("Refresh the mosque schedule in Settings."))
                .build();
            placeholder.set_activatable(false);
            list_box.append(&placeholder);
        }
        None
    }
}

// The app's only status-to-label mapping. `None`, `Actual`, and any other
// variant render nothing; only `Estimated` and `Alternative` carry a word.
// Returns the msgid and leaves `tr()` to the render site.
fn status_label(status: Option<mawaqit::PrayerTimeStatus>) -> Option<&'static str> {
    match status {
        Some(mawaqit::PrayerTimeStatus::Estimated) => Some("Estimated"),
        Some(mawaqit::PrayerTimeStatus::Alternative) => Some("Alternative"),
        Some(_) | None => None,
    }
}

pub(crate) fn update_local_relative_estimation_toast(
    notices: &PrayerEstimationNotices,
    prayer_result: &crate::time::PrayerResult,
    window: &adw::ApplicationWindow,
) {
    let blocked_prev = &notices.local_relative_estimation_blocked_prev;
    let prev = blocked_prev.get();
    if prev == prayer_result.local_relative_estimation_blocked {
        return;
    }
    blocked_prev.set(prayer_result.local_relative_estimation_blocked);
    if prayer_result.local_relative_estimation_blocked
        && let Some(overlay) = find_toast_overlay(window)
    {
        overlay.add_toast(adw::Toast::new(&tr(
            "Local relative estimation is not available at this latitude.",
        )));
    }
}

#[cfg(test)]
mod tests {
    use super::high_latitude_row_state;
    use super::mawaqit_status_subtitle;
    use super::published_times_for;
    use super::status_label;
    use super::{SettingsAudioButtonView, settings_audio_button_view};
    use crate::audio::{AdhanOrigin, PlaybackState};
    use crate::config::{AppConfig, CalculationMethod};
    use crate::i18n::tr;
    use mawaqit::PrayerTimeStatus;

    #[test]
    fn status_label_maps_only_estimated_and_alternative() {
        assert_eq!(
            status_label(Some(PrayerTimeStatus::Estimated)),
            Some("Estimated")
        );
        assert_eq!(
            status_label(Some(PrayerTimeStatus::Alternative)),
            Some("Alternative")
        );
        assert_eq!(status_label(Some(PrayerTimeStatus::Actual)), None);
        assert_eq!(status_label(None), None);
    }

    fn state_for(method: CalculationMethod, latitude: f64) -> (bool, bool) {
        let config = AppConfig::default();
        config.set_method(method);
        config.set_latitude(latitude);
        let state = high_latitude_row_state(&config);
        (state.high_latitude_sensitive, state.polar_sensitive)
    }

    #[test]
    fn high_latitude_rows_are_insensitive_below_48_6_degrees() {
        assert_eq!(
            state_for(CalculationMethod::MWL, 36.75),
            (false, false),
            "a location below 48.6° needs neither rule"
        );
    }

    #[test]
    fn high_latitude_row_applies_above_48_6_while_polar_still_needs_66_6() {
        assert_eq!(
            state_for(CalculationMethod::MWL, 50.0),
            (true, false),
            "the Fajr and Isha rule applies, polar estimation does not"
        );
    }

    #[test]
    fn both_high_latitude_rows_apply_above_66_6_degrees() {
        assert_eq!(
            state_for(CalculationMethod::MWL, 70.0),
            (true, true),
            "both rules apply above 66.6°"
        );
    }

    #[test]
    fn polar_zone_starts_where_mawaqit_starts_its_polar_zone() {
        // Both thresholds come from mawaqit's zone split, so these two probes sit
        // either side of 66.6° and would break if either side drifted.
        assert_eq!(
            state_for(CalculationMethod::MWL, 66.55),
            (true, false),
            "66.55° is below the polar threshold, so only the high-latitude rule applies"
        );
        assert_eq!(
            state_for(CalculationMethod::MWL, 66.65),
            (true, true),
            "66.65° is above the polar threshold, so both rules apply"
        );
    }

    #[test]
    fn moonsighting_makes_both_rows_insensitive_in_every_zone() {
        for latitude in [36.75, 50.0, 70.0] {
            assert_eq!(
                state_for(CalculationMethod::MoonsightingCommittee, latitude),
                (false, false),
                "Moonsighting ignores both rules regardless of latitude, and the user can fix \
                 it from the method row above"
            );
        }
    }

    #[test]
    fn southern_hemisphere_latitudes_are_treated_as_equivalent() {
        assert_eq!(
            state_for(CalculationMethod::MWL, -70.0),
            state_for(CalculationMethod::MWL, 70.0),
            "latitude_zone compares the absolute value"
        );
    }

    #[test]
    fn published_times_require_the_cache_year_to_match() {
        let mut months: Vec<std::collections::BTreeMap<u32, [String; 6]>> =
            vec![std::collections::BTreeMap::new(); 12];
        months[0].insert(
            2,
            [
                "06:00".to_string(),
                "07:30".to_string(),
                "12:30".to_string(),
                "15:00".to_string(),
                "17:00".to_string(),
                "18:30".to_string(),
            ],
        );
        let cache = crate::config::MawaqitCache {
            url: "https://mawaqit.net/en/mosque".to_string(),
            mosque_name: Some("Mosque".to_string()),
            timezone: Some("Europe/Paris".to_string()),
            latitude: Some(48.8566),
            longitude: Some(2.3522),
            country_code: None,
            resolved_city: None,
            year: 2026,
            months,
            iqamah_months: Vec::new(),
            jumuah_times: Vec::new(),
            fetched_on: "2026-01-02".to_string(),
        };
        let cached_day = chrono::NaiveDate::from_ymd_opt(2026, 1, 2).unwrap();
        let next_year = chrono::NaiveDate::from_ymd_opt(2027, 1, 2).unwrap();
        assert_eq!(
            published_times_for(&cache, cached_day).expect("cached times")[0],
            "06:00".to_string()
        );
        assert_eq!(published_times_for(&cache, next_year), None);
        assert_eq!(
            mawaqit_status_subtitle(&cache, "en", next_year),
            tr("No schedule for today. Refresh now.")
        );
        let covered = mawaqit_status_subtitle(&cache, "en", cached_day);
        assert!(covered.contains(&cache.fetched_on));
        assert!(covered.contains(&tr("Last updated")));
    }

    #[test]
    fn settings_audio_buttons_are_scoped_to_their_own_origin() {
        let preview = AdhanOrigin::Preview;
        let test_notification = AdhanOrigin::TestNotification;
        let idle_view = SettingsAudioButtonView {
            stopping: false,
            sensitive: true,
        };
        let disabled_view = SettingsAudioButtonView {
            stopping: false,
            sensitive: false,
        };
        let stopping_view = SettingsAudioButtonView {
            stopping: true,
            sensitive: true,
        };

        assert_eq!(
            settings_audio_button_view(PlaybackState::Idle, preview),
            idle_view
        );
        assert_eq!(
            settings_audio_button_view(PlaybackState::Idle, test_notification),
            idle_view
        );
        assert_eq!(
            settings_audio_button_view(PlaybackState::Recitation, preview),
            idle_view
        );
        assert_eq!(
            settings_audio_button_view(PlaybackState::Adhan(AdhanOrigin::Preview), preview),
            stopping_view
        );
        assert_eq!(
            settings_audio_button_view(
                PlaybackState::Adhan(AdhanOrigin::Preview),
                test_notification
            ),
            disabled_view
        );
        assert_eq!(
            settings_audio_button_view(
                PlaybackState::Adhan(AdhanOrigin::TestNotification),
                test_notification
            ),
            stopping_view
        );
        assert_eq!(
            settings_audio_button_view(
                PlaybackState::Adhan(AdhanOrigin::TestNotification),
                preview
            ),
            disabled_view
        );
        assert_eq!(
            settings_audio_button_view(PlaybackState::Adhan(AdhanOrigin::PrayerTime), preview),
            disabled_view
        );
        assert_eq!(
            settings_audio_button_view(
                PlaybackState::Adhan(AdhanOrigin::PrayerTime),
                test_notification
            ),
            disabled_view
        );
    }
}
