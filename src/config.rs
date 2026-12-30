use serde::{Deserialize, Serialize};
use std::cell::RefCell;
use std::collections::HashMap;
use std::fs;
use std::io::{self, Write};
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use gtk4::glib;
use gtk4::glib::prelude::*;
use gtk4::glib::subclass::prelude::*;

/// Advances on every cache update so prayer timers can detect it.
static MAWAQIT_CACHE_REVISION: AtomicU64 = AtomicU64::new(0);
static TEMP_FILE_COUNTER: AtomicU64 = AtomicU64::new(0);

/// Writes `bytes` to a unique same-directory temporary file and atomically renames
/// it over `path`; the file is created with `mode` and never follows a preexisting path.
pub(crate) fn write_file_atomically(path: &Path, bytes: &[u8], mode: u32) -> io::Result<()> {
    let parent = path
        .parent()
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "path has no parent"))?;
    let file_name = path
        .file_name()
        .and_then(|name| name.to_str())
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "invalid file name"))?;
    fs::create_dir_all(parent)?;
    for _ in 0..8 {
        let counter = TEMP_FILE_COUNTER.fetch_add(1, Ordering::Relaxed);
        let temp_path = parent.join(format!(
            ".{file_name}.{}.{}.tmp",
            std::process::id(),
            counter
        ));
        let mut file = match fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(mode)
            .open(&temp_path)
        {
            Ok(file) => file,
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(error) => return Err(error),
        };
        let write_outcome = (|| -> io::Result<()> {
            file.set_permissions(fs::Permissions::from_mode(mode))?;
            file.write_all(bytes)?;
            file.flush()?;
            file.sync_all()?;
            let permission_bits = file.metadata()?.permissions().mode() & 0o777;
            if permission_bits != mode {
                return Err(io::Error::other("temporary file permissions mismatch"));
            }
            Ok(())
        })();
        drop(file);
        let outcome = write_outcome.and_then(|()| {
            fs::rename(&temp_path, path)?;
            let final_bits = fs::metadata(path)?.permissions().mode() & 0o777;
            if final_bits != mode {
                return Err(io::Error::other("renamed file permissions mismatch"));
            }
            Ok(())
        });
        if outcome.is_err() {
            let _ = fs::remove_file(&temp_path);
        }
        return outcome;
    }
    Err(io::Error::new(
        io::ErrorKind::AlreadyExists,
        "could not allocate temporary file",
    ))
}

#[derive(Serialize, Deserialize, Debug, Clone, PartialEq)]
pub enum LocationMode {
    Manual,
    City,
    Auto,
}

#[derive(Serialize, Deserialize, Default, Debug, Clone, Copy, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum TimeFormat {
    /// Follow app language convention via ICU4X locale.
    #[default]
    Auto,
    /// Force 24-hour format regardless of language.
    #[serde(rename = "24h")]
    Hours24,
    /// Force 12-hour (AM/PM) format regardless of language.
    #[serde(rename = "12h")]
    Hours12,
}

#[derive(Serialize, Deserialize, Default, Debug, Clone, PartialEq)]
pub enum PrayerTimesSource {
    #[default]
    Calculated,
    Mawaqit,
}

#[derive(Serialize, Deserialize, Default, Debug, Clone, PartialEq)]
#[allow(clippy::upper_case_acronyms)]
pub enum CalculationMethod {
    #[default]
    MWL,
    ISNA,
    Egypt,
    Makkah,
    Karachi,
    Dubai,
    MoonsightingCommittee,
    Kuwait,
    Qatar,
    Singapore,
    Turkey,
    #[serde(rename = "kemenag")]
    Kemenag,
    #[serde(rename = "france")]
    France,
    #[serde(rename = "algeria")]
    Algeria,
}

#[derive(Serialize, Deserialize, Default, Debug, Clone, PartialEq)]
pub enum MadhabChoice {
    #[default]
    Shafi,
    Hanafi,
}

#[derive(Serialize, Deserialize, Default, Debug, Clone, PartialEq)]
pub enum HighLatitudeChoice {
    #[default]
    Auto,
    MiddleOfTheNight,
    SeventhOfTheNight,
    TwilightAngle,
    LocalRelativeEstimation,
}

#[derive(Serialize, Deserialize, Default, Debug, Clone, PartialEq)]
pub enum PolarEstimationMethod {
    #[default]
    NearestLatitude,
    Reference45,
}

#[derive(Serialize, Deserialize, Default, Debug, Clone, PartialEq)]
pub enum ThemeMode {
    #[serde(rename = "system")]
    #[default]
    System,
    #[serde(rename = "light")]
    Light,
    #[serde(rename = "dark")]
    Dark,
}

#[derive(Serialize, Deserialize, Default, Debug, Clone, PartialEq)]
pub enum TimezoneMode {
    #[serde(rename = "auto")]
    #[default]
    Auto,
    #[serde(rename = "named")]
    Named(String),
    #[serde(rename = "utc_offset")]
    UtcOffset(i32),
}

fn default_volume() -> f32 {
    1.0
}

fn default_autostart() -> bool {
    true
}

fn default_adkar_notification_enabled() -> bool {
    true
}

fn default_iqamah_notify() -> bool {
    true
}

fn default_language() -> String {
    "auto".to_string()
}

#[derive(Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum StopCondition {
    #[serde(rename = "none")]
    None,
    #[serde(rename = "ayah")]
    #[default]
    Ayah,
    #[serde(rename = "page")]
    Page,
    #[serde(rename = "juz")]
    Juz,
    #[serde(rename = "surah")]
    Surah,
}

#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Eq)]
pub struct QuranBookmark {
    pub page: u32,
    #[serde(default, alias = "surah", alias = "surah_num")]
    pub surah_number: u32,
    #[serde(default)]
    pub verse: u32,
}

#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Eq)]
pub struct IqamahTime {
    pub clock: String,
    #[serde(default)]
    pub day_offset: u8,
}

#[derive(Serialize, Deserialize, Debug, Clone, PartialEq)]
pub struct MawaqitCache {
    pub url: String,
    #[serde(default)]
    pub mosque_name: Option<String>,
    #[serde(default)]
    pub timezone: Option<String>,
    #[serde(default)]
    pub latitude: Option<f64>,
    #[serde(default)]
    pub longitude: Option<f64>,
    #[serde(default)]
    pub country_code: Option<String>,
    #[serde(default)]
    pub resolved_city: Option<String>,
    pub year: i32,
    #[serde(default)]
    pub months: Vec<std::collections::BTreeMap<u32, [String; 6]>>,
    #[serde(default)]
    pub iqamah_months: Vec<std::collections::BTreeMap<u32, [IqamahTime; 5]>>,
    #[serde(default)]
    pub jumuah_times: Vec<String>,
    #[serde(default)]
    pub fetched_on: String,
}

