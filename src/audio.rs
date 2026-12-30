use rodio::{Decoder, DeviceSinkBuilder, Player};
use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::io::Cursor;
use std::path::Path;
use std::rc::{Rc, Weak};
use std::sync::OnceLock;
use std::sync::atomic::{AtomicU8, Ordering};
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel};
use std::thread;
use std::time::Duration;

use gtk4::glib;

use crate::i18n::tr;

const VERSE_DOWNLOAD_CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
const VERSE_DOWNLOAD_TOTAL_TIMEOUT: Duration = Duration::from_secs(60);

static AUDIO_SENDER: OnceLock<Sender<AudioCommand>> = OnceLock::new();
static BUILTIN_AUDIO: OnceLock<HashMap<String, Vec<u8>>> = OnceLock::new();
static VERSE_DOWNLOAD_CLIENT: OnceLock<reqwest::blocking::Client> = OnceLock::new();

fn verse_download_client() -> &'static reqwest::blocking::Client {
    VERSE_DOWNLOAD_CLIENT.get_or_init(|| {
        reqwest::blocking::Client::builder()
            .user_agent(crate::USER_AGENT)
            .connect_timeout(VERSE_DOWNLOAD_CONNECT_TIMEOUT)
            .timeout(VERSE_DOWNLOAD_TOTAL_TIMEOUT)
            .build()
            .expect("Failed to create blocking HTTP client")
    })
}

/// Where an Adhan playback was started. Controls action scoping and whether the
/// notification uses the prayer or test lifecycle.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AdhanOrigin {
    PrayerTime,
    Preview,
    TestNotification,
}

/// Single snapshot of what the audio worker is playing. Adhan and recitation
/// are mutually exclusive: starting one always stops the other.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PlaybackState {
    Idle,
    Adhan(AdhanOrigin),
    Recitation,
}

impl PlaybackState {
    fn encode(self) -> u8 {
        match self {
            Self::Idle => 0,
            Self::Adhan(AdhanOrigin::PrayerTime) => 1,
            Self::Adhan(AdhanOrigin::Preview) => 2,
            Self::Adhan(AdhanOrigin::TestNotification) => 3,
            Self::Recitation => 4,
        }
    }

    fn decode(raw: u8) -> Self {
        match raw {
            0 => Self::Idle,
            1 => Self::Adhan(AdhanOrigin::PrayerTime),
            2 => Self::Adhan(AdhanOrigin::Preview),
            3 => Self::Adhan(AdhanOrigin::TestNotification),
            4 => Self::Recitation,
            _ => Self::Idle,
        }
    }
}

static PLAYBACK_STATE: AtomicU8 = AtomicU8::new(0);

pub fn playback_state() -> PlaybackState {
    PlaybackState::decode(PLAYBACK_STATE.load(Ordering::Acquire))
}

pub fn is_adhan() -> bool {
    matches!(playback_state(), PlaybackState::Adhan(_))
}

pub fn is_reciting() -> bool {
    playback_state() == PlaybackState::Recitation
}

fn set_playback_state(state: PlaybackState) {
    let previous = PlaybackState::decode(PLAYBACK_STATE.swap(state.encode(), Ordering::AcqRel));
    if previous != state {
        notify_playback_state(state);
    }
}

fn adhan_request_allowed(state: PlaybackState, origin: AdhanOrigin) -> bool {
    origin == AdhanOrigin::PrayerTime
        || matches!(state, PlaybackState::Idle | PlaybackState::Recitation)
}

fn stop_adhan_allowed(state: PlaybackState, origin: AdhanOrigin) -> bool {
    matches!(state, PlaybackState::Adhan(active_origin) if active_origin == origin)
}

fn stop_recitation_allowed(state: PlaybackState) -> bool {
    state == PlaybackState::Recitation
}

type RecitationStateCallback = Weak<dyn Fn(bool)>;
type VerseFinishedCallback = Weak<dyn Fn(u32, u32)>;
type PlaybackStateCallback = Weak<dyn Fn(PlaybackState)>;

