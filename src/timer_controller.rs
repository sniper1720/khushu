use std::cell::{Cell, RefCell};
use std::collections::HashSet;
use std::rc::Rc;

use chrono::{Duration, Local, NaiveDate};

use crate::adkar;

use crate::config::AppConfig;
use crate::i18n::{tr, tr_with_args};
use crate::location;
use crate::notifications::show_notification;
use crate::time::{
    PrayerEngine, PrayerSchedule, apply_timezone_override, next_prayer_from_schedule,
};

pub struct PrayerState {
    pub hero_text: String,
    pub hijri_text: String,
    pub location_text: String,
    pub next_prayer_name: String,
    /// Minute-precision tray menu summary. The tray refresh compares strings, so
    /// this changes once a minute instead of once a second like `hero_text`.
    pub tray_status_text: String,
    /// Next-prayer text for the optional panel label (`XAyatanaLabel`).
    pub next_prayer_summary: String,
    pub adhan_playing: bool,
    pub adhan_prayer_name: Option<String>,
    pub is_iqamah: bool,
}

struct IqamahDisplay {
    hero_text: String,
    prayer_name: String,
    remaining_minutes: i64,
}

type IqamahTarget = (String, chrono::DateTime<chrono::Local>);
type IqamahCountdown = Rc<RefCell<Option<IqamahTarget>>>;

struct DailyState {
    today_schedule: Option<PrayerSchedule>,
    tomorrow_schedule: Option<PrayerSchedule>,
    today_iqamah: [Option<chrono::DateTime<Local>>; 5],
    previous_isha_iqamah: Option<(chrono::DateTime<Local>, chrono::DateTime<Local>)>,
    hijri_text: String,
    location_text: String,
    cache_date: NaiveDate,
}

fn compute_daily_state(
    config: &AppConfig,
    prayer_engine: &PrayerEngine,
    today: NaiveDate,
) -> DailyState {
    let tomorrow = today.succ_opt().unwrap_or(today);
    let language = config.language();

    let use_mawaqit = config.prayer_times_source() == crate::config::PrayerTimesSource::Mawaqit;
    let today_schedule = if use_mawaqit {
        crate::time::schedule_for_config(config, today)
            .ok()
            .map(|prayer_result| prayer_result.schedule)
    } else {
        prayer_engine
            .get_prayer_times(today)
            .ok()
            .map(|prayer_result| apply_timezone_override(config, prayer_result.schedule))
    };
    let tomorrow_schedule = if use_mawaqit {
        crate::time::schedule_for_config(config, tomorrow)
            .ok()
            .map(|prayer_result| prayer_result.schedule)
    } else {
        prayer_engine
            .get_prayer_times(tomorrow)
            .ok()
            .map(|prayer_result| apply_timezone_override(config, prayer_result.schedule))
    };
    let today_iqamah = if use_mawaqit {
        crate::time::iqamah_times_for_date(config, today)
            .unwrap_or_else(|| std::array::from_fn(|_| None))
    } else {
        std::array::from_fn(|_| None)
    };
    let previous_isha_iqamah = if use_mawaqit {
        let yesterday = today.pred_opt().unwrap_or(today);
        let previous_schedule = crate::time::schedule_for_config(config, yesterday)
            .ok()
            .map(|prayer_result| prayer_result.schedule);
        let previous_iqamah =
            crate::time::iqamah_times_for_date(config, yesterday).and_then(|times| times[4]);
        previous_schedule
            .zip(previous_iqamah)
            .map(|(schedule, iqamah)| (schedule.isha, iqamah))
    } else {
        None
    };

    let hijri_text = crate::time::format_hijri_date(today, config.hijri_offset());

    let location_text = location::display_location_label(config, &language);

    DailyState {
        today_schedule,
        tomorrow_schedule,
        today_iqamah,
        previous_isha_iqamah,
        hijri_text,
        location_text,
        cache_date: today,
    }
}

fn find_next_prayer(
    today_schedule: Option<&PrayerSchedule>,
    tomorrow_schedule: Option<&PrayerSchedule>,
    now: chrono::DateTime<Local>,
    today: NaiveDate,
) -> Option<(String, chrono::DateTime<Local>, NaiveDate)> {
    // Scan today then tomorrow with the same rule rather than assuming the
    // tomorrow-Fajr fallback is always ahead: at high latitude a day's Fajr can
    // fall on the previous evening, so the fallback may already be in the past.
    // A two-schedule scan returns the first genuinely future prayer.
    let tomorrow = today.succ_opt().unwrap_or(today);
    [(today_schedule, today), (tomorrow_schedule, tomorrow)]
        .into_iter()
        .find_map(|(schedule, date)| {
            schedule.and_then(|schedule| {
                next_prayer_from_schedule(schedule, now).map(|(name, time)| (name, time, date))
            })
        })
}

fn current_iqamah_target(
    schedule: &PrayerSchedule,
    now: chrono::DateTime<Local>,
    iqamah_minutes: &std::collections::HashMap<String, u32>,
    mosque_iqamah: Option<&[Option<chrono::DateTime<Local>>; 5]>,
    previous_isha: Option<(chrono::DateTime<Local>, chrono::DateTime<Local>)>,
) -> Option<(String, chrono::DateTime<Local>)> {
    let five_prayers = [
        ("Fajr", schedule.fajr),
        ("Dhuhr", schedule.dhuhr),
        ("Asr", schedule.asr),
        ("Maghrib", schedule.maghrib),
        ("Isha", schedule.isha),
    ];
    if let Some(mosque_times) = mosque_iqamah {
        let mut candidates: Vec<(&str, chrono::DateTime<Local>, chrono::DateTime<Local>)> =
            five_prayers
                .into_iter()
                .enumerate()
                .filter_map(|(slot, (name, adhan))| {
                    mosque_times[slot].map(|iqamah| (name, adhan, iqamah))
                })
                .collect();
        if let Some((adhan, iqamah)) = previous_isha {
            candidates.push(("Isha", adhan, iqamah));
        }
        return candidates
            .into_iter()
            .filter(|(_name, adhan, _iqamah)| now >= *adhan)
            .max_by_key(|(_name, adhan, _iqamah)| *adhan)
            .map(|(name, _adhan, iqamah)| (name.to_string(), iqamah));
    }

    // Keep the most recent prayer whose adhan started, even after its iqamah time,
    // so the notification can fire once audio ends; the countdown only shows future time.
    five_prayers
        .into_iter()
        .rev()
        .find_map(|(name, scan_time)| {
            let iqamah_mins = iqamah_minutes.get(name).copied().unwrap_or(10) as i64;
            let iqamah_end = scan_time + Duration::minutes(iqamah_mins);
            (now >= scan_time).then(|| (name.to_string(), iqamah_end))
        })
}

// `already_handled` lists prayers whose adhan was raised today; a missed window stays recoverable.
fn adhan_should_raise(
    now: chrono::DateTime<Local>,
    scan_time: chrono::DateTime<Local>,
    window: Duration,
    already_handled: bool,
) -> bool {
    now >= scan_time
        && !already_handled
        && now.signed_duration_since(scan_time) < window.max(MIN_ADHAN_WINDOW)
}

/// Whether an iqamah time that just passed is still within the notification grace window;
/// older targets belong to previous prayers and must not notify late after a restart.
fn iqamah_notification_is_due(
    iqamah_end: chrono::DateTime<Local>,
    now: chrono::DateTime<Local>,
) -> bool {
    let elapsed = now.signed_duration_since(iqamah_end);
    elapsed >= Duration::zero() && elapsed <= IQAMAH_NOTIFICATION_GRACE
}

fn iqamah_target_matches(
    notified_target: Option<&IqamahTarget>,
    iqamah_name: &str,
    iqamah_end: chrono::DateTime<Local>,
) -> bool {
    notified_target.is_some_and(|(notified_name, notified_end)| {
        notified_name == iqamah_name && *notified_end == iqamah_end
    })
}

const MAWAQIT_REFRESH_INTERVAL_SECONDS: u32 = 3600;

fn adhan_audio_has_ended(
    adhan_playing: bool,
    adhan_ended_at: Option<chrono::DateTime<Local>>,
    now: chrono::DateTime<Local>,
) -> bool {
    !adhan_playing
        && adhan_ended_at
            .is_none_or(|ended_at| now.signed_duration_since(ended_at) >= ADHAN_END_QUIET_PERIOD)
}

const SECONDS_PER_MINUTE: i64 = 60;
const SECONDS_PER_HOUR: i64 = SECONDS_PER_MINUTE * 60;
const ADHAN_END_QUIET_PERIOD: Duration = Duration::seconds(60);
const MIN_ADHAN_WINDOW: Duration = Duration::seconds(60);
const IQAMAH_NOTIFICATION_GRACE: Duration = Duration::minutes(10);
const MORNING_DIKR_1_WINDOW: std::ops::Range<Duration> = Duration::minutes(1)..Duration::minutes(6);
const MORNING_DIKR_2_WINDOW: std::ops::Range<Duration> =
    Duration::minutes(30)..Duration::minutes(31);