/// A location mode's stored coordinates and optional city label.
/// `Default` yields the app's default coordinates with no city.
#[derive(glib::Boxed, Serialize, Deserialize, Debug, Clone, PartialEq)]
#[boxed_type(name = "KhushuStoredLocation")]
pub struct StoredLocation {
    pub latitude: f64,
    pub longitude: f64,
    pub city_name: Option<String>,
}

impl Default for StoredLocation {
    fn default() -> Self {
        Self {
            latitude: 36.75,
            longitude: 3.05,
            city_name: None,
        }
    }
}

/// Config schema version, distinct from the app version.
/// `0` = files written before versioning; bump this to migrate old files once.
/// `2` = per-mode location stores (the active store is the single source of truth;
/// legacy flat lat/long/city are dropped on rewrite).
pub const CONFIG_SCHEMA_VERSION: u32 = 2;

#[derive(Serialize, Deserialize, Debug, Clone)]
pub struct AppConfigData {
    /// Schema version; `0` when absent (legacy files).
    #[serde(default)]
    pub schema_version: u32,
    /// Legacy pre-v2 shared coordinates, kept as read-only inputs for the v1->v2
    /// migration. Never written to disk (`skip_serializing`); removed once no
    /// v1-era file is expected.
    #[serde(default, skip_serializing)]
    pub latitude: f64,
    #[serde(default, skip_serializing)]
    pub longitude: f64,
    #[serde(default, skip_serializing)]
    pub city_name: Option<String>,
    pub method: CalculationMethod,
    pub madhab: MadhabChoice,
    pub location_mode: LocationMode,
    /// Per-mode location stores; the active one is the single source of truth.
    #[serde(default)]
    pub city_search: StoredLocation,
    #[serde(default)]
    pub location_auto: StoredLocation,
    #[serde(default)]
    pub manual_location: StoredLocation,
    pub adhan_sound_path: Option<String>,
    pub pre_prayer_notify: bool,
    pub pre_prayer_minutes: u32,
    pub hijri_offset: i64,
    #[serde(default)]
    pub favorites: Vec<String>,
    #[serde(default = "default_adkar_notification_enabled")]
    pub adkar_notification_enabled: bool,
    #[serde(default = "default_iqamah_notify")]
    pub iqamah_notify: bool,
    #[serde(default)]
    pub adhan_only_mode: bool,
    #[serde(default = "default_language")]
    pub language: String,
    #[serde(default)]
    pub theme: ThemeMode,
    #[serde(default)]
    pub is_configured: bool,
    #[serde(default = "default_volume")]
    pub adhan_volume: f32,
    #[serde(default)]
    pub adhan_muted: bool,
    #[serde(default = "default_autostart")]
    pub autostart: bool,
    #[serde(default)]
    pub tray_countdown_label: bool,
    // Migrated from v0 single-bookmark fields: serde reads these via alias to migrate
    // into quran_bookmarks. Can be removed once all users are on schema version >= 1.
    #[serde(
        default,
        alias = "quran_bookmark_surah",
        alias = "quran_bookmark_surah_num",
        skip_serializing
    )]
    pub quran_bookmark_surah_number: Option<u32>,
    #[serde(default)]
    pub quran_bookmark_page: Option<u32>,
    #[serde(default)]
    pub quran_bookmarks: Vec<QuranBookmark>,
    #[serde(default, alias = "quran_last_surah", alias = "quran_last_surah_num")]
    pub quran_last_surah_number: Option<u32>,
    #[serde(default)]
    pub quran_last_page: Option<u32>,
    #[serde(default)]
    pub prayer_times_source: PrayerTimesSource,
    #[serde(default)]
    pub mawaqit_url: Option<String>,
    #[serde(default)]
    pub mawaqit_auto_refresh_daily: bool,
    #[serde(default)]
    pub mawaqit_cache: Option<MawaqitCache>,
    #[serde(default)]
    pub timezone_mode: TimezoneMode,
    #[serde(default = "default_quran_arabic_font_px")]
    pub quran_arabic_font_px: f64,
    #[serde(default = "default_quran_translation_font_px")]
    pub quran_translation_font_px: f64,
    #[serde(default = "default_quran_line_height")]
    pub quran_line_height: f64,
    #[serde(default)]
    pub ui_font_family: Option<String>,
    #[serde(default)]
    pub arabic_font_family: Option<String>,
    #[serde(default)]
    pub quran_font_family: Option<String>,
    #[serde(default = "default_iqamah_minutes")]
    pub iqamah_minutes: HashMap<String, u32>,
    #[serde(default = "default_reciter_slug")]
    pub reciter_slug: String,
    #[serde(default)]
    pub stop_condition: StopCondition,
    #[serde(default)]
    pub installed_reciters: Vec<String>,
    #[serde(default)]
    pub high_latitude_rule: HighLatitudeChoice,
    #[serde(default)]
    pub polar_estimation_method: PolarEstimationMethod,
    #[serde(default)]
    pub time_format: TimeFormat,
}

impl Default for AppConfigData {
    fn default() -> Self {
        Self {
            schema_version: CONFIG_SCHEMA_VERSION,
            latitude: 36.75,
            longitude: 3.05,
            method: CalculationMethod::MWL,
            madhab: MadhabChoice::Shafi,
            location_mode: LocationMode::Manual,
            city_name: None,
            city_search: StoredLocation::default(),
            location_auto: StoredLocation::default(),
            manual_location: StoredLocation::default(),
            adhan_sound_path: None,
            pre_prayer_notify: true,
            pre_prayer_minutes: 15,
            hijri_offset: 0,
            favorites: Vec::new(),
            adkar_notification_enabled: default_adkar_notification_enabled(),
            iqamah_notify: default_iqamah_notify(),
            adhan_only_mode: false,
            language: default_language(),
            theme: ThemeMode::System,
            is_configured: false,
            adhan_volume: 1.0,
            adhan_muted: false,
            autostart: default_autostart(),
            tray_countdown_label: false,
            quran_bookmark_surah_number: None,
            quran_bookmark_page: None,
            quran_bookmarks: Vec::new(),
            quran_last_surah_number: None,
            quran_last_page: None,
            prayer_times_source: PrayerTimesSource::Calculated,
            mawaqit_url: None,
            mawaqit_auto_refresh_daily: false,
            mawaqit_cache: None,
            timezone_mode: TimezoneMode::Auto,
            quran_arabic_font_px: default_quran_arabic_font_px(),
            quran_translation_font_px: default_quran_translation_font_px(),
            quran_line_height: default_quran_line_height(),
            ui_font_family: None,
            arabic_font_family: None,
            quran_font_family: None,
            iqamah_minutes: default_iqamah_minutes(),
            reciter_slug: default_reciter_slug(),
            stop_condition: StopCondition::default(),
            installed_reciters: Vec::new(),
            high_latitude_rule: HighLatitudeChoice::default(),
            polar_estimation_method: PolarEstimationMethod::default(),
            time_format: TimeFormat::Auto,
        }
    }
}