thread_local! {
    static RECITATION_STATE_CALLBACKS: RefCell<Vec<RecitationStateCallback>> =
        const { RefCell::new(Vec::new()) };
    static VERSE_FINISHED_CALLBACKS: RefCell<Vec<VerseFinishedCallback>> =
        const { RefCell::new(Vec::new()) };
    static PLAYBACK_STATE_CALLBACKS: RefCell<Vec<PlaybackStateCallback>> =
        const { RefCell::new(Vec::new()) };
}

enum AudioCommand {
    PlayAdhan {
        path: String,
        volume: f32,
        origin: AdhanOrigin,
    },
    PlayVerse(String, u32, u32),
    PlaySurah(String, u32, u32, u32),
    StopAdhan(AdhanOrigin),
    StopRecitation,
}

struct DownloadRequest {
    reciter: String,
    surah_number: u32,
    verse: u32,
}

struct DownloadOutcome {
    surah_number: u32,
    verse: u32,
    ok: bool,
}

fn spawn_downloader(outcome_tx: Sender<DownloadOutcome>) -> Sender<DownloadRequest> {
    let (req_tx, req_rx) = channel::<DownloadRequest>();
    thread::spawn(move || {
        while let Ok(req) = req_rx.recv() {
            let ok = download_verse(&req.reciter, req.surah_number, req.verse);
            let _ = outcome_tx.send(DownloadOutcome {
                surah_number: req.surah_number,
                verse: req.verse,
                ok,
            });
        }
    });
    req_tx
}

// Applies every queued download outcome to the downloaded and failed sets.
// A successful retry clears an earlier failure for the same verse; returns the
// number of verses newly recorded as downloaded.
fn record_downloaded_verses(
    outcome_rx: &Receiver<DownloadOutcome>,
    downloaded: &mut HashSet<(u32, u32)>,
    failed: &mut HashSet<(u32, u32)>,
) -> usize {
    let mut newly_downloaded = 0;
    while let Ok(outcome) = outcome_rx.try_recv() {
        let key = (outcome.surah_number, outcome.verse);
        if outcome.ok {
            failed.remove(&key);
            if downloaded.insert(key) {
                newly_downloaded += 1;
            }
        } else {
            failed.insert(key);
        }
    }
    newly_downloaded
}

fn notify_recitation_unavailable() {
    // Called from the audio worker; GApplication notification APIs belong on
    // the main context.
    glib::MainContext::default().invoke(|| {
        crate::notifications::show_notification(
            &tr("Recitation unavailable"),
            &tr("Could not load this verse. Check your connection and try again."),
            crate::notifications::NotificationKind::General,
            &tr("Open Khushu"),
            None,
        );
    });
}

fn ensure_audio_thread() -> &'static Sender<AudioCommand> {
    AUDIO_SENDER.get_or_init(|| {
        let (sender, receiver) = channel();
        thread::spawn(move || {
            run_audio_loop(receiver);
        });
        sender
    })
}

pub fn preload_builtin_audio() {
    BUILTIN_AUDIO.get_or_init(|| {
        let mut map = HashMap::new();
        let presets = [
            ("Madinah.mp3", "audio/Madinah.mp3"),
            ("Makkah.mp3", "audio/Makkah.mp3"),
        ];
        for (key, resource_path) in presets {
            if let Ok(bytes) = gtk4::gio::resources_lookup_data(
                &format!("/io/github/sniper1720/khushu/{resource_path}"),
                gtk4::gio::ResourceLookupFlags::NONE,
            ) {
                map.insert(key.to_string(), bytes.to_vec());
            } else {
                log::error!("Failed to preload builtin audio: {resource_path}");
            }
        }
        map
    });
}

pub fn play_adhan(path_str: &str, volume: f32, origin: AdhanOrigin) {
    let _ = ensure_audio_thread().send(AudioCommand::PlayAdhan {
        path: path_str.to_string(),
        volume,
        origin,
    });
}

pub fn stop_adhan_for_origin(origin: AdhanOrigin) {
    let _ = ensure_audio_thread().send(AudioCommand::StopAdhan(origin));
}

pub fn stop_recitation() {
    let _ = ensure_audio_thread().send(AudioCommand::StopRecitation);
}

pub fn play_verse(reciter: &str, surah_number: u32, verse: u32) {
    let _ = ensure_audio_thread().send(AudioCommand::PlayVerse(
        reciter.to_string(),
        surah_number,
        verse,
    ));
}