const EVENING_DIKR_1_WINDOW: std::ops::Range<Duration> =
    Duration::minutes(15)..Duration::minutes(16);
const EVENING_DIKR_2_WINDOW: std::ops::Range<Duration> =
    Duration::minutes(45)..Duration::minutes(46);
const NIGHT_DIKR_1_WINDOW: std::ops::Range<Duration> = Duration::minutes(30)..Duration::minutes(31);
const NIGHT_DIKR_2_WINDOW: std::ops::Range<Duration> = Duration::minutes(60)..Duration::minutes(61);

fn mawaqit_cache_fetched_today(
    cache: Option<&crate::config::MawaqitCache>,
    today: NaiveDate,
) -> bool {
    cache.is_some_and(|cache| cache.fetched_on == today.to_string())
}

fn cache_has_iqamah(cache: &crate::config::MawaqitCache) -> bool {
    cache.iqamah_months.len() == 12 && cache.iqamah_months.iter().any(|month| !month.is_empty())
}

/// Whether a completed daily refresh still matches the active source and URL;
/// a URL or source change supersedes the older result.
fn mawaqit_refresh_still_applies(config: &AppConfig, request_url: &str) -> bool {
    config.prayer_times_source() == crate::config::PrayerTimesSource::Mawaqit
        && config.mawaqit_url().as_deref() == Some(request_url)
}

fn minutes_remaining(seconds: i64) -> i64 {
    (seconds.max(0) + SECONDS_PER_MINUTE - 1) / SECONDS_PER_MINUTE
}

fn format_hero_countdown(duration: Duration) -> String {
    let total_seconds = duration.num_seconds().max(0);
    format!(
        "{:02}:{:02}:{:02}",
        total_seconds / SECONDS_PER_HOUR,
        (total_seconds % SECONDS_PER_HOUR) / SECONDS_PER_MINUTE,
        total_seconds % SECONDS_PER_MINUTE,
    )
}

fn format_iqamah_hero(prayer_name: &str, duration: Duration) -> String {
    let countdown = format_hero_countdown(duration);
    // TRANSLATORS: First placeholder is the prayer name; second is the remaining HH:MM:SS time.
    tr_with_args("Iqamah for {} in {}", &[&tr(prayer_name), &countdown])
}

fn format_countdown_short(name: &str, duration: Duration) -> String {
    let total_minutes = minutes_remaining(duration.num_seconds());
    let remaining_text = if total_minutes < 60 {
        format!(
            "{}{}",
            total_minutes,
            // TRANSLATORS: Abbreviation for minutes in the tray countdown, for example 8h 46m.
            tr("m")
        )
    } else {
        format!(
            "{}{} {:02}{}",
            total_minutes / 60,
            // TRANSLATORS: Abbreviation for hours in the tray countdown, for example 8h 46m.
            tr("h"),
            total_minutes % 60,
            // TRANSLATORS: Abbreviation for minutes in the tray countdown, for example 8h 46m.
            tr("m")
        )
    };
    // TRANSLATORS: First placeholder is the prayer name; second is the remaining time.
    tr_with_args("{} in {}", &[&tr(name), &remaining_text])
}

struct PrayerStateInputs {
    next: Option<(String, chrono::DateTime<Local>)>,
    next_display_name: Option<String>,
    now: chrono::DateTime<Local>,
    hijri_text: String,
    location_text: String,
    adhan_playing: bool,
    adhan_prayer_name: Option<String>,
    iqamah_display: Option<IqamahDisplay>,
    unavailable_text: String,
}

fn assemble_prayer_state(inputs: PrayerStateInputs) -> PrayerState {
    let PrayerStateInputs {
        next,
        next_display_name,
        now,
        hijri_text,
        location_text,
        adhan_playing,
        adhan_prayer_name,
        iqamah_display,
        unavailable_text,
    } = inputs;
    match next {
        Some((name, time)) => {
            let display_name = next_display_name.unwrap_or_else(|| name.clone());
            let duration = time.signed_duration_since(now);
            let total_seconds = duration.num_seconds();
            let hero_text = if total_seconds > 0 {
                let countdown = format_hero_countdown(duration);
                // TRANSLATORS: First placeholder is the prayer name; second is the remaining HH:MM:SS time.
                tr_with_args("{} in {}", &[&tr(&display_name), &countdown])
            } else {
                format!("{} {}", tr("It's time for"), tr(&display_name))
            };
            let next_prayer_summary = if total_seconds > 0 {
                format_countdown_short(&display_name, duration)
            } else {
                // TRANSLATORS: Shown when the next prayer time has arrived, for example Fajr now.
                tr_with_args("{} now", &[&tr(&display_name)])
            };
            let next_prayer_status = next_prayer_summary.clone();
            let is_iqamah = iqamah_display.is_some();
            let (hero_text, tray_status_text) = match iqamah_display {
                Some(IqamahDisplay {
                    hero_text,
                    prayer_name,
                    remaining_minutes,
                }) => {
                    let prayer_name = tr(&prayer_name);
                    let tray_status_text = if remaining_minutes <= 1 {
                        // TRANSLATORS: {} is the prayer name. "1m" is a one-minute abbreviation.
                        tr_with_args("Iqamah for {} in 1m", &[&prayer_name])
                    } else {
                        let remaining_minutes = remaining_minutes.to_string();
                        // TRANSLATORS: {} is the prayer name. The second {} is a minute count with the "m" abbreviation.
                        tr_with_args("Iqamah for {} in {}m", &[&prayer_name, &remaining_minutes])
                    };
                    (hero_text, tray_status_text)
                }
                None => (hero_text, next_prayer_status),
            };
            PrayerState {
                hero_text,
                hijri_text,
                location_text,
                next_prayer_name: name,
                tray_status_text,
                next_prayer_summary,
                adhan_playing,
                adhan_prayer_name,
                is_iqamah,
            }
        }
        None => PrayerState {
            hero_text: unavailable_text.clone(),
            hijri_text,
            location_text,
            next_prayer_name: String::new(),
            tray_status_text: unavailable_text,
            next_prayer_summary: String::new(),
            adhan_playing,
            adhan_prayer_name,
            is_iqamah: false,
        },
    }
}
fn adkar_due<'a>(
    dikrs: &'a [adkar::Dikr],
    index: usize,
    elapsed: Duration,
    threshold: std::ops::Range<Duration>,
    sent: &mut Option<NaiveDate>,
    today: NaiveDate,
) -> Option<&'a adkar::Dikr> {
    if threshold.contains(&elapsed) && *sent != Some(today) {
        *sent = Some(today);
        dikrs.get(index)
    } else {
        None
    }
}

fn build_prayer_engine(config: &AppConfig) -> PrayerEngine {
    PrayerEngine::new(
        config.latitude(),
        config.longitude(),
        &config.method(),
        &config.madhab(),
        &config.high_latitude_rule(),
        &config.polar_estimation_method(),
    )
}

fn rebuild_prayer_engine_and_schedule(
    config: &AppConfig,
    prayer_engine_cache: &Rc<RefCell<Option<PrayerEngine>>>,
    daily_state: &Rc<RefCell<Option<DailyState>>>,
) {
    *prayer_engine_cache.borrow_mut() = Some(build_prayer_engine(config));
    let today = crate::time::effective_today(config);
    let prayer_engine = prayer_engine_cache.borrow();
    if let Some(prayer_engine) = prayer_engine.as_ref() {
        *daily_state.borrow_mut() = Some(compute_daily_state(config, prayer_engine, today));
    }
}