fn default_quran_arabic_font_px() -> f64 {
    22.0
}

fn default_quran_translation_font_px() -> f64 {
    14.0
}

fn default_quran_line_height() -> f64 {
    1.0
}

fn default_reciter_slug() -> String {
    "Minshawy_Murattal_128kbps".to_string()
}

/// Order is the settings display order.
pub const DEFAULT_IQAMAH_MINUTES: [(&str, u32); 5] = [
    ("Fajr", 20),
    ("Dhuhr", 10),
    ("Asr", 10),
    ("Maghrib", 5),
    ("Isha", 10),
];

fn default_iqamah_minutes() -> HashMap<String, u32> {
    DEFAULT_IQAMAH_MINUTES
        .iter()
        .map(|(name, mins)| (name.to_string(), *mins))
        .collect()
}

mod imp {
    use super::*;
    use std::sync::LazyLock;

    #[derive(Default)]
    pub struct AppConfig {
        pub data: RefCell<AppConfigData>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for AppConfig {
        const NAME: &'static str = "KhushuAppConfig";
        type Type = super::AppConfig;
    }

    impl ObjectImpl for AppConfig {
        fn properties() -> &'static [glib::ParamSpec] {
            static PROPERTIES: LazyLock<Vec<glib::ParamSpec>> = LazyLock::new(|| {
                vec![
                    glib::ParamSpecBoxed::builder::<StoredLocation>("location")
                        .nick("Location")
                        .build(),
                    glib::ParamSpecString::builder("method")
                        .nick("Calculation Method")
                        .read_only()
                        .build(),
                    glib::ParamSpecString::builder("madhab")
                        .nick("Madhab")
                        .read_only()
                        .build(),
                    glib::ParamSpecString::builder("language")
                        .nick("Language")
                        .read_only()
                        .build(),
                    glib::ParamSpecString::builder("prayer-times-source")
                        .nick("Prayer Times Source")
                        .read_only()
                        .build(),
                    glib::ParamSpecString::builder("timezone-mode")
                        .nick("Timezone Mode")
                        .read_only()
                        .build(),
                    glib::ParamSpecString::builder("location-mode")
                        .nick("Location Mode")
                        .read_only()
                        .build(),
                    glib::ParamSpecString::builder("high-latitude-rule")
                        .nick("Fajr/Isha Approximation")
                        .read_only()
                        .build(),
                    glib::ParamSpecString::builder("polar-estimation-method")
                        .nick("Polar Estimation Method")
                        .read_only()
                        .build(),
                ]
            });
            PROPERTIES.as_ref()
        }

        fn property(&self, _id: usize, pspec: &glib::ParamSpec) -> glib::Value {
            let obj = self.obj();
            match pspec.name() {
                "location" => obj.location().to_value(),
                "method" => format!("{:?}", obj.method()).to_value(),
                "madhab" => format!("{:?}", obj.madhab()).to_value(),
                "language" => obj.language().to_value(),
                "prayer-times-source" => format!("{:?}", obj.prayer_times_source()).to_value(),
                "timezone-mode" => format!("{:?}", obj.timezone_mode()).to_value(),
                "location-mode" => format!("{:?}", obj.location_mode()).to_value(),
                "high-latitude-rule" => format!("{:?}", obj.high_latitude_rule()).to_value(),
                "polar-estimation-method" => {
                    format!("{:?}", obj.polar_estimation_method()).to_value()
                }
                _ => unimplemented!("property {:?}", pspec.name()),
            }
        }

        fn set_property(&self, _id: usize, value: &glib::Value, pspec: &glib::ParamSpec) {
            let obj = self.obj();
            match pspec.name() {
                "location" => obj.set_location(value.get().expect("location param value")),
                _ => unimplemented!("set_property {:?}", pspec.name()),
            }
        }
    }
}

glib::wrapper! {
    pub struct AppConfig(ObjectSubclass<imp::AppConfig>);
}

impl Default for AppConfig {
    fn default() -> Self {
        glib::Object::new()
    }
}

/// Runs pending schema migrations, reporting whether the file must be rewritten.
fn migrate(data: &mut AppConfigData) -> bool {
    if data.schema_version >= CONFIG_SCHEMA_VERSION {
        return false;
    }

    // v0 → v1: Arabic-text favorites become ids; the single bookmark joins the list.
    // Can be removed once all users are on schema version >= 1.
    crate::adkar::migrate_favorites(data);
    if let (Some(surah_number), Some(page)) =
        (data.quran_bookmark_surah_number, data.quran_bookmark_page)
    {
        data.quran_bookmarks.push(QuranBookmark {
            page,
            surah_number,
            verse: 1,
        });
    }
    data.quran_bookmarks.sort_by_key(|bookmark| bookmark.page);
    data.quran_bookmarks.dedup_by_key(|bookmark| bookmark.page);
    data.quran_bookmark_surah_number = None;
    data.quran_bookmark_page = None;

    // v1 → v2: the single global lat/long/city become the per-mode stores; seed
    // the active mode's store from the legacy shared values so existing users
    // keep their configured coordinates. The legacy flat fields are marked
    // `skip_serializing`, so the rewritten v2 file drops them from disk.
    if data.schema_version < 2 {
        let active = match data.location_mode {
            LocationMode::City => &mut data.city_search,
            LocationMode::Auto => &mut data.location_auto,
            LocationMode::Manual => &mut data.manual_location,
        };
        active.latitude = data.latitude;
        active.longitude = data.longitude;
        active.city_name = data.city_name.clone();
    }

    data.schema_version = CONFIG_SCHEMA_VERSION;
    true
}

thread_local! {
    static CONFIG_INSTANCE: std::cell::RefCell<Option<AppConfig>> = const { std::cell::RefCell::new(None) };
}

impl AppConfig {
    pub fn language(&self) -> String {
        self.imp().data.borrow().language.clone()
    }
    pub fn set_language(&self, language: &str) {
        self.imp().data.borrow_mut().language = language.to_string();
        self.notify("language");
    }

    pub fn theme(&self) -> ThemeMode {
        self.imp().data.borrow().theme.clone()
    }
    pub fn set_theme(&self, theme: ThemeMode) {
        self.imp().data.borrow_mut().theme = theme;
    }

    /// The live location value exposed as the single `location` GObject
    /// property. Read it instead of the per-field conveniences in new code.
    pub fn location(&self) -> StoredLocation {
        self.active_location()
    }
    pub fn set_location(&self, state: StoredLocation) {
        let mut data = self.imp().data.borrow_mut();
        *Self::active_location_mut(&mut data) = state;
        drop(data);
        self.notify("location");
    }
    pub fn latitude(&self) -> f64 {
        self.location().latitude
    }
    pub fn set_latitude(&self, latitude: f64) {
        let mut state = self.location();
        if (state.latitude - latitude).abs() > 1e-10 {
            state.latitude = latitude;
            self.set_location(state);
        }
    }