pub fn play_surah(reciter: &str, surah_number: u32, start_verse: u32, end_verse: u32) {
    let _ = ensure_audio_thread().send(AudioCommand::PlaySurah(
        reciter.to_string(),
        surah_number,
        start_verse,
        end_verse,
    ));
}

pub fn register_recitation_state_callback(callback: &Rc<dyn Fn(bool)>) {
    RECITATION_STATE_CALLBACKS.with(|registry| {
        let mut registry = registry.borrow_mut();
        registry.retain(|callback| callback.upgrade().is_some());
        registry.push(Rc::downgrade(callback));
    });
}

pub fn register_verse_finished_callback(callback: &Rc<dyn Fn(u32, u32)>) {
    VERSE_FINISHED_CALLBACKS.with(|registry| {
        let mut registry = registry.borrow_mut();
        registry.retain(|callback| callback.upgrade().is_some());
        registry.push(Rc::downgrade(callback));
    });
}

pub fn register_playback_state_callback(callback: &Rc<dyn Fn(PlaybackState)>) {
    PLAYBACK_STATE_CALLBACKS.with(|registry| {
        let mut registry = registry.borrow_mut();
        registry.retain(|callback| callback.upgrade().is_some());
        registry.push(Rc::downgrade(callback));
    });
}

fn notify_playback_state(state: PlaybackState) {
    glib::MainContext::default().invoke(move || {
        let callbacks: Vec<_> = PLAYBACK_STATE_CALLBACKS.with(|registry| {
            let mut registry = registry.borrow_mut();
            registry.retain(|callback| callback.upgrade().is_some());
            registry.iter().filter_map(Weak::upgrade).collect()
        });
        for callback in callbacks {
            callback(state);
        }
    });
}

// Worker-thread callers; hop to the main context, fan out to live
// subscribers, and drop callbacks whose view was torn down.
fn notify_recitation_state(is_reciting: bool) {
    glib::MainContext::default().invoke(move || {
        let callbacks: Vec<_> = RECITATION_STATE_CALLBACKS.with(|registry| {
            let mut registry = registry.borrow_mut();
            registry.retain(|callback| callback.upgrade().is_some());
            registry.iter().filter_map(Weak::upgrade).collect()
        });
        for callback in callbacks {
            callback(is_reciting);
        }
    });
}

fn notify_verse_finished(surah_number: u32, verse: u32) {
    glib::MainContext::default().invoke(move || {
        let callbacks: Vec<_> = VERSE_FINISHED_CALLBACKS.with(|registry| {
            let mut registry = registry.borrow_mut();
            registry.retain(|callback| callback.upgrade().is_some());
            registry.iter().filter_map(Weak::upgrade).collect()
        });
        for callback in callbacks {
            callback(surah_number, verse);
        }
    });
}

pub(crate) fn validate_audio_file(path: &str) -> bool {
    std::fs::File::open(path)
        .ok()
        .and_then(|file| Decoder::new(std::io::BufReader::new(file)).ok())
        .is_some()
}

pub(crate) fn count_downloaded_verse_files(reciter_slug: &str) -> usize {
    let cache_dir = format!(
        "{}/khushu/recitations/{}",
        glib::user_cache_dir().to_string_lossy(),
        reciter_slug
    );
    let Ok(entries) = std::fs::read_dir(cache_dir) else {
        return 0;
    };
    entries
        .filter_map(|entry| entry.ok())
        .filter(|entry| {
            let file_name = entry.file_name();
            let file_name = file_name.to_string_lossy();
            let bytes = file_name.as_bytes();
            bytes.len() == 10
                && bytes[..6].iter().all(u8::is_ascii_digit)
                && &bytes[6..] == b".mp3"
                && entry.metadata().is_ok_and(|metadata| metadata.len() > 0)
        })
        .count()
}

fn get_builtin_bytes(path_str: &str) -> Option<&'static [u8]> {
    let file_name = path_str
        .trim_start_matches("assets/audio/")
        .trim_start_matches("assets/");
    BUILTIN_AUDIO
        .get()
        .and_then(|map| map.get(file_name))
        .map(|value| value.as_slice())
}

const FALLBACK_KEY: &str = "Madinah.mp3";