pub fn start_prayer_timer(config: AppConfig, on_state: impl Fn(PrayerState) + 'static) {
    use std::sync::atomic::{AtomicBool, Ordering};
    static HAS_CORE_TIMER: AtomicBool = AtomicBool::new(false);
    let is_core_timer = !HAS_CORE_TIMER.swap(true, Ordering::SeqCst);

    // Within a running session each reminder fires at most once per prayer per day,
    // so a later schedule correction never repeats one the user already received.
    let prayers_handled: Rc<RefCell<HashSet<String>>> = Rc::new(RefCell::new(HashSet::new()));
    let upcoming_notified_prayer: Rc<RefCell<Option<String>>> = Rc::new(RefCell::new(None));
    let adhan_for_prayer: Rc<RefCell<Option<String>>> = Rc::new(RefCell::new(None));
    let iqamah_countdown: IqamahCountdown = Rc::new(RefCell::new(None));
    let iqamah_notified_target: Rc<RefCell<Option<IqamahTarget>>> = Rc::new(RefCell::new(None));
    let adhan_ended_at: Rc<RefCell<Option<chrono::DateTime<Local>>>> = Rc::new(RefCell::new(None));

    struct TodayAdkar {
        date: NaiveDate,
        morning: Vec<crate::adkar::Dikr>,
        evening: Vec<crate::adkar::Dikr>,
        night: Vec<crate::adkar::Dikr>,
    }

    let default_date = Local::now().naive_local().date() - Duration::days(1);
    let today_adkar = Rc::new(RefCell::new(TodayAdkar {
        date: default_date,
        morning: vec![],
        evening: vec![],
        night: vec![],
    }));

    let morning_dikr_1_sent: Rc<RefCell<Option<NaiveDate>>> = Rc::new(RefCell::new(None));
    let morning_dikr_2_sent: Rc<RefCell<Option<NaiveDate>>> = Rc::new(RefCell::new(None));
    let evening_dikr_1_sent: Rc<RefCell<Option<NaiveDate>>> = Rc::new(RefCell::new(None));
    let evening_dikr_2_sent: Rc<RefCell<Option<NaiveDate>>> = Rc::new(RefCell::new(None));
    let night_dikr_1_sent: Rc<RefCell<Option<NaiveDate>>> = Rc::new(RefCell::new(None));
    let night_dikr_2_sent: Rc<RefCell<Option<NaiveDate>>> = Rc::new(RefCell::new(None));

    let prayer_engine_cache: Rc<RefCell<Option<PrayerEngine>>> = Rc::new(RefCell::new(None));
    let daily_state: Rc<RefCell<Option<DailyState>>> = Rc::new(RefCell::new(None));

    // Config changes that affect the prayer engine (coordinates, method,
    // madhab, high-latitude rule, polar estimation) call this immediately, so
    // the schedule is never more than one notification stale.
    let rebuild_prayer_engine: Rc<dyn Fn()> = Rc::new({
        let config_for_prayer_engine_rebuild = config.clone();
        let prayer_engine_cache = prayer_engine_cache.clone();
        let daily_state = daily_state.clone();
        move || {
            rebuild_prayer_engine_and_schedule(
                &config_for_prayer_engine_rebuild,
                &prayer_engine_cache,
                &daily_state,
            );
        }
    });

    // Recompute the daily state when a config change does not invalidate the
    // prayer engine (language, prayer-times-source, timezone-mode). The prayer
    // engine cache is already populated; if it is not yet (first tick has not
    // run), rebuild it first so the schedule stays consistent.
    let recompute_schedule: Rc<dyn Fn()> = Rc::new({
        let config_for_daily_state_recompute = config.clone();
        let prayer_engine_cache = prayer_engine_cache.clone();
        let daily_state = daily_state.clone();
        let rebuild_prayer_engine = rebuild_prayer_engine.clone();
        move || {
            let today = crate::time::effective_today(&config_for_daily_state_recompute);
            let prayer_engine = prayer_engine_cache.borrow();
            if let Some(prayer_engine) = prayer_engine.as_ref() {
                *daily_state.borrow_mut() = Some(compute_daily_state(
                    &config_for_daily_state_recompute,
                    prayer_engine,
                    today,
                ));
            } else {
                drop(prayer_engine);
                rebuild_prayer_engine();
            }
        }
    });

    {
        let rebuild = rebuild_prayer_engine.clone();
        crate::connect_to_properties(
            &config,
            crate::PRAYER_ENGINE_INVALIDATING_PROPERTIES,
            move || {
                rebuild();
            },
        );
        let recompute = recompute_schedule.clone();
        crate::connect_to_properties(&config, crate::SCHEDULE_REFRESH_PROPERTIES, move || {
            recompute();
        });
    }

    if is_core_timer {
        let mawaqit_config = config.clone();
        let legacy_iqamah_refresh_done = Rc::new(Cell::new(false));
        let attempt_mawaqit_refresh = move || {
            if mawaqit_config.prayer_times_source() != crate::config::PrayerTimesSource::Mawaqit {
                return;
            }
            let cache = mawaqit_config.mawaqit_cache();
            let needs_legacy_iqamah_refresh = !legacy_iqamah_refresh_done.get()
                && cache
                    .as_ref()
                    .is_some_and(|cached| !cache_has_iqamah(cached));
            if !mawaqit_config.mawaqit_auto_refresh_daily() && !needs_legacy_iqamah_refresh {
                return;
            }
            if crate::mawaqit::manual_fetch_in_flight() {
                return;
            }
            let Some(url) = mawaqit_config.mawaqit_url() else {
                return;
            };
            let today = crate::time::effective_today(&mawaqit_config);
            if !needs_legacy_iqamah_refresh && mawaqit_cache_fetched_today(cache.as_ref(), today) {
                return;
            }
            if needs_legacy_iqamah_refresh {
                legacy_iqamah_refresh_done.set(true);
            }
            let config_for_mawaqit = mawaqit_config.clone();
            let cache_revision_at_start = AppConfig::mawaqit_cache_revision();
            gtk4::glib::spawn_future_local(async move {
                match crate::mawaqit::fetch_mawaqit_cache_detailed(&url).await {
                    Ok(cache) => {
                        // A manual refresh that completed first advanced the revision; its result must win.
                        if !mawaqit_refresh_still_applies(&config_for_mawaqit, &url)
                            || crate::mawaqit::manual_fetch_in_flight()
                            || AppConfig::mawaqit_cache_revision() != cache_revision_at_start
                        {
                            return;
                        }
                        config_for_mawaqit.set_mawaqit_cache(Some(cache.clone()));
                        config_for_mawaqit.set_mawaqit_url(Some(cache.url.clone()));
                        config_for_mawaqit.save();
                    }
                    Err(error) => {
                        log::error!("Automatic Mawaqit refresh failed: {error}");
                    }
                }
            });
        };
        attempt_mawaqit_refresh();
        gtk4::glib::timeout_add_seconds_local(MAWAQIT_REFRESH_INTERVAL_SECONDS, move || {
            attempt_mawaqit_refresh();
            gtk4::glib::ControlFlow::Continue
        });
    }

    let mawaqit_cache_revision = Rc::new(Cell::new(AppConfig::mawaqit_cache_revision()));

    gtk4::glib::timeout_add_seconds_local(1, move || {
        if prayer_engine_cache.borrow().is_none() {
            *prayer_engine_cache.borrow_mut() = Some(build_prayer_engine(&config));
        }

        let prayer_engine_guard = prayer_engine_cache.borrow();
        let Some(prayer_engine) = prayer_engine_guard.as_ref() else {
            drop(prayer_engine_guard);
            return gtk4::glib::ControlFlow::Continue;
        };
        let today = crate::time::effective_today(&config);
        let language = crate::i18n::supported_language_code(&config.language());
        let current_mawaqit_cache_revision = AppConfig::mawaqit_cache_revision();
        let mawaqit_cache_refreshed = mawaqit_cache_revision
            .replace(current_mawaqit_cache_revision)
            != current_mawaqit_cache_revision;

        // Non-config gaps the tick fills: startup state, Mawaqit cache revision, date rollover.
        let mut state_guard = daily_state.borrow_mut();
        let date_changed = state_guard
            .as_ref()
            .map(|state| state.cache_date != today)
            .unwrap_or(true);
        let schedule_changed = mawaqit_cache_refreshed || date_changed;
        if schedule_changed {
            let fresh = compute_daily_state(&config, prayer_engine, today);
            *state_guard = Some(fresh);
        }
        let hijri_text = state_guard
            .as_ref()
            .map(|state| state.hijri_text.clone())
            .unwrap_or_default();
        let location_text = state_guard
            .as_ref()
            .map(|state| state.location_text.clone())
            .unwrap_or_default();
        let today_schedule = state_guard
            .as_ref()
            .and_then(|state| state.today_schedule.clone());
        let tomorrow_schedule = state_guard
            .as_ref()
            .and_then(|state| state.tomorrow_schedule.clone());
        let today_iqamah = state_guard
            .as_ref()
            .map(|state| state.today_iqamah)
            .unwrap_or_else(|| std::array::from_fn(|_| None));
        let previous_isha_iqamah = state_guard
            .as_ref()
            .and_then(|state| state.previous_isha_iqamah);
        drop(state_guard);
        drop(prayer_engine_guard);

        let use_mawaqit = config.prayer_times_source() == crate::config::PrayerTimesSource::Mawaqit;
        let now = crate::time::effective_now(&config);

        if date_changed {
            prayers_handled.borrow_mut().clear();
            *iqamah_notified_target.borrow_mut() = None;
        }

        let next = find_next_prayer(
            today_schedule.as_ref(),
            tomorrow_schedule.as_ref(),
            now,
            today,
        );
        let next_canonical = next
            .as_ref()
            .map(|(name, time, _date)| (name.clone(), *time));
        let next_display_name = next
            .as_ref()
            .map(|(name, _time, date)| crate::time::prayer_display_name(name, *date));
        // Keep this guard across midnight for the same prayer; clear it when the next prayer changes.
        if upcoming_notified_prayer.borrow().as_deref()
            != next_canonical.as_ref().map(|(name, _)| name.as_str())
        {
            *upcoming_notified_prayer.borrow_mut() = None;
        }

        let adhan_playing = crate::audio::is_adhan();
        let adhan_was_playing = adhan_for_prayer.borrow().is_some();
        if !adhan_playing && adhan_was_playing {
            *adhan_ended_at.borrow_mut() = Some(now);
        }
        if !adhan_playing {
            *adhan_for_prayer.borrow_mut() = None;
        }
        let adhan_ended = adhan_audio_has_ended(adhan_playing, *adhan_ended_at.borrow(), now);

        let iqamah_countdown_update = today_schedule.as_ref().and_then(|schedule| {
            current_iqamah_target(
                schedule,
                now,
                &config.iqamah_minutes(),
                use_mawaqit.then_some(&today_iqamah),
                previous_isha_iqamah,
            )
        });
        let iqamah_countdown_changed = *iqamah_countdown.borrow() != iqamah_countdown_update;
        if iqamah_countdown_changed {
            *iqamah_countdown.borrow_mut() = iqamah_countdown_update;
        }

        if let Some((name, time)) = next_canonical.as_ref() {
            let display_name = next_display_name.clone().unwrap_or_else(|| name.clone());
            let total_seconds = time.signed_duration_since(now).num_seconds();

            if is_core_timer
                && config.pre_prayer_notify()
                && !config.adhan_only_mode()
                && total_seconds > 0
                && total_seconds <= config.pre_prayer_minutes() as i64 * SECONDS_PER_MINUTE
                && name != "Sunrise"
                && upcoming_notified_prayer
                    .borrow()
                    .as_deref()
                    .is_none_or(|notified_prayer| notified_prayer != name.as_str())
            {
                show_notification(
                    &format!("{} {}", tr("Upcoming Prayer:"), tr(&display_name)),
                    &format!(
                        "{} {} {} {}",
                        tr(&display_name),
                        tr("is in"),
                        config.pre_prayer_minutes(),
                        tr("minutes")
                    ),
                    false,
                    &tr("Open Khushu"),
                    &tr("Stop Adhan"),
                );
                *upcoming_notified_prayer.borrow_mut() = Some(name.clone());
            }

            if is_core_timer {
                let mut handled = prayers_handled.borrow_mut();
                if let Some(ref scan_schedule) = today_schedule {
                    for (slot, (scan_name, scan_time)) in [
                        ("Fajr", scan_schedule.fajr),
                        ("Dhuhr", scan_schedule.dhuhr),
                        ("Asr", scan_schedule.asr),
                        ("Maghrib", scan_schedule.maghrib),
                        ("Isha", scan_schedule.isha),
                    ]
                    .into_iter()
                    .enumerate()
                    {
                        let window = if use_mawaqit {
                            today_iqamah[slot]
                                .map(|end| end.signed_duration_since(scan_time))
                                .unwrap_or_default()
                        } else {
                            Duration::minutes(
                                config
                                    .iqamah_minutes()
                                    .get(scan_name)
                                    .copied()
                                    .unwrap_or(10) as i64,
                            )
                        };
                        if adhan_should_raise(now, scan_time, window, handled.contains(scan_name)) {
                            let scan_display_name =
                                crate::time::prayer_display_name(scan_name, today);
                            show_notification(
                                &format!("{} {}", tr("It's time for"), tr(&scan_display_name)),
                                &format!(
                                    "{} {}.",
                                    tr("It is now time for"),
                                    tr(&scan_display_name)
                                ),
                                true,
                                &tr("Open Khushu"),
                                &tr("Stop Adhan"),
                            );

                            let adhan_path = config
                                .adhan_sound_path()
                                .unwrap_or_else(|| "assets/audio/Madinah.mp3".to_string());
                            if !config.adhan_muted() {
                                crate::audio::play_adhan(&adhan_path, config.adhan_volume());
                                *adhan_for_prayer.borrow_mut() = Some(scan_name.to_string());
                            }
                            handled.insert(scan_name.to_string());
                        }
                    }
                }
            }

            if is_core_timer && config.adkar_notification_enabled() && !config.adhan_only_mode() {
                let mut lists = today_adkar.borrow_mut();
                if lists.date != today {
                    let adkar_set = adkar::get_adkar(&language);
                    let favorites = config.favorites();
                    lists.morning =
                        adkar_set.daily_picks(adkar::DikrCategory::Morning, 2, &favorites);
                    lists.evening =
                        adkar_set.daily_picks(adkar::DikrCategory::Evening, 2, &favorites);
                    lists.night = adkar_set.daily_picks(adkar::DikrCategory::Night, 2, &favorites);
                    lists.date = today;
                }
                drop(lists);

                if adhan_ended && let Some(schedule) = today_schedule.as_ref() {
                    let fajr_elapsed = now.signed_duration_since(schedule.fajr);
                    let asr_elapsed = now.signed_duration_since(schedule.asr);
                    let isha_elapsed = now.signed_duration_since(schedule.isha);

                    let adkar_lists = today_adkar.borrow();

                    if let Some(dikr) = adkar_due(
                        &adkar_lists.morning,
                        0,
                        fajr_elapsed,
                        MORNING_DIKR_1_WINDOW,
                        &mut morning_dikr_1_sent.borrow_mut(),
                        today,
                    ) {
                        let body = if language == "ar" {
                            &dikr.arabic
                        } else {
                            &dikr.translation
                        };
                        show_notification(
                            &tr("Morning Adkar"),
                            body,
                            false,
                            &tr("Open Khushu"),
                            &tr("Stop Adhan"),
                        );
                    }
                    if let Some(dikr) = adkar_due(
                        &adkar_lists.morning,
                        1,
                        fajr_elapsed,
                        MORNING_DIKR_2_WINDOW,
                        &mut morning_dikr_2_sent.borrow_mut(),
                        today,
                    ) {
                        let body = if language == "ar" {
                            &dikr.arabic
                        } else {
                            &dikr.translation
                        };
                        show_notification(
                            &tr("Morning Adkar"),
                            body,
                            false,
                            &tr("Open Khushu"),
                            &tr("Stop Adhan"),
                        );
                    }

                    if let Some(dikr) = adkar_due(
                        &adkar_lists.evening,
                        0,
                        asr_elapsed,
                        EVENING_DIKR_1_WINDOW,
                        &mut evening_dikr_1_sent.borrow_mut(),
                        today,
                    ) {
                        let body = if language == "ar" {
                            &dikr.arabic
                        } else {
                            &dikr.translation
                        };
                        show_notification(
                            &tr("Evening Adkar"),
                            body,
                            false,
                            &tr("Open Khushu"),
                            &tr("Stop Adhan"),
                        );
                    }
                    if let Some(dikr) = adkar_due(
                        &adkar_lists.evening,
                        1,
                        asr_elapsed,
                        EVENING_DIKR_2_WINDOW,
                        &mut evening_dikr_2_sent.borrow_mut(),
                        today,
                    ) {
                        let body = if language == "ar" {
                            &dikr.arabic
                        } else {
                            &dikr.translation
                        };
                        show_notification(
                            &tr("Evening Adkar"),
                            body,
                            false,
                            &tr("Open Khushu"),
                            &tr("Stop Adhan"),
                        );
                    }

                    if let Some(dikr) = adkar_due(
                        &adkar_lists.night,
                        0,
                        isha_elapsed,
                        NIGHT_DIKR_1_WINDOW,
                        &mut night_dikr_1_sent.borrow_mut(),
                        today,
                    ) {
                        let body = if language == "ar" {
                            &dikr.arabic
                        } else {
                            &dikr.translation
                        };
                        show_notification(
                            &tr("Night Adkar"),
                            body,
                            false,
                            &tr("Open Khushu"),
                            &tr("Stop Adhan"),
                        );
                    }
                    if let Some(dikr) = adkar_due(
                        &adkar_lists.night,
                        1,
                        isha_elapsed,
                        NIGHT_DIKR_2_WINDOW,
                        &mut night_dikr_2_sent.borrow_mut(),
                        today,
                    ) {
                        let body = if language == "ar" {
                            &dikr.arabic
                        } else {
                            &dikr.translation
                        };
                        show_notification(
                            &tr("Night Adkar"),
                            body,
                            false,
                            &tr("Open Khushu"),
                            &tr("Stop Adhan"),
                        );
                    }
                }
            }
        }

        if is_core_timer && adhan_ended {
            let due_iqamah = iqamah_countdown
                .borrow()
                .as_ref()
                .filter(|(_name, iqamah_end)| iqamah_notification_is_due(*iqamah_end, now))
                .cloned();
            if let Some((iqamah_name, iqamah_end)) = due_iqamah
                && config.iqamah_notify()
                && !config.adhan_only_mode()
                && !iqamah_target_matches(
                    iqamah_notified_target.borrow().as_ref(),
                    &iqamah_name,
                    iqamah_end,
                )
            {
                let display_name = crate::time::prayer_display_name(&iqamah_name, today);
                show_notification(
                    &format!("{} {}", tr("Iqamah"), tr(&display_name)),
                    &format!("{} {}.", tr("It is time for Iqamah of"), tr(&display_name)),
                    false,
                    &tr("Open Khushu"),
                    &tr("Stop Adhan"),
                );
                *iqamah_notified_target.borrow_mut() = Some((iqamah_name, iqamah_end));
            }
        }

        let iqamah_display = {
            let state = iqamah_countdown.borrow();
            if let Some((iqamah_name, iqamah_end)) = state.as_ref() {
                let remaining = iqamah_end.signed_duration_since(now);
                if remaining.num_seconds() > 0 {
                    let display_name = crate::time::prayer_display_name(iqamah_name, today);
                    Some(IqamahDisplay {
                        hero_text: format_iqamah_hero(&display_name, remaining),
                        prayer_name: display_name,
                        remaining_minutes: minutes_remaining(remaining.num_seconds()),
                    })
                } else {
                    None
                }
            } else {
                None
            }
        };

        let unavailable_text = if use_mawaqit {
            tr("Prayer times unavailable")
        } else {
            tr("Prayer times unavailable. Retrying...")
        };
        on_state(assemble_prayer_state(PrayerStateInputs {
            next: next_canonical,
            next_display_name,
            now,
            hijri_text,
            location_text,
            adhan_playing,
            adhan_prayer_name: adhan_for_prayer.borrow().clone(),
            iqamah_display,
            unavailable_text,
        }));

        gtk4::glib::ControlFlow::Continue
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::{HighLatitudeChoice, PolarEstimationMethod};
    use adkar::Dikr;

    fn make_dikr(arabic: &str, translation: &str) -> Dikr {
        Dikr {
            id: String::new(),
            category: adkar::DikrCategory::Morning,
            count: 0,
            count_display: None,
            arabic: arabic.to_string(),
            translation: translation.to_string(),
            reference: String::new(),
        }
    }

    #[test]
    fn adkar_due_returns_none_when_not_in_threshold() {
        let dikrs = vec![make_dikr("صباح الخير", "Good morning")];
        let mut sent = None;

        let due_adkar = adkar_due(
            &dikrs,
            0,
            Duration::seconds(5),
            Duration::seconds(10)..Duration::seconds(20),
            &mut sent,
            NaiveDate::from_ymd_opt(2026, 7, 29).unwrap(),
        );

        assert!(due_adkar.is_none());
        assert_eq!(sent, None);
    }

    #[test]
    fn adkar_due_returns_dikr_when_in_threshold() {
        let dikrs = vec![make_dikr("صباح الخير", "Good morning")];
        let mut sent = None;
        let today = NaiveDate::from_ymd_opt(2026, 7, 29).unwrap();

        let due_adkar = adkar_due(
            &dikrs,
            0,
            Duration::seconds(15),
            Duration::seconds(10)..Duration::seconds(20),
            &mut sent,
            today,
        );

        assert!(due_adkar.is_some());
        assert_eq!(due_adkar.unwrap().arabic, "صباح الخير");
        assert_eq!(sent, Some(today));
    }

    #[test]
    fn adkar_due_returns_none_after_already_sent_today() {
        let dikrs = vec![make_dikr("صباح الخير", "Good morning")];
        let today = NaiveDate::from_ymd_opt(2026, 7, 29).unwrap();
        let mut sent = Some(today);

        let due_adkar = adkar_due(
            &dikrs,
            0,
            Duration::seconds(15),
            Duration::seconds(10)..Duration::seconds(20),
            &mut sent,
            today,
        );

        assert!(due_adkar.is_none());
        assert_eq!(sent, Some(today));
    }

    #[test]
    fn adkar_due_returns_none_for_out_of_bounds_index() {
        let dikrs = vec![make_dikr("صباح الخير", "Good morning")];
        let mut sent = None;
        let today = NaiveDate::from_ymd_opt(2026, 7, 29).unwrap();

        let due_adkar = adkar_due(
            &dikrs,
            5,
            Duration::seconds(15),
            Duration::seconds(10)..Duration::seconds(20),
            &mut sent,
            today,
        );

        assert!(due_adkar.is_none());
    }

    #[test]
    fn adkar_due_returns_second_dikr_for_index_1() {
        let dikrs = vec![make_dikr("الأول", "First"), make_dikr("الثاني", "Second")];
        let mut sent = None;
        let today = NaiveDate::from_ymd_opt(2026, 7, 29).unwrap();

        let due_adkar = adkar_due(
            &dikrs,
            1,
            Duration::seconds(15),
            Duration::seconds(10)..Duration::seconds(20),
            &mut sent,
            today,
        );

        assert!(due_adkar.is_some());
        assert_eq!(due_adkar.unwrap().arabic, "الثاني");
    }

    #[test]
    fn adkar_due_resets_next_day() {
        let dikrs = vec![make_dikr("صباح الخير", "Good morning")];
        let yesterday = NaiveDate::from_ymd_opt(2026, 7, 28).unwrap();
        let today = NaiveDate::from_ymd_opt(2026, 7, 29).unwrap();
        let mut sent = Some(yesterday);

        let due_adkar = adkar_due(
            &dikrs,
            0,
            Duration::seconds(15),
            Duration::seconds(10)..Duration::seconds(20),
            &mut sent,
            today,
        );

        assert!(due_adkar.is_some());
        assert_eq!(sent, Some(today));
    }

    #[test]
    fn find_next_prayer_continues_to_tomorrow_fajr_when_today_exhausted() {
        let now = Local::now();

        let today = PrayerSchedule {
            fajr: now - Duration::hours(12),
            shurooq: now - Duration::hours(11),
            dhuhr: now - Duration::hours(6),
            asr: now - Duration::hours(3),
            maghrib: now - Duration::hours(1),
            isha: now - Duration::minutes(30),
        };

        let tomorrow = PrayerSchedule {
            fajr: now + Duration::hours(5),
            shurooq: now + Duration::hours(6),
            dhuhr: now + Duration::hours(10),
            asr: now + Duration::hours(13),
            maghrib: now + Duration::hours(15),
            isha: now + Duration::hours(16),
        };

        let next_prayer =
            find_next_prayer(Some(&today), Some(&tomorrow), now, now.date_naive()).unwrap();

        assert_eq!(next_prayer.0, "Fajr");
        assert!(next_prayer.1 > now, "next prayer must be in the future");
        assert_eq!(next_prayer.1, now + Duration::hours(5));
    }

    #[test]
    fn find_next_prayer_returns_none_when_both_schedules_exhausted() {
        let now = Local::now();
        let today = PrayerSchedule {
            fajr: now - Duration::hours(12),
            shurooq: now - Duration::hours(11),
            dhuhr: now - Duration::hours(6),
            asr: now - Duration::hours(3),
            maghrib: now - Duration::hours(1),
            isha: now - Duration::minutes(30),
        };
        let tomorrow = PrayerSchedule {
            fajr: now - Duration::hours(12),
            shurooq: now - Duration::hours(11),
            dhuhr: now - Duration::hours(6),
            asr: now - Duration::hours(3),
            maghrib: now - Duration::minutes(30),
            isha: now - Duration::minutes(1),
        };

        assert!(find_next_prayer(Some(&today), Some(&tomorrow), now, now.date_naive()).is_none());
    }

    #[test]
    fn find_next_prayer_skips_past_tomorrow_slots_to_future_one() {
        let now = Local::now();
        let today = PrayerSchedule {
            fajr: now - Duration::hours(12),
            shurooq: now - Duration::hours(11),
            dhuhr: now - Duration::hours(6),
            asr: now - Duration::hours(3),
            maghrib: now - Duration::hours(1),
            isha: now - Duration::minutes(30),
        };
        let tomorrow = PrayerSchedule {
            fajr: now - Duration::minutes(10),
            shurooq: now + Duration::minutes(20),
            dhuhr: now + Duration::hours(5),
            asr: now + Duration::hours(8),
            maghrib: now + Duration::hours(10),
            isha: now + Duration::hours(11),
        };

        let next_prayer =
            find_next_prayer(Some(&today), Some(&tomorrow), now, now.date_naive()).unwrap();

        assert_eq!(next_prayer.0, "Sunrise");
        assert_eq!(next_prayer.1, now + Duration::minutes(20));
    }

    #[test]
    fn iqamah_notification_is_due_only_near_the_iqamah_time() {
        let now = Local::now();
        assert!(iqamah_notification_is_due(now - Duration::minutes(1), now));
        assert!(iqamah_notification_is_due(now - Duration::minutes(10), now));
        assert!(!iqamah_notification_is_due(
            now - Duration::minutes(10) - Duration::seconds(1),
            now
        ));
        assert!(!iqamah_notification_is_due(now + Duration::minutes(1), now));
        assert!(
            !iqamah_notification_is_due(now - Duration::hours(2), now),
            "a restart hours later must not announce an old iqamah"
        );
    }

    #[test]
    fn iqamah_target_matches_requires_the_same_prayer_and_instant() {
        let now = Local::now();
        let notified = ("Isha".to_string(), now);
        assert!(iqamah_target_matches(Some(&notified), "Isha", now));
        assert!(!iqamah_target_matches(
            Some(&notified),
            "Isha",
            now + Duration::days(1)
        ));
        assert!(!iqamah_target_matches(Some(&notified), "Dhuhr", now));
        assert!(!iqamah_target_matches(None, "Isha", now));
    }

    #[test]
    fn adhan_audio_has_ended_waits_for_current_playback_and_quiet_period() {
        let now = Local::now();
        assert!(!adhan_audio_has_ended(
            true,
            Some(now - Duration::minutes(10)),
            now
        ));
        assert!(adhan_audio_has_ended(false, None, now));
        assert!(!adhan_audio_has_ended(
            false,
            Some(now - Duration::seconds(30)),
            now
        ));
        assert!(adhan_audio_has_ended(
            false,
            Some(now - Duration::seconds(60)),
            now
        ));
    }

    #[test]
    fn current_iqamah_target_returns_active_prayer_inside_window() {
        let now = Local::now();
        let dhuhr_time = now - Duration::minutes(2);
        let schedule = PrayerSchedule {
            fajr: now - Duration::hours(5),
            shurooq: now - Duration::hours(4),
            dhuhr: dhuhr_time,
            asr: now + Duration::hours(2),
            maghrib: now + Duration::hours(4),
            isha: now + Duration::hours(5),
        };
        let iqamah_minutes =
            std::collections::HashMap::from([("Dhuhr".to_string(), 5), ("Asr".to_string(), 5)]);

        let iqamah_target = current_iqamah_target(&schedule, now, &iqamah_minutes, None, None);

        assert_eq!(
            iqamah_target.as_ref().map(|(name, _)| name.as_str()),
            Some("Dhuhr")
        );
        assert_eq!(iqamah_target.unwrap().1, dhuhr_time + Duration::minutes(5));
    }

    #[test]
    fn current_iqamah_target_returns_the_current_prayer_after_the_iqamah_time() {
        // The target must outlive the countdown so the notification block can see it once
        // adhan audio ends; returning None at the iqamah time makes the alert unreachable.
        let now = Local::now();
        let dhuhr_time = now - Duration::hours(2);
        let schedule = PrayerSchedule {
            fajr: now - Duration::hours(5),
            shurooq: now - Duration::hours(4),
            dhuhr: dhuhr_time,
            asr: now + Duration::hours(2),
            maghrib: now + Duration::hours(4),
            isha: now + Duration::hours(5),
        };
        let iqamah_minutes = std::collections::HashMap::from([("Dhuhr".to_string(), 10)]);

        let iqamah_target = current_iqamah_target(&schedule, now, &iqamah_minutes, None, None);

        assert_eq!(
            iqamah_target.as_ref().map(|(name, _)| name.as_str()),
            Some("Dhuhr")
        );
        assert_eq!(iqamah_target.unwrap().1, dhuhr_time + Duration::minutes(10));
    }

    #[test]
    fn current_iqamah_target_returns_none_before_the_first_adhan() {
        let now = Local::now();
        let schedule = PrayerSchedule {
            fajr: now + Duration::hours(1),
            shurooq: now + Duration::hours(2),
            dhuhr: now + Duration::hours(6),
            asr: now + Duration::hours(9),
            maghrib: now + Duration::hours(12),
            isha: now + Duration::hours(14),
        };
        let iqamah_minutes = std::collections::HashMap::from([("Fajr".to_string(), 5)]);

        assert!(current_iqamah_target(&schedule, now, &iqamah_minutes, None, None).is_none());
    }

    #[test]
    fn current_iqamah_target_prefers_latest_eligible_prayer() {
        let now = Local::now();
        let asr_time = now - Duration::minutes(3);
        let isha_time = now - Duration::minutes(1);
        let schedule = PrayerSchedule {
            fajr: now - Duration::hours(6),
            shurooq: now - Duration::hours(5),
            dhuhr: now - Duration::hours(4),
            asr: asr_time,
            maghrib: now + Duration::hours(1),
            isha: isha_time,
        };
        let iqamah_minutes =
            std::collections::HashMap::from([("Asr".to_string(), 5), ("Isha".to_string(), 5)]);

        let iqamah_target = current_iqamah_target(&schedule, now, &iqamah_minutes, None, None);

        assert_eq!(
            iqamah_target.as_ref().map(|(name, _)| name.as_str()),
            Some("Isha")
        );
        assert_eq!(iqamah_target.unwrap().1, isha_time + Duration::minutes(5));
    }

    #[test]
    fn current_iqamah_target_uses_mosque_iqamah_instead_of_user_delays() {
        let now = Local::now();
        let schedule = PrayerSchedule {
            fajr: now - Duration::hours(5),
            shurooq: now - Duration::hours(4),
            dhuhr: now - Duration::hours(2),
            asr: now - Duration::minutes(10),
            maghrib: now + Duration::hours(1),
            isha: now + Duration::hours(2),
        };
        let user_delays = std::collections::HashMap::from([("Asr".to_string(), 60)]);
        let mosque_iqamah = [
            Some(now - Duration::hours(5) + Duration::minutes(20)),
            Some(now - Duration::hours(2) + Duration::minutes(10)),
            Some(now - Duration::minutes(10) + Duration::minutes(15)),
            Some(now + Duration::hours(1) + Duration::minutes(5)),
            Some(now + Duration::hours(2) + Duration::minutes(10)),
        ];

        let target =
            current_iqamah_target(&schedule, now, &user_delays, Some(&mosque_iqamah), None)
                .expect("Asr mosque iqamah target");

        assert_eq!(target.0, "Asr");
        assert_eq!(target.1, now + Duration::minutes(5));
    }

    #[test]
    fn current_iqamah_target_keeps_previous_mosque_isha_after_midnight() {
        let now = Local::now();
        let schedule = PrayerSchedule {
            fajr: now + Duration::hours(2),
            shurooq: now + Duration::hours(3),
            dhuhr: now + Duration::hours(7),
            asr: now + Duration::hours(10),
            maghrib: now + Duration::hours(12),
            isha: now + Duration::hours(13),
        };
        let mosque_iqamah = [None, None, None, None, None];
        let previous_isha_target = now + Duration::minutes(20);

        let target = current_iqamah_target(
            &schedule,
            now,
            &std::collections::HashMap::new(),
            Some(&mosque_iqamah),
            Some((now - Duration::hours(5), previous_isha_target)),
        )
        .expect("previous Isha target before today's first adhan");

        assert_eq!(target.0, "Isha");
        assert_eq!(target.1, previous_isha_target);
    }

    #[test]
    fn current_iqamah_target_is_none_when_mosque_iqamah_is_missing() {
        let now = Local::now();
        let schedule = PrayerSchedule {
            fajr: now - Duration::hours(5),
            shurooq: now - Duration::hours(4),
            dhuhr: now - Duration::hours(2),
            asr: now - Duration::minutes(10),
            maghrib: now + Duration::hours(1),
            isha: now + Duration::hours(2),
        };
        let user_delays = std::collections::HashMap::from([("Asr".to_string(), 60)]);
        let missing_mosque_iqamah = [None, None, None, None, None];

        assert!(
            current_iqamah_target(
                &schedule,
                now,
                &user_delays,
                Some(&missing_mosque_iqamah),
                None
            )
            .is_none(),
            "missing mosque iqamah must not fall back to user delays"
        );
    }

    fn make_mawaqit_cache(fetched_on: &str) -> crate::config::MawaqitCache {
        crate::config::MawaqitCache {
            url: String::new(),
            mosque_name: None,
            timezone: None,
            latitude: None,
            longitude: None,
            country_code: None,
            resolved_city: None,
            year: 2026,
            months: vec![],
            iqamah_months: vec![],
            jumuah_times: vec![],
            fetched_on: fetched_on.to_string(),
        }
    }

    #[test]
    fn daily_state_uses_the_mosque_date_for_the_hijri_label() {
        let today = NaiveDate::from_ymd_opt(2026, 11, 30).unwrap();
        let mut months = vec![std::collections::BTreeMap::new(); 12];
        months[10].insert(
            30,
            ["05:00", "06:00", "12:00", "15:00", "18:00", "19:00"].map(String::from),
        );
        let cache = crate::config::MawaqitCache {
            url: "https://mawaqit.net".to_string(),
            mosque_name: None,
            timezone: Some("Pacific/Kiritimati".to_string()),
            latitude: Some(1.87),
            longitude: Some(-157.4),
            country_code: None,
            resolved_city: None,
            year: 2026,
            months,
            iqamah_months: vec![],
            jumuah_times: vec![],
            fetched_on: String::new(),
        };
        let config = AppConfig::default();
        config.set_prayer_times_source(crate::config::PrayerTimesSource::Mawaqit);
        config.set_mawaqit_cache(Some(cache));

        let prayer_engine = build_prayer_engine(&config);
        let daily_state = compute_daily_state(&config, &prayer_engine, today);

        assert_eq!(daily_state.cache_date, today);
        assert!(daily_state.today_schedule.is_some());
        assert_eq!(
            daily_state.hijri_text,
            crate::time::format_hijri_date(today, config.hijri_offset())
        );
    }

    #[test]
    fn mawaqit_cache_fetched_today_matches_cache_date() {
        let today = NaiveDate::from_ymd_opt(2026, 8, 11).unwrap();
        assert!(mawaqit_cache_fetched_today(
            Some(&make_mawaqit_cache("2026-08-11")),
            today
        ));
        assert!(!mawaqit_cache_fetched_today(
            Some(&make_mawaqit_cache("2026-08-10")),
            today
        ));
        assert!(!mawaqit_cache_fetched_today(None, today));
    }

    #[test]
    fn legacy_cache_detection_requires_twelve_months_with_iqamah_data() {
        let mut cache = make_mawaqit_cache("2026-08-11");
        assert!(!cache_has_iqamah(&cache));

        cache.iqamah_months = vec![std::collections::BTreeMap::new(); 12];
        assert!(!cache_has_iqamah(&cache));

        cache.iqamah_months[0].insert(
            1,
            std::array::from_fn(|_| crate::config::IqamahTime {
                clock: "05:30".to_string(),
                day_offset: 0,
            }),
        );
        assert!(cache_has_iqamah(&cache));

        cache.iqamah_months.truncate(11);
        assert!(!cache_has_iqamah(&cache));
    }

    #[test]
    fn a_mawaqit_refresh_is_superseded_by_a_url_or_source_change() {
        let config = AppConfig::default();
        config.set_prayer_times_source(crate::config::PrayerTimesSource::Mawaqit);
        config.set_mawaqit_url(Some("https://mawaqit.net/en/mosque-a".to_string()));
        assert!(mawaqit_refresh_still_applies(
            &config,
            "https://mawaqit.net/en/mosque-a"
        ));

        config.set_mawaqit_url(Some("https://mawaqit.net/en/mosque-b".to_string()));
        assert!(!mawaqit_refresh_still_applies(
            &config,
            "https://mawaqit.net/en/mosque-a"
        ));

        config.set_prayer_times_source(crate::config::PrayerTimesSource::Calculated);
        assert!(!mawaqit_refresh_still_applies(
            &config,
            "https://mawaqit.net/en/mosque-b"
        ));
    }

    #[test]
    fn assemble_prayer_state_returns_fallback_when_next_is_none() {
        let state = assemble_prayer_state(PrayerStateInputs {
            next: None,
            next_display_name: None,
            now: Local::now(),
            hijri_text: "hijri".to_string(),
            location_text: "location".to_string(),
            adhan_playing: false,
            adhan_prayer_name: None,
            iqamah_display: None,
            unavailable_text: tr("Prayer times unavailable. Retrying...").to_string(),
        });

        assert_eq!(state.hero_text, tr("Prayer times unavailable. Retrying..."));
        assert_eq!(state.next_prayer_name, "");
        assert_eq!(
            state.tray_status_text,
            tr("Prayer times unavailable. Retrying...")
        );
        assert_eq!(state.next_prayer_summary, "");
        assert!(!state.is_iqamah);
    }

    #[test]
    fn assemble_prayer_state_fallback_preserves_adhan_state() {
        let state = assemble_prayer_state(PrayerStateInputs {
            next: None,
            next_display_name: None,
            now: Local::now(),
            hijri_text: String::new(),
            location_text: String::new(),
            adhan_playing: true,
            adhan_prayer_name: Some("Fajr".to_string()),
            iqamah_display: None,
            unavailable_text: tr("Prayer times unavailable. Retrying...").to_string(),
        });

        assert!(state.adhan_playing);
        assert_eq!(state.adhan_prayer_name.as_deref(), Some("Fajr"));
    }

    #[test]
    fn assemble_prayer_state_renders_countdown_when_next_exists() {
        let now = Local::now();
        let next = (String::from("Dhuhr"), now + Duration::minutes(90));

        let state = assemble_prayer_state(PrayerStateInputs {
            next: Some(next),
            next_display_name: None,
            now,
            hijri_text: String::new(),
            location_text: String::new(),
            adhan_playing: false,
            adhan_prayer_name: None,
            iqamah_display: None,
            unavailable_text: tr("Prayer times unavailable. Retrying...").to_string(),
        });

        assert_eq!(state.next_prayer_name, "Dhuhr");
        assert_eq!(
            state.tray_status_text,
            format_countdown_short("Dhuhr", Duration::minutes(90))
        );
        assert_eq!(
            state.next_prayer_summary,
            format_countdown_short("Dhuhr", Duration::minutes(90))
        );
        assert_eq!(
            state.hero_text,
            tr_with_args("{} in {}", &[&tr("Dhuhr"), "01:30:00"])
        );
        assert!(!state.is_iqamah);
    }

    #[test]
    fn assemble_prayer_state_prefers_iqamah_hero_when_active() {
        let now = Local::now();
        let next = (String::from("Dhuhr"), now + Duration::minutes(90));
        let iqamah_hero = String::from("Iqamah Fajr 00:05");

        let state = assemble_prayer_state(PrayerStateInputs {
            next: Some(next),
            next_display_name: None,
            now,
            hijri_text: String::new(),
            location_text: String::new(),
            adhan_playing: false,
            adhan_prayer_name: None,
            iqamah_display: Some(IqamahDisplay {
                hero_text: iqamah_hero.clone(),
                prayer_name: "Fajr".to_string(),
                remaining_minutes: 5,
            }),
            unavailable_text: tr("Prayer times unavailable. Retrying...").to_string(),
        });

        assert_eq!(state.hero_text, iqamah_hero);
        assert_eq!(
            state.tray_status_text,
            tr_with_args("Iqamah for {} in {}m", &[&tr("Fajr"), "5"])
        );
        assert_eq!(
            state.next_prayer_summary,
            format_countdown_short("Dhuhr", Duration::minutes(90))
        );
        assert!(state.is_iqamah);
    }

    #[test]
    fn assemble_prayer_state_uses_singular_iqamah_minute() {
        let now = Local::now();
        let next = (String::from("Dhuhr"), now + Duration::minutes(90));

        let state = assemble_prayer_state(PrayerStateInputs {
            next: Some(next),
            next_display_name: None,
            now,
            hijri_text: String::new(),
            location_text: String::new(),
            adhan_playing: false,
            adhan_prayer_name: None,
            iqamah_display: Some(IqamahDisplay {
                hero_text: String::from("Iqamah Fajr 00:30"),
                prayer_name: "Fajr".to_string(),
                remaining_minutes: 1,
            }),
            unavailable_text: tr("Prayer times unavailable. Retrying...").to_string(),
        });

        assert_eq!(
            state.tray_status_text,
            tr_with_args("Iqamah for {} in 1m", &[&tr("Fajr")])
        );
    }

    #[test]
    fn format_countdown_short_uses_units() {
        let minutes = format!("17{}", tr("m"));
        assert_eq!(
            format_countdown_short("Fajr", Duration::minutes(17)),
            tr_with_args("{} in {}", &[&tr("Fajr"), minutes.as_str()])
        );
        let hours_minutes = format!("1{} 23{}", tr("h"), tr("m"));
        assert_eq!(
            format_countdown_short("Fajr", Duration::minutes(83)),
            tr_with_args("{} in {}", &[&tr("Fajr"), hours_minutes.as_str()])
        );
        let one_minute = format!("1{}", tr("m"));
        assert_eq!(
            format_countdown_short("Fajr", Duration::seconds(59)),
            tr_with_args("{} in {}", &[&tr("Fajr"), one_minute.as_str()])
        );
    }

    #[test]
    fn format_iqamah_hero_uses_hours_minutes_seconds() {
        let duration = Duration::minutes(75) + Duration::seconds(15);
        assert_eq!(
            format_iqamah_hero("Dhuhr", duration),
            tr_with_args("Iqamah for {} in {}", &[&tr("Dhuhr"), "01:15:15"])
        );
        assert_eq!(format_hero_countdown(Duration::seconds(59)), "00:00:59");
        assert_eq!(format_hero_countdown(Duration::minutes(5)), "00:05:00");
        assert_eq!(format_hero_countdown(Duration::hours(2)), "02:00:00");
    }

    #[test]
    fn assemble_prayer_state_summarizes_arrival() {
        let now = Local::now();
        let next = (String::from("Dhuhr"), now - Duration::minutes(1));

        let state = assemble_prayer_state(PrayerStateInputs {
            next: Some(next),
            next_display_name: None,
            now,
            hijri_text: String::new(),
            location_text: String::new(),
            adhan_playing: false,
            adhan_prayer_name: None,
            iqamah_display: None,
            unavailable_text: tr("Prayer times unavailable. Retrying...").to_string(),
        });

        assert_eq!(
            state.next_prayer_summary,
            tr_with_args("{} now", &[&tr("Dhuhr")])
        );
    }

    #[test]
    fn adhan_should_raise_true_inside_window_when_not_handled() {
        let now = Local::now();
        let scan_time = now - Duration::minutes(5);

        assert!(adhan_should_raise(
            now,
            scan_time,
            Duration::minutes(10),
            false
        ));
    }

    #[test]
    fn adhan_should_raise_false_when_window_missed() {
        // Regression: v1.3.4 inserted the prayer into `handled` even when its
        // adhan window was already missed, poisoning it for the rest of the day.
        let now = Local::now();
        let scan_time = now - Duration::hours(2);

        assert!(!adhan_should_raise(
            now,
            scan_time,
            Duration::minutes(10),
            false
        ));
    }

    #[test]
    fn adhan_should_raise_false_when_already_handled() {
        let now = Local::now();
        let scan_time = now - Duration::seconds(5);

        assert!(!adhan_should_raise(
            now,
            scan_time,
            Duration::minutes(10),
            true
        ));
    }

    #[test]
    fn adhan_should_raise_false_before_scan_time() {
        let now = Local::now();
        let scan_time = now + Duration::minutes(1);

        assert!(!adhan_should_raise(
            now,
            scan_time,
            Duration::minutes(10),
            false
        ));
    }

    #[test]
    fn adhan_should_raise_respects_zero_iqamah_minutes_floor() {
        let now = Local::now();
        let scan_time = now - Duration::seconds(30);

        assert!(adhan_should_raise(now, scan_time, Duration::zero(), false));
        assert!(!adhan_should_raise(now, scan_time, Duration::zero(), true));
    }

    fn today_fajr_and_isha(
        daily_state: &Rc<RefCell<Option<DailyState>>>,
    ) -> (chrono::DateTime<Local>, chrono::DateTime<Local>) {
        let state = daily_state.borrow();
        let schedule = state
            .as_ref()
            .and_then(|state| state.today_schedule.as_ref())
            .expect("today schedule");
        (schedule.fajr, schedule.isha)
    }

    fn subscribe_prayer_engine_rebuild(
        config: &AppConfig,
        prayer_engine_cache: &Rc<RefCell<Option<PrayerEngine>>>,
        daily_state: &Rc<RefCell<Option<DailyState>>>,
    ) -> Vec<gtk4::glib::SignalHandlerId> {
        let rebuild = {
            let config = config.clone();
            let prayer_engine_cache = prayer_engine_cache.clone();
            let daily_state = daily_state.clone();
            Rc::new(move || {
                rebuild_prayer_engine_and_schedule(&config, &prayer_engine_cache, &daily_state)
            })
        };
        crate::connect_to_properties(
            config,
            crate::PRAYER_ENGINE_INVALIDATING_PROPERTIES,
            move || rebuild(),
        )
    }

    #[test]
    fn high_latitude_rule_rebuild_changes_the_cached_schedule() {
        let config = AppConfig::default();
        config.set_latitude(69.6492);
        config.set_longitude(18.9553);
        config.set_high_latitude_rule(HighLatitudeChoice::MiddleOfTheNight);

        let prayer_engine_cache: Rc<RefCell<Option<PrayerEngine>>> = Rc::new(RefCell::new(None));
        let daily_state: Rc<RefCell<Option<DailyState>>> = Rc::new(RefCell::new(None));
        rebuild_prayer_engine_and_schedule(&config, &prayer_engine_cache, &daily_state);
        let (middle_fajr, middle_isha) = today_fajr_and_isha(&daily_state);

        config.set_high_latitude_rule(HighLatitudeChoice::SeventhOfTheNight);
        rebuild_prayer_engine_and_schedule(&config, &prayer_engine_cache, &daily_state);
        let (seventh_fajr, seventh_isha) = today_fajr_and_isha(&daily_state);

        assert_ne!(middle_fajr, seventh_fajr);
        assert_ne!(middle_isha, seventh_isha);
    }

    #[test]
    fn polar_estimation_rebuild_changes_the_cached_schedule() {
        let config = AppConfig::default();
        config.set_latitude(69.6492);
        config.set_longitude(18.9553);
        config.set_polar_estimation_method(PolarEstimationMethod::NearestLatitude);

        let prayer_engine_cache: Rc<RefCell<Option<PrayerEngine>>> = Rc::new(RefCell::new(None));
        let daily_state: Rc<RefCell<Option<DailyState>>> = Rc::new(RefCell::new(None));
        rebuild_prayer_engine_and_schedule(&config, &prayer_engine_cache, &daily_state);
        let (nearest_fajr, nearest_isha) = today_fajr_and_isha(&daily_state);

        config.set_polar_estimation_method(PolarEstimationMethod::Reference45);
        rebuild_prayer_engine_and_schedule(&config, &prayer_engine_cache, &daily_state);
        let (reference_fajr, reference_isha) = today_fajr_and_isha(&daily_state);

        assert_ne!(nearest_fajr, reference_fajr);
        assert_ne!(nearest_isha, reference_isha);
    }

    #[test]
    fn prayer_engine_subscription_rebuilds_on_rule_change() {
        let config = AppConfig::default();
        config.set_latitude(69.6492);
        config.set_longitude(18.9553);
        config.set_high_latitude_rule(HighLatitudeChoice::MiddleOfTheNight);

        let prayer_engine_cache: Rc<RefCell<Option<PrayerEngine>>> = Rc::new(RefCell::new(None));
        let daily_state: Rc<RefCell<Option<DailyState>>> = Rc::new(RefCell::new(None));
        rebuild_prayer_engine_and_schedule(&config, &prayer_engine_cache, &daily_state);
        let (initial_fajr, initial_isha) = today_fajr_and_isha(&daily_state);

        let _handlers =
            subscribe_prayer_engine_rebuild(&config, &prayer_engine_cache, &daily_state);

        config.set_high_latitude_rule(HighLatitudeChoice::SeventhOfTheNight);

        let (rebuilt_fajr, rebuilt_isha) = today_fajr_and_isha(&daily_state);
        assert_ne!(initial_fajr, rebuilt_fajr);
        assert_ne!(initial_isha, rebuilt_isha);
    }

    #[test]
    fn prayer_engine_subscription_rebuilds_on_polar_estimation_change() {
        let config = AppConfig::default();
        config.set_latitude(69.6492);
        config.set_longitude(18.9553);
        config.set_polar_estimation_method(PolarEstimationMethod::NearestLatitude);

        let prayer_engine_cache: Rc<RefCell<Option<PrayerEngine>>> = Rc::new(RefCell::new(None));
        let daily_state: Rc<RefCell<Option<DailyState>>> = Rc::new(RefCell::new(None));
        rebuild_prayer_engine_and_schedule(&config, &prayer_engine_cache, &daily_state);
        let (initial_fajr, initial_isha) = today_fajr_and_isha(&daily_state);

        let _handlers =
            subscribe_prayer_engine_rebuild(&config, &prayer_engine_cache, &daily_state);

        config.set_polar_estimation_method(PolarEstimationMethod::Reference45);

        let (rebuilt_fajr, rebuilt_isha) = today_fajr_and_isha(&daily_state);
        assert_ne!(initial_fajr, rebuilt_fajr);
        assert_ne!(initial_isha, rebuilt_isha);
    }
}