    pub fn longitude(&self) -> f64 {
        self.location().longitude
    }
    pub fn set_longitude(&self, longitude: f64) {
        let mut state = self.location();
        if (state.longitude - longitude).abs() > 1e-10 {
            state.longitude = longitude;
            self.set_location(state);
        }
    }

    pub fn city_name(&self) -> Option<String> {
        self.location().city_name
    }
    pub fn set_city_name(&self, city_name: Option<String>) {
        let mut state = self.location();
        state.city_name = city_name;
        self.set_location(state);
    }

    /// The coordinates stored for the active location mode.
    pub fn active_location(&self) -> StoredLocation {
        let data = self.imp().data.borrow();
        match data.location_mode {
            LocationMode::City => data.city_search.clone(),
            LocationMode::Auto => data.location_auto.clone(),
            LocationMode::Manual => data.manual_location.clone(),
        }
    }

    fn active_location_mut(data: &mut AppConfigData) -> &mut StoredLocation {
        match data.location_mode {
            LocationMode::City => &mut data.city_search,
            LocationMode::Auto => &mut data.location_auto,
            LocationMode::Manual => &mut data.manual_location,
        }
    }

    pub fn method(&self) -> CalculationMethod {
        self.imp().data.borrow().method.clone()
    }
    pub fn set_method(&self, method: CalculationMethod) {
        self.imp().data.borrow_mut().method = method;
        self.notify("method");
    }

    pub fn madhab(&self) -> MadhabChoice {
        self.imp().data.borrow().madhab.clone()
    }
    pub fn set_madhab(&self, madhab: MadhabChoice) {
        self.imp().data.borrow_mut().madhab = madhab;
        self.notify("madhab");
    }

    pub fn location_mode(&self) -> LocationMode {
        self.imp().data.borrow().location_mode.clone()
    }
    pub fn set_location_mode(&self, location_mode: LocationMode) {
        if self.location_mode() == location_mode {
            return;
        }
        let state = {
            let data = self.imp().data.borrow();
            match location_mode {
                LocationMode::City => data.city_search.clone(),
                LocationMode::Auto => data.location_auto.clone(),
                LocationMode::Manual => data.manual_location.clone(),
            }
        };
        self.imp().data.borrow_mut().location_mode = location_mode;
        let mut data = self.imp().data.borrow_mut();
        *Self::active_location_mut(&mut data) = state;
        drop(data);
        self.notify("location");
        self.notify("location-mode");
    }

    pub fn adhan_sound_path(&self) -> Option<String> {
        self.imp().data.borrow().adhan_sound_path.clone()
    }
    pub fn set_adhan_sound_path(&self, adhan_sound_path: Option<String>) {
        self.imp().data.borrow_mut().adhan_sound_path = adhan_sound_path;
    }

    pub fn pre_prayer_notify(&self) -> bool {
        self.imp().data.borrow().pre_prayer_notify
    }
    pub fn set_pre_prayer_notify(&self, pre_prayer_notify: bool) {
        self.imp().data.borrow_mut().pre_prayer_notify = pre_prayer_notify;
    }

    pub fn pre_prayer_minutes(&self) -> u32 {
        self.imp().data.borrow().pre_prayer_minutes
    }
    pub fn set_pre_prayer_minutes(&self, pre_prayer_minutes: u32) {
        self.imp().data.borrow_mut().pre_prayer_minutes = pre_prayer_minutes;
    }

    pub fn hijri_offset(&self) -> i64 {
        self.imp().data.borrow().hijri_offset
    }
    pub fn set_hijri_offset(&self, hijri_offset: i64) {
        self.imp().data.borrow_mut().hijri_offset = hijri_offset;
    }

    pub fn favorites(&self) -> Vec<String> {
        self.imp().data.borrow().favorites.clone()
    }
    pub fn set_favorites(&self, favorites: Vec<String>) {
        self.imp().data.borrow_mut().favorites = favorites;
    }

    pub fn adkar_notification_enabled(&self) -> bool {
        self.imp().data.borrow().adkar_notification_enabled
    }
    pub fn set_adkar_notification_enabled(&self, adkar_notification_enabled: bool) {
        self.imp().data.borrow_mut().adkar_notification_enabled = adkar_notification_enabled;
    }

    pub fn iqamah_notify(&self) -> bool {
        self.imp().data.borrow().iqamah_notify
    }
    pub fn set_iqamah_notify(&self, iqamah_notify: bool) {
        self.imp().data.borrow_mut().iqamah_notify = iqamah_notify;
    }

    pub fn adhan_only_mode(&self) -> bool {
        self.imp().data.borrow().adhan_only_mode
    }
    pub fn set_adhan_only_mode(&self, adhan_only_mode: bool) {
        self.imp().data.borrow_mut().adhan_only_mode = adhan_only_mode;
    }

    pub fn is_configured(&self) -> bool {
        self.imp().data.borrow().is_configured
    }
    pub fn set_is_configured(&self, is_configured: bool) {
        self.imp().data.borrow_mut().is_configured = is_configured;
    }

    pub fn adhan_volume(&self) -> f32 {
        self.imp().data.borrow().adhan_volume
    }
    pub fn set_adhan_volume(&self, adhan_volume: f32) {
        self.imp().data.borrow_mut().adhan_volume = adhan_volume;
    }

    pub fn adhan_muted(&self) -> bool {
        self.imp().data.borrow().adhan_muted
    }
    pub fn set_adhan_muted(&self, adhan_muted: bool) {
        self.imp().data.borrow_mut().adhan_muted = adhan_muted;
    }

    pub fn autostart(&self) -> bool {
        self.imp().data.borrow().autostart
    }
    pub fn set_autostart(&self, autostart: bool) {
        self.imp().data.borrow_mut().autostart = autostart;
    }

    pub fn tray_countdown_label(&self) -> bool {
        self.imp().data.borrow().tray_countdown_label
    }
    pub fn set_tray_countdown_label(&self, tray_countdown_label: bool) {
        self.imp().data.borrow_mut().tray_countdown_label = tray_countdown_label;
    }

    pub fn quran_bookmarks(&self) -> Vec<QuranBookmark> {
        self.imp().data.borrow().quran_bookmarks.clone()
    }
    pub fn set_quran_bookmarks(&self, quran_bookmarks: Vec<QuranBookmark>) {
        self.imp().data.borrow_mut().quran_bookmarks = quran_bookmarks;
    }

    pub fn quran_last_surah_number(&self) -> Option<u32> {
        self.imp().data.borrow().quran_last_surah_number
    }
    pub fn set_quran_last_surah_number(&self, quran_last_surah_number: Option<u32>) {
        self.imp().data.borrow_mut().quran_last_surah_number = quran_last_surah_number;
    }