fn try_play_custom(path_str: &str, player: &Player) -> bool {
    if let Ok(file) = std::fs::File::open(path_str) {
        if let Ok(decoder) = Decoder::new(std::io::BufReader::new(file)) {
            player.append(decoder);
            return true;
        } else {
            log::error!("Failed to decode audio file: {}", path_str);
        }
    } else {
        log::error!("Failed to open audio file: {}", path_str);
    }
    false
}

fn try_play_builtin(path_str: &str, player: &Player) -> bool {
    if let Some(bytes) = get_builtin_bytes(path_str)
        && let Ok(decoder) = Decoder::new(Cursor::new(bytes))
    {
        player.append(decoder);
        return true;
    }
    log::error!("Builtin audio not available: {}", path_str);
    false
}

pub(crate) fn cache_path(reciter: &str, surah_number: u32, verse: u32) -> String {
    format!(
        "{}/khushu/recitations/{}/{:03}{:03}.mp3",
        glib::user_cache_dir().to_string_lossy(),
        reciter,
        surah_number,
        verse
    )
}

pub(crate) fn download_verse(reciter: &str, surah_number: u32, verse: u32) -> bool {
    let path = cache_path(reciter, surah_number, verse);
    if Path::new(&path).exists() {
        if validate_audio_file(&path) {
            return true;
        }
        let _ = std::fs::remove_file(&path);
    }
    let url = format!(
        "https://everyayah.com/data/{}/{:03}{:03}.mp3",
        reciter, surah_number, verse
    );
    log::info!("Downloading: {}", url);
    let response = match verse_download_client().get(&url).send() {
        Ok(response) => response,
        Err(err) => {
            log::error!("Failed to download {}: {}", url, err);
            return false;
        }
    };
    if let Err(err) = response.error_for_status_ref() {
        log::error!("Download HTTP status failed for {}: {}", url, err);
        return false;
    }
    let bytes = match response.bytes() {
        Ok(bytes) => bytes,
        Err(err) => {
            log::error!("Failed to read response bytes for {}: {}", url, err);
            return false;
        }
    };
    if Decoder::new(Cursor::new(bytes.clone())).is_err() {
        log::error!("Downloaded file is not usable audio: {}", url);
        return false;
    }
    if let Err(err) = crate::config::write_file_atomically(Path::new(&path), bytes.as_ref(), 0o600)
    {
        log::error!("Failed to cache {}: {}", path, err);
        return false;
    }
    true
}

fn load_verse_to_player(reciter: &str, surah_number: u32, verse: u32, player: &Player) -> bool {
    let path = cache_path(reciter, surah_number, verse);
    if let Ok(file) = std::fs::File::open(&path) {
        if let Ok(decoder) = Decoder::new(std::io::BufReader::new(file)) {
            player.append(decoder);
            return true;
        } else {
            log::error!("Failed to decode cached verse: {}", path);
            let _ = std::fs::remove_file(&path);
        }
    }
    false
}

fn run_audio_loop(receiver: Receiver<AudioCommand>) {
    let device_sink = match DeviceSinkBuilder::open_default_sink() {
        Ok(sink) => sink,
        Err(err) => {
            log::error!("Failed to open default audio output device: {}", err);
            return;
        }
    };

    let (outcome_tx, outcome_rx) = channel::<DownloadOutcome>();
    let dl_tx = spawn_downloader(outcome_tx);

    let mut current_player: Option<Player> = None;
    let mut is_reciting = false;
    let mut current_reciter = String::new();
    let mut current_verse_surah_number: u32 = 0;
    let mut current_verse_num: u32 = 0;
    let mut end_verse: u32 = 0;
    let mut verse_queue: Vec<u32> = vec![];
    let mut pending_first_verse = false;
    let mut last_preloaded: u32 = 0;
    let mut prev_player_len: usize = 0;
    let mut downloaded: HashSet<(u32, u32)> = HashSet::new();
    let mut download_failed: HashSet<(u32, u32)> = HashSet::new();

    loop {
        record_downloaded_verses(&outcome_rx, &mut downloaded, &mut download_failed);

        match receiver.recv_timeout(Duration::from_millis(200)) {
            Ok(command) => match command {
                AudioCommand::PlayAdhan {
                    path,
                    volume,
                    origin,
                } => {
                    let current_state = playback_state();
                    if !adhan_request_allowed(current_state, origin) {
                        log::info!(
                            "Ignoring Adhan request from {:?} while {:?} is active",
                            origin,
                            current_state
                        );
                        continue;
                    }
                    let was_reciting = current_state == PlaybackState::Recitation;
                    if let Some(player) = current_player.take() {
                        player.stop();
                    }
                    verse_queue.clear();
                    downloaded.clear();
                    download_failed.clear();
                    is_reciting = false;
                    pending_first_verse = false;
                    if was_reciting {
                        notify_recitation_state(false);
                    }

                    let player = Player::connect_new(device_sink.mixer());
                    player.set_volume(volume.clamp(0.0, 1.0));

                    let is_asset = path.starts_with("assets/");
                    let played = if is_asset {
                        try_play_builtin(&path, &player)
                    } else {
                        try_play_custom(&path, &player)
                    };

                    if !played {
                        log::warn!(
                            "Audio playback failed for '{}', falling back to builtin",
                            path
                        );
                        if !try_play_builtin(FALLBACK_KEY, &player) {
                            log::error!("No fallback audio available");
                            set_playback_state(PlaybackState::Idle);
                            continue;
                        }
                    }
                    current_player = Some(player);
                    set_playback_state(PlaybackState::Adhan(origin));
                }
                AudioCommand::PlayVerse(reciter, surah_number, verse) => {
                    log::info!(
                        "PlayVerse: reciter={}, surah_number={}, verse={}",
                        reciter,
                        surah_number,
                        verse,
                    );
                    if let Some(player) = current_player.take() {
                        player.stop();
                    }
                    verse_queue.clear();
                    is_reciting = true;
                    current_reciter = reciter.clone();
                    current_verse_surah_number = surah_number;
                    current_verse_num = verse;
                    downloaded.clear();
                    download_failed.clear();
                    pending_first_verse = true;

                    let player = Player::connect_new(device_sink.mixer());

                    let _ = dl_tx.send(DownloadRequest {
                        reciter,
                        surah_number,
                        verse,
                    });

                    current_player = Some(player);
                    set_playback_state(PlaybackState::Recitation);
                    notify_recitation_state(true);
                }
                AudioCommand::PlaySurah(reciter, surah_number, start_verse, end_verse_val) => {
                    log::info!(
                        "PlaySurah: reciter={}, surah_number={}, start_verse={}, end_verse={}",
                        reciter,
                        surah_number,
                        start_verse,
                        end_verse_val,
                    );
                    if let Some(player) = current_player.take() {
                        player.stop();
                    }
                    verse_queue.clear();
                    downloaded.clear();
                    download_failed.clear();
                    is_reciting = true;
                    current_reciter = reciter.clone();
                    current_verse_surah_number = surah_number;
                    current_verse_num = start_verse;
                    end_verse = end_verse_val;
                    pending_first_verse = true;

                    let player = Player::connect_new(device_sink.mixer());

                    let _ = dl_tx.send(DownloadRequest {
                        reciter: reciter.clone(),
                        surah_number,
                        verse: start_verse,
                    });

                    if start_verse < end_verse_val {
                        let preload_end = (start_verse + 10).min(end_verse_val);
                        let preload_reciter = reciter.clone();
                        for verse_number in (start_verse + 1)..=preload_end {
                            let _ = dl_tx.send(DownloadRequest {
                                reciter: preload_reciter.clone(),
                                surah_number,
                                verse: verse_number,
                            });
                        }
                    }

                    verse_queue = if start_verse < end_verse_val {
                        (start_verse + 1..=end_verse_val).collect()
                    } else {
                        vec![]
                    };
                    current_player = Some(player);
                    set_playback_state(PlaybackState::Recitation);
                    notify_recitation_state(true);
                }
                AudioCommand::StopAdhan(origin) => {
                    let current_state = playback_state();
                    if !stop_adhan_allowed(current_state, origin) {
                        log::debug!(
                            "Ignoring stop Adhan request for {:?} while {:?} is active",
                            origin,
                            current_state
                        );
                        continue;
                    }
                    if let Some(player) = current_player.take() {
                        player.stop();
                    }
                    verse_queue.clear();
                    downloaded.clear();
                    download_failed.clear();
                    is_reciting = false;
                    pending_first_verse = false;
                    set_playback_state(PlaybackState::Idle);
                }
                AudioCommand::StopRecitation => {
                    if !stop_recitation_allowed(playback_state()) {
                        log::debug!(
                            "Ignoring stop recitation request while {:?} is active",
                            playback_state()
                        );
                        continue;
                    }
                    if let Some(player) = current_player.take() {
                        player.stop();
                    }
                    verse_queue.clear();
                    downloaded.clear();
                    download_failed.clear();
                    is_reciting = false;
                    pending_first_verse = false;
                    set_playback_state(PlaybackState::Idle);
                    notify_recitation_state(false);
                }
            },
            Err(RecvTimeoutError::Timeout) => {
                if is_reciting && let Some(player) = current_player.as_ref() {
                    let current_len = player.len();

                    if !pending_first_verse && prev_player_len >= 2 && current_len < prev_player_len
                    {
                        let finished = last_preloaded - 1;
                        if finished >= 1 {
                            notify_verse_finished(current_verse_surah_number, finished);
                        }
                    }

                    if pending_first_verse {
                        if download_failed.remove(&(current_verse_surah_number, current_verse_num))
                        {
                            log::error!("Failed to download the first recitation verse");
                            notify_recitation_unavailable();
                            player.stop();
                            verse_queue.clear();
                            pending_first_verse = false;
                            is_reciting = false;
                            set_playback_state(PlaybackState::Idle);
                            notify_recitation_state(false);
                        } else if downloaded
                            .remove(&(current_verse_surah_number, current_verse_num))
                        {
                            if load_verse_to_player(
                                &current_reciter,
                                current_verse_surah_number,
                                current_verse_num,
                                player,
                            ) {
                                pending_first_verse = false;
                            } else {
                                log::error!("Failed to load the downloaded first recitation verse");
                                notify_recitation_unavailable();
                                player.stop();
                                verse_queue.clear();
                                pending_first_verse = false;
                                is_reciting = false;
                                set_playback_state(PlaybackState::Idle);
                                notify_recitation_state(false);
                            }
                        }
                    } else if current_len <= 1 && !verse_queue.is_empty() {
                        let next = verse_queue[0];
                        if download_failed.remove(&(current_verse_surah_number, next)) {
                            log::error!("Failed to download the next recitation verse");
                            notify_recitation_unavailable();
                            player.stop();
                            verse_queue.clear();
                            is_reciting = false;
                            set_playback_state(PlaybackState::Idle);
                            notify_recitation_state(false);
                        } else if downloaded.remove(&(current_verse_surah_number, next)) {
                            if load_verse_to_player(
                                &current_reciter,
                                current_verse_surah_number,
                                next,
                                player,
                            ) {
                                verse_queue.remove(0);
                                current_verse_num = next;
                                last_preloaded = next;

                                let next_preload = next + 10;
                                if next_preload <= end_verse
                                    && !downloaded
                                        .contains(&(current_verse_surah_number, next_preload))
                                {
                                    let _ = dl_tx.send(DownloadRequest {
                                        reciter: current_reciter.clone(),
                                        surah_number: current_verse_surah_number,
                                        verse: next_preload,
                                    });
                                }
                            } else {
                                log::error!("Failed to load the downloaded recitation verse");
                                notify_recitation_unavailable();
                                player.stop();
                                verse_queue.clear();
                                is_reciting = false;
                                set_playback_state(PlaybackState::Idle);
                                notify_recitation_state(false);
                            }
                        }
                    }
                    prev_player_len = current_len;
                    if is_reciting
                        && player.empty()
                        && !pending_first_verse
                        && verse_queue.is_empty()
                    {
                        notify_verse_finished(current_verse_surah_number, current_verse_num);
                        is_reciting = false;
                        set_playback_state(PlaybackState::Idle);
                        notify_recitation_state(false);
                        current_player = None;
                    }
                } else if let Some(player) = current_player.as_ref()
                    && player.empty()
                {
                    set_playback_state(PlaybackState::Idle);
                    notify_recitation_state(false);
                    current_player = None;
                }
            }
            Err(RecvTimeoutError::Disconnected) => break,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn outcome(ok: bool, surah_number: u32, verse: u32) -> DownloadOutcome {
        DownloadOutcome {
            surah_number,
            verse,
            ok,
        }
    }

    #[test]
    fn a_later_success_clears_an_earlier_failure() {
        let (outcome_tx, outcome_rx) = channel();
        let mut downloaded = HashSet::new();
        let mut failed = HashSet::new();

        outcome_tx.send(outcome(false, 114, 3)).unwrap();
        outcome_tx.send(outcome(true, 114, 3)).unwrap();

        assert_eq!(
            record_downloaded_verses(&outcome_rx, &mut downloaded, &mut failed),
            1
        );
        assert!(downloaded.contains(&(114, 3)));
        assert!(!failed.contains(&(114, 3)));
    }

    #[test]
    fn repeated_outcome_is_counted_once() {
        let (outcome_tx, outcome_rx) = channel();
        let mut downloaded = HashSet::new();
        let mut failed = HashSet::new();

        outcome_tx.send(outcome(true, 2, 255)).unwrap();
        outcome_tx.send(outcome(true, 2, 255)).unwrap();

        assert_eq!(
            record_downloaded_verses(&outcome_rx, &mut downloaded, &mut failed),
            1
        );
        assert_eq!(downloaded.len(), 1);
    }

    #[test]
    fn mixed_outcomes_record_only_the_successful_ones() {
        let (outcome_tx, outcome_rx) = channel();
        let mut downloaded = HashSet::new();
        let mut failed = HashSet::new();

        outcome_tx.send(outcome(true, 18, 10)).unwrap();
        outcome_tx.send(outcome(false, 18, 11)).unwrap();
        outcome_tx.send(outcome(true, 36, 12)).unwrap();

        assert_eq!(
            record_downloaded_verses(&outcome_rx, &mut downloaded, &mut failed),
            2
        );
        assert_eq!(downloaded.len(), 2);
        assert!(downloaded.contains(&(18, 10)));
        assert!(downloaded.contains(&(36, 12)));
        assert_eq!(failed.len(), 1);
        assert!(failed.contains(&(18, 11)));
    }

    #[test]
    fn prayer_time_adhan_is_allowed_from_every_state() {
        let states = [
            PlaybackState::Idle,
            PlaybackState::Adhan(AdhanOrigin::PrayerTime),
            PlaybackState::Adhan(AdhanOrigin::Preview),
            PlaybackState::Adhan(AdhanOrigin::TestNotification),
            PlaybackState::Recitation,
        ];
        for state in states {
            assert!(adhan_request_allowed(state, AdhanOrigin::PrayerTime));
        }
    }

    #[test]
    fn preview_and_test_are_allowed_only_from_idle_or_recitation() {
        let allowed_states = [PlaybackState::Idle, PlaybackState::Recitation];
        let rejected_states = [
            PlaybackState::Adhan(AdhanOrigin::PrayerTime),
            PlaybackState::Adhan(AdhanOrigin::Preview),
            PlaybackState::Adhan(AdhanOrigin::TestNotification),
        ];
        for origin in [AdhanOrigin::Preview, AdhanOrigin::TestNotification] {
            for state in allowed_states {
                assert!(adhan_request_allowed(state, origin));
            }
            for state in rejected_states {
                assert!(!adhan_request_allowed(state, origin));
            }
        }
    }

    #[test]
    fn scoped_stop_adhan_requires_the_active_origin() {
        let origins = [
            AdhanOrigin::PrayerTime,
            AdhanOrigin::Preview,
            AdhanOrigin::TestNotification,
        ];
        for active_origin in origins {
            for requested_origin in origins {
                assert_eq!(
                    stop_adhan_allowed(PlaybackState::Adhan(active_origin), requested_origin),
                    active_origin == requested_origin
                );
            }
        }
        for state in [PlaybackState::Idle, PlaybackState::Recitation] {
            for origin in origins {
                assert!(!stop_adhan_allowed(state, origin));
            }
        }
    }

    #[test]
    fn stop_recitation_only_accepts_recitation() {
        assert!(stop_recitation_allowed(PlaybackState::Recitation));
        assert!(!stop_recitation_allowed(PlaybackState::Idle));
        assert!(!stop_recitation_allowed(PlaybackState::Adhan(
            AdhanOrigin::PrayerTime
        )));
    }
}