    pub fn quran_last_page(&self) -> Option<u32> {
        self.imp().data.borrow().quran_last_page
    }
    pub fn set_quran_last_page(&self, quran_last_page: Option<u32>) {
        self.imp().data.borrow_mut().quran_last_page = quran_last_page;
    }

    pub fn prayer_times_source(&self) -> PrayerTimesSource {
        self.imp().data.borrow().prayer_times_source.clone()
    }
    pub fn set_prayer_times_source(&self, prayer_times_source: PrayerTimesSource) {
        self.imp().data.borrow_mut().prayer_times_source = prayer_times_source;
        self.notify("prayer-times-source");
    }

    pub fn mawaqit_url(&self) -> Option<String> {
        self.imp().data.borrow().mawaqit_url.clone()
    }
    pub fn set_mawaqit_url(&self, mawaqit_url: Option<String>) {
        self.imp().data.borrow_mut().mawaqit_url = mawaqit_url;
    }

    pub fn mawaqit_auto_refresh_daily(&self) -> bool {
        self.imp().data.borrow().mawaqit_auto_refresh_daily
    }
    pub fn set_mawaqit_auto_refresh_daily(&self, mawaqit_auto_refresh_daily: bool) {
        self.imp().data.borrow_mut().mawaqit_auto_refresh_daily = mawaqit_auto_refresh_daily;
    }

    pub fn mawaqit_cache(&self) -> Option<MawaqitCache> {
        self.imp().data.borrow().mawaqit_cache.clone()
    }

    /// Returns only the cached timezone without cloning the full calendar.
    pub fn mawaqit_cache_timezone(&self) -> Option<String> {
        self.imp()
            .data
            .borrow()
            .mawaqit_cache
            .as_ref()
            .and_then(|cache| cache.timezone.clone())
    }

    pub fn set_mawaqit_cache(&self, mawaqit_cache: Option<MawaqitCache>) {
        self.imp().data.borrow_mut().mawaqit_cache = mawaqit_cache;
        MAWAQIT_CACHE_REVISION.fetch_add(1, Ordering::Relaxed);
    }

    /// Monotonic revision that each prayer timer compares on every tick.
    pub fn mawaqit_cache_revision() -> u64 {
        MAWAQIT_CACHE_REVISION.load(Ordering::Relaxed)
    }

    pub fn timezone_mode(&self) -> TimezoneMode {
        self.imp().data.borrow().timezone_mode.clone()
    }
    pub fn set_timezone_mode(&self, timezone_mode: TimezoneMode) {
        self.imp().data.borrow_mut().timezone_mode = timezone_mode;
        self.notify("timezone-mode");
    }

    pub fn quran_arabic_font_px(&self) -> f64 {
        self.imp().data.borrow().quran_arabic_font_px
    }
    pub fn set_quran_arabic_font_px(&self, quran_arabic_font_px: f64) {
        self.imp().data.borrow_mut().quran_arabic_font_px = quran_arabic_font_px;
    }

    pub fn quran_translation_font_px(&self) -> f64 {
        self.imp().data.borrow().quran_translation_font_px
    }
    pub fn set_quran_translation_font_px(&self, quran_translation_font_px: f64) {
        self.imp().data.borrow_mut().quran_translation_font_px = quran_translation_font_px;
    }

    pub fn quran_line_height(&self) -> f64 {
        self.imp().data.borrow().quran_line_height
    }
    pub fn set_quran_line_height(&self, quran_line_height: f64) {
        self.imp().data.borrow_mut().quran_line_height = quran_line_height;
    }

    pub fn ui_font_family(&self) -> Option<String> {
        self.imp().data.borrow().ui_font_family.clone()
    }
    pub fn set_ui_font_family(&self, ui_font_family: Option<String>) {
        self.imp().data.borrow_mut().ui_font_family = ui_font_family;
    }

    pub fn arabic_font_family(&self) -> Option<String> {
        self.imp().data.borrow().arabic_font_family.clone()
    }
    pub fn set_arabic_font_family(&self, arabic_font_family: Option<String>) {
        self.imp().data.borrow_mut().arabic_font_family = arabic_font_family;
    }

    pub fn quran_font_family(&self) -> Option<String> {
        self.imp().data.borrow().quran_font_family.clone()
    }
    pub fn set_quran_font_family(&self, quran_font_family: Option<String>) {
        self.imp().data.borrow_mut().quran_font_family = quran_font_family;
    }

    pub fn iqamah_minutes(&self) -> HashMap<String, u32> {
        self.imp().data.borrow().iqamah_minutes.clone()
    }
    pub fn set_iqamah_minutes(&self, iqamah_minutes: HashMap<String, u32>) {
        self.imp().data.borrow_mut().iqamah_minutes = iqamah_minutes;
    }

    pub fn reciter_slug(&self) -> String {
        self.imp().data.borrow().reciter_slug.clone()
    }
    pub fn set_reciter_slug(&self, reciter_slug: &str) {
        self.imp().data.borrow_mut().reciter_slug = reciter_slug.to_string();
    }

    pub fn stop_condition(&self) -> StopCondition {
        self.imp().data.borrow().stop_condition
    }
    pub fn set_stop_condition(&self, stop_condition: StopCondition) {
        self.imp().data.borrow_mut().stop_condition = stop_condition;
    }

    pub fn installed_reciters(&self) -> Vec<String> {
        self.imp().data.borrow().installed_reciters.clone()
    }
    pub fn set_installed_reciters(&self, installed_reciters: Vec<String>) {
        self.imp().data.borrow_mut().installed_reciters = installed_reciters;
    }
    pub fn add_installed_reciter(&self, slug: &str) {
        let mut data = self.imp().data.borrow_mut();
        if !data.installed_reciters.contains(&slug.to_string()) {
            data.installed_reciters.push(slug.to_string());
        }
    }
    pub fn remove_installed_reciter(&self, slug: &str) {
        self.imp()
            .data
            .borrow_mut()
            .installed_reciters
            .retain(|reciter| reciter != slug);
    }

    pub fn high_latitude_rule(&self) -> HighLatitudeChoice {
        self.imp().data.borrow().high_latitude_rule.clone()
    }
    pub fn set_high_latitude_rule(&self, high_latitude_rule: HighLatitudeChoice) {
        if self.high_latitude_rule() == high_latitude_rule {
            return;
        }
        self.imp().data.borrow_mut().high_latitude_rule = high_latitude_rule;
        self.notify("high-latitude-rule");
    }

    pub fn polar_estimation_method(&self) -> PolarEstimationMethod {
        self.imp().data.borrow().polar_estimation_method.clone()
    }
    pub fn set_polar_estimation_method(&self, polar_estimation_method: PolarEstimationMethod) {
        if self.polar_estimation_method() == polar_estimation_method {
            return;
        }
        self.imp().data.borrow_mut().polar_estimation_method = polar_estimation_method;
        self.notify("polar-estimation-method");
    }

    /// Band index for the stored latitude: 1 at or below 48.6°, 2 up to 66.6°,
    /// 3 above it. The boundaries must match `mawaqit`'s own zone split, or the
    /// rows enabled here disagree with the rules the prayer engine actually
    /// applies.
    pub fn latitude_zone(&self) -> u8 {
        let latitude_abs = self.latitude().abs();
        if latitude_abs > 66.6 {
            3
        } else if latitude_abs > 48.6 {
            2
        } else {
            1
        }
    }

    fn load_data() -> AppConfigData {
        let path = Self::config_path();
        if let Ok(content) = fs::read_to_string(&path)
            && let Ok(mut config) = serde_json::from_str::<AppConfigData>(&content)
        {
            if migrate(&mut config) {
                Self::write_to_disk(&config);
                log::info!(
                    "Configuration migrated to schema version {}",
                    CONFIG_SCHEMA_VERSION
                );
            }
            log::info!("Configuration loaded from {:?}", path);
            return config;
        }
        log::info!("No existing configuration found, using defaults");
        AppConfigData::default()
    }

    pub fn load() -> Self {
        CONFIG_INSTANCE.with(|cell| {
            cell.borrow_mut()
                .get_or_insert_with(|| {
                    let config_data = Self::load_data();
                    let config: Self = glib::Object::new();
                    let imp = config.imp();
                    *imp.data.borrow_mut() = config_data;
                    config
                })
                .clone()
        })
    }

    fn to_data(&self) -> AppConfigData {
        self.imp().data.borrow().clone()
    }

    pub fn save(&self) {
        Self::write_to_disk(&self.to_data());
    }

    fn write_config_content(path: &Path, serialized_config: &str) -> std::io::Result<()> {
        write_file_atomically(path, serialized_config.as_bytes(), 0o600)
    }

    fn write_to_disk(data: &AppConfigData) {
        let path = Self::config_path();
        if let Ok(content) = serde_json::to_string_pretty(data) {
            if Self::write_config_content(&path, &content).is_ok() {
                log::info!("Configuration saved to {:?}", path);
                return;
            }
            log::error!("Failed to save configuration to {:?}", path);
        } else {
            log::error!("Failed to serialize configuration");
        }
    }

    pub fn config_path() -> PathBuf {
        let mut path = glib::user_config_dir();
        path.push("khushu");
        path.push("config.json");
        path
    }

    pub fn time_format(&self) -> TimeFormat {
        self.imp().data.borrow().time_format
    }

    pub fn set_time_format(&self, time_format: TimeFormat) {
        self.imp().data.borrow_mut().time_format = time_format;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::rc::Rc;
    use std::sync::Arc;

    #[test]
    fn test_default_config_location() {
        let config = AppConfigData::default();
        assert_eq!(config.manual_location.latitude, 36.75);
        assert_eq!(config.manual_location.longitude, 3.05);
        assert_eq!(config.location_mode, LocationMode::Manual);
    }

    #[test]
    fn setter_routes_writes_to_active_mode_store() {
        let config = AppConfig::default();
        // Default mode is Manual; setters write to the manual store.
        config.set_latitude(41.0);
        config.set_longitude(29.0);
        config.set_city_name(Some("Istanbul".into()));
        assert_eq!(config.latitude(), 41.0);
        assert_eq!(config.active_location().latitude, 41.0);
        assert_eq!(
            config.active_location().city_name.as_deref(),
            Some("Istanbul")
        );

        // Switching to City restores that mode's own store, not Manual's values.
        config.set_location_mode(LocationMode::City);
        assert_eq!(config.latitude(), 36.75);
        config.set_city_name(Some("Ankara".into()));
        assert_eq!(
            config.active_location().city_name.as_deref(),
            Some("Ankara")
        );

        // Switching back to Manual must retain Istanbul (independent stores).
        config.set_location_mode(LocationMode::Manual);
        assert_eq!(config.latitude(), 41.0);
        assert_eq!(config.city_name().as_deref(), Some("Istanbul"));
        assert_eq!(
            config.active_location().city_name.as_deref(),
            Some("Istanbul")
        );
    }

    #[test]
    fn auto_fetch_does_not_clobber_city_mode_store() {
        let config = AppConfig::default();
        config.set_location_mode(LocationMode::City);
        config.set_city_name(Some("Ankara".into()));
        config.set_latitude(39.9);
        config.set_longitude(32.8);

        // An Auto-mode GPS resolution writes only to the auto store.
        config.set_location_mode(LocationMode::Auto);
        config.set_latitude(40.0);
        config.set_longitude(32.9);
        config.set_city_name(Some("Ankara Auto".into()));

        config.set_location_mode(LocationMode::City);
        assert_eq!(config.city_name().as_deref(), Some("Ankara"));
        assert_eq!(config.latitude(), 39.9);
        assert_eq!(
            config.active_location().city_name.as_deref(),
            Some("Ankara")
        );
    }

    #[test]
    fn setter_fires_single_location_notify() {
        let config = AppConfig::default();
        let location_notifies = Rc::new(RefCell::new(0u32));
        config.connect_notify_local(Some("location"), {
            let location_notifies = location_notifies.clone();
            move |_, _| *location_notifies.borrow_mut() += 1
        });

        config.set_latitude(41.0);
        config.set_longitude(29.0);
        config.set_city_name(Some("Istanbul".into()));

        assert_eq!(*location_notifies.borrow(), 3);
    }

    #[test]
    fn location_mode_switch_fires_location_and_location_mode_notifies() {
        let config = AppConfig::default();
        let location_notifies = Rc::new(RefCell::new(0u32));
        let mode_notifies = Rc::new(RefCell::new(0u32));
        config.connect_notify_local(Some("location"), {
            let location_notifies = location_notifies.clone();
            move |_, _| *location_notifies.borrow_mut() += 1
        });
        config.connect_notify_local(Some("location-mode"), {
            let mode_notifies = mode_notifies.clone();
            move |_, _| *mode_notifies.borrow_mut() += 1
        });

        // Give the City mode a distinct location first.
        config.set_location_mode(LocationMode::City);
        config.set_latitude(39.9);
        config.set_longitude(32.8);
        config.set_city_name(Some("Ankara".into()));

        // Switch back to Manual: `apply_active_location` fires `location`,
        // then the setter fires `location-mode`.
        *location_notifies.borrow_mut() = 0;
        *mode_notifies.borrow_mut() = 0;
        config.set_location_mode(LocationMode::Manual);

        assert_eq!(*location_notifies.borrow(), 1);
        assert_eq!(*mode_notifies.borrow(), 1);
    }

    #[test]
    fn high_latitude_rule_notifies_once_on_change_and_not_on_same_value() {
        let config = AppConfig::default();
        let notification_count = Rc::new(RefCell::new(0u32));
        config.connect_notify_local(Some("high-latitude-rule"), {
            let notification_count = notification_count.clone();
            move |_, _| *notification_count.borrow_mut() += 1
        });

        config.set_high_latitude_rule(HighLatitudeChoice::MiddleOfTheNight);
        assert_eq!(*notification_count.borrow(), 1);

        config.set_high_latitude_rule(HighLatitudeChoice::MiddleOfTheNight);
        assert_eq!(*notification_count.borrow(), 1);

        config.set_high_latitude_rule(HighLatitudeChoice::SeventhOfTheNight);
        assert_eq!(*notification_count.borrow(), 2);
    }

    #[test]
    fn polar_estimation_notifies_once_on_change_and_not_on_same_value() {
        let config = AppConfig::default();
        let notification_count = Rc::new(RefCell::new(0u32));
        config.connect_notify_local(Some("polar-estimation-method"), {
            let notification_count = notification_count.clone();
            move |_, _| *notification_count.borrow_mut() += 1
        });

        config.set_polar_estimation_method(PolarEstimationMethod::Reference45);
        assert_eq!(*notification_count.borrow(), 1);

        config.set_polar_estimation_method(PolarEstimationMethod::Reference45);
        assert_eq!(*notification_count.borrow(), 1);

        config.set_polar_estimation_method(PolarEstimationMethod::NearestLatitude);
        assert_eq!(*notification_count.borrow(), 2);
    }

    #[test]
    fn prayer_engine_and_schedule_property_lists_are_consistent() {
        for property in crate::PRAYER_ENGINE_INVALIDATING_PROPERTIES {
            assert!(
                crate::CONFIG_REFRESH_PROPERTIES.contains(property),
                "prayer-engine-invalidating property {property} must also refresh views"
            );
            assert!(
                !crate::SCHEDULE_REFRESH_PROPERTIES.contains(property),
                "prayer-engine-invalidating property {property} must not also trigger the schedule-only recompute"
            );
        }
        for property in crate::SCHEDULE_REFRESH_PROPERTIES {
            assert!(
                crate::CONFIG_REFRESH_PROPERTIES.contains(property),
                "schedule-refresh property {property} must also refresh views"
            );
        }
    }

    #[test]
    fn high_latitude_rule_changes_config_schedule() {
        let config = AppConfig::default();
        config.set_latitude(69.6492);
        config.set_longitude(18.9553);
        let date = chrono::NaiveDate::from_ymd_opt(2026, 12, 21).unwrap();

        config.set_high_latitude_rule(HighLatitudeChoice::MiddleOfTheNight);
        let middle = crate::time::schedule_for_config(&config, date)
            .unwrap()
            .schedule;

        config.set_high_latitude_rule(HighLatitudeChoice::SeventhOfTheNight);
        let seventh = crate::time::schedule_for_config(&config, date)
            .unwrap()
            .schedule;

        assert_ne!(middle.fajr, seventh.fajr);
        assert_ne!(middle.isha, seventh.isha);
    }

    #[test]
    fn polar_estimation_changes_config_schedule() {
        let config = AppConfig::default();
        config.set_latitude(69.6492);
        config.set_longitude(18.9553);
        let date = chrono::NaiveDate::from_ymd_opt(2026, 12, 21).unwrap();

        config.set_polar_estimation_method(PolarEstimationMethod::NearestLatitude);
        let nearest = crate::time::schedule_for_config(&config, date)
            .unwrap()
            .schedule;

        config.set_polar_estimation_method(PolarEstimationMethod::Reference45);
        let reference = crate::time::schedule_for_config(&config, date)
            .unwrap()
            .schedule;

        assert_ne!(nearest.fajr, reference.fajr);
        assert_ne!(nearest.isha, reference.isha);
    }

    #[test]
    fn v1_to_v2_migration_seeds_active_mode_store_from_shared_fields() {
        let json = serde_json::json!({
            "schema_version": 1,
            "latitude": 48.8566,
            "longitude": 2.3522,
            "city_name": "Paris",
            "method": "MWL",
            "madhab": "Shafi",
            "location_mode": "Manual",
            "pre_prayer_notify": true,
            "pre_prayer_minutes": 15,
            "hijri_offset": 0,
        });
        let mut config: AppConfigData = serde_json::from_value(json).unwrap();
        assert_eq!(config.schema_version, 1);
        assert!(migrate(&mut config));
        assert_eq!(config.schema_version, CONFIG_SCHEMA_VERSION);
        assert_eq!(config.manual_location.latitude, 48.8566);
        assert_eq!(config.manual_location.longitude, 2.3522);
        assert_eq!(config.manual_location.city_name.as_deref(), Some("Paris"));
        assert_eq!(config.city_search.latitude, 36.75);

        // The rewritten v2 file must drop the legacy flat fields from disk.
        let rewritten = serde_json::to_value(&config).unwrap();
        assert!(
            rewritten.get("latitude").is_none(),
            "v2 must not serialize the legacy flat latitude"
        );
        assert!(
            rewritten.get("longitude").is_none(),
            "v2 must not serialize the legacy flat longitude"
        );
        assert!(
            rewritten.get("city_name").is_none(),
            "v2 must not serialize the legacy flat city_name"
        );
    }

    #[test]
    fn test_default_config_iqamah_minutes() {
        let config = AppConfigData::default();
        let iqamah = &config.iqamah_minutes;
        assert_eq!(iqamah.get("Fajr"), Some(&20));
        assert_eq!(iqamah.get("Dhuhr"), Some(&10));
        assert_eq!(iqamah.get("Asr"), Some(&10));
        assert_eq!(iqamah.get("Maghrib"), Some(&5));
        assert_eq!(iqamah.get("Isha"), Some(&10));
    }

    #[test]
    fn legacy_mawaqit_cache_defaults_new_iqamah_and_jumuah_fields() {
        let json = serde_json::json!({
            "url": "https://mawaqit.net/en/mosque",
            "year": 2026,
            "months": [{"1": ["05:00", "06:00", "12:00", "15:00", "18:00", "19:00"]}],
            "fetched_on": "2026-11-29"
        });
        let cache: MawaqitCache = serde_json::from_value(json).expect("legacy cache shape");
        assert!(cache.iqamah_months.is_empty());
        assert!(cache.jumuah_times.is_empty());
    }

    #[test]
    fn mawaqit_cache_roundtrips_iqamah_and_jumuah_fields() {
        let mut iqamah_months = vec![std::collections::BTreeMap::new(); 12];
        iqamah_months[0].insert(
            1,
            std::array::from_fn(|_| IqamahTime {
                clock: "05:20".to_string(),
                day_offset: 1,
            }),
        );
        let cache = MawaqitCache {
            url: "https://mawaqit.net/en/mosque".to_string(),
            mosque_name: Some("Mosque".to_string()),
            timezone: Some("Europe/Paris".to_string()),
            latitude: Some(48.8),
            longitude: Some(2.3),
            country_code: Some("FR".to_string()),
            resolved_city: Some("Paris, France".to_string()),
            year: 2026,
            months: vec![std::collections::BTreeMap::new(); 12],
            iqamah_months,
            jumuah_times: vec!["12:30".to_string(), "13:30".to_string()],
            fetched_on: "2026-11-29".to_string(),
        };
        let json = serde_json::to_value(&cache).expect("serialize cache");
        let restored: MawaqitCache = serde_json::from_value(json).expect("deserialize cache");
        assert_eq!(restored.iqamah_months, cache.iqamah_months);
        assert_eq!(restored.jumuah_times, cache.jumuah_times);
    }

    #[test]
    fn legacy_singular_bookmark_migrates_to_list_and_bumps_version() {
        let json = serde_json::json!({
            "latitude": 36.75,
            "longitude": 3.05,
            "method": "MWL",
            "madhab": "Shafi",
            "location_mode": "Manual",
            "pre_prayer_notify": true,
            "pre_prayer_minutes": 15,
            "hijri_offset": 0,
            "quran_bookmark_surah": 2,
            "quran_bookmark_page": 8,
            "quran_bookmarks": [{"page": 8, "surah": 2, "verse": 1}]
        });
        let mut config: AppConfigData = serde_json::from_value(json).unwrap();
        assert_eq!(
            config.schema_version, 0,
            "missing key must default to legacy"
        );
        assert_eq!(
            config.quran_bookmarks.len(),
            1,
            "dedup must not duplicate the page"
        );

        assert!(migrate(&mut config));
        assert_eq!(config.schema_version, CONFIG_SCHEMA_VERSION);
        assert_eq!(
            config.quran_bookmarks,
            vec![QuranBookmark {
                page: 8,
                surah_number: 2,
                verse: 1
            }]
        );
        assert_eq!(config.quran_bookmark_surah_number, None);
        assert_eq!(config.quran_bookmark_page, None);
    }

    #[test]
    fn migrated_config_is_not_rewritten() {
        let mut config = AppConfigData {
            schema_version: CONFIG_SCHEMA_VERSION,
            ..AppConfigData::default()
        };
        config.quran_bookmarks.push(QuranBookmark {
            page: 42,
            surah_number: 29,
            verse: 1,
        });

        assert!(!migrate(&mut config), "current schema must be a no-op");
        assert_eq!(config.quran_bookmarks.len(), 1);
    }

    #[test]
    fn test_tray_countdown_label_default_and_roundtrip() {
        let config = AppConfigData::default();
        assert!(!config.tray_countdown_label);

        let json = serde_json::to_value(&config).unwrap();
        assert_eq!(json["tray_countdown_label"], false);

        let parsed: AppConfigData = serde_json::from_value(json).unwrap();
        assert!(!parsed.tray_countdown_label);
    }

    #[test]
    fn atomic_write_overwrites_permissive_file_without_leaving_temps() {
        let temp_dir =
            std::env::temp_dir().join(format!("khushu-atomic-test-{}", std::process::id()));
        fs::create_dir_all(&temp_dir).expect("temp dir");
        let target = temp_dir.join("config.json");
        fs::write(&target, "old").expect("seed file");
        fs::set_permissions(&target, fs::Permissions::from_mode(0o644)).expect("permissive seed");

        write_file_atomically(&target, b"new-content", 0o600).expect("atomic write");

        let metadata = fs::metadata(&target).expect("target metadata");
        assert_eq!(metadata.permissions().mode() & 0o777, 0o600);
        assert_eq!(
            fs::read_to_string(&target).expect("target content"),
            "new-content"
        );
        let leftovers: Vec<_> = fs::read_dir(&temp_dir)
            .expect("read temp dir")
            .filter_map(|entry| entry.ok())
            .map(|entry| entry.file_name().to_string_lossy().into_owned())
            .filter(|name| name.ends_with(".tmp"))
            .collect();
        assert!(
            leftovers.is_empty(),
            "temp files left behind: {leftovers:?}"
        );

        let _ = fs::remove_dir_all(&temp_dir);
    }

    #[test]
    fn atomic_write_replaces_symlink_without_touching_victim() {
        let temp_dir =
            std::env::temp_dir().join(format!("khushu-atomic-link-{}", std::process::id()));
        fs::create_dir_all(&temp_dir).expect("temp dir");
        let victim = temp_dir.join("victim.txt");
        fs::write(&victim, "do not touch").expect("victim");
        let target = temp_dir.join("config.json");
        std::os::unix::fs::symlink(&victim, &target).expect("symlink target");

        write_file_atomically(&target, b"safe-config", 0o600).expect("atomic write");

        assert_eq!(
            fs::read_to_string(&victim).expect("victim content"),
            "do not touch"
        );
        let metadata = fs::symlink_metadata(&target).expect("target metadata");
        assert!(
            metadata.file_type().is_file(),
            "target must be a regular file"
        );
        assert_eq!(metadata.permissions().mode() & 0o777, 0o600);

        let _ = fs::remove_dir_all(&temp_dir);
    }

    #[test]
    fn concurrent_atomic_writes_leave_only_complete_content() {
        let temp_dir =
            std::env::temp_dir().join(format!("khushu-atomic-race-{}", std::process::id()));
        fs::create_dir_all(&temp_dir).expect("temp dir");
        let target = Arc::new(temp_dir.join("config.json"));
        let mut handles = Vec::new();
        for index in 0..8 {
            let target = target.clone();
            handles.push(std::thread::spawn(move || {
                let content = format!("writer-{index}");
                write_file_atomically(&target, content.as_bytes(), 0o600).expect("atomic write");
            }));
        }
        for handle in handles {
            handle.join().expect("writer thread");
        }
        let content = fs::read_to_string(target.as_ref()).expect("final content");
        assert!(
            content.starts_with("writer-"),
            "unexpected final content: {content}"
        );
        let leftover_count = fs::read_dir(&temp_dir)
            .expect("read temp dir")
            .filter_map(|entry| entry.ok())
            .filter(|entry| entry.file_name().to_string_lossy().ends_with(".tmp"))
            .count();
        assert_eq!(leftover_count, 0);

        let _ = fs::remove_dir_all(&temp_dir);
    }

    #[test]
    fn test_time_format_serde() {
        let auto: TimeFormat = serde_json::from_str(r#""auto""#).unwrap();
        assert_eq!(auto, TimeFormat::Auto);

        let h24: TimeFormat = serde_json::from_str(r#""24h""#).unwrap();
        assert_eq!(h24, TimeFormat::Hours24);

        let h12: TimeFormat = serde_json::from_str(r#""12h""#).unwrap();
        assert_eq!(h12, TimeFormat::Hours12);

        assert_eq!(
            serde_json::to_string(&TimeFormat::Auto).unwrap(),
            r#""auto""#
        );
        assert_eq!(
            serde_json::to_string(&TimeFormat::Hours24).unwrap(),
            r#""24h""#
        );
        assert_eq!(
            serde_json::to_string(&TimeFormat::Hours12).unwrap(),
            r#""12h""#
        );
    }
}
