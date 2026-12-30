# Changelog

## [1.3.6] — 2026-12-30

### Added
- **Tray countdown and GNOME panel label**: Tray tooltip and menu show the next prayer countdown; an optional GNOME Shell panel label shows it beside the icon, off by default and requiring the AppIndicator extension (Closes #11)
- **Connected Mosque Iqamah countdown**: When Connected Mosque is active, use the mosque's published Iqamah times for Home and tray countdowns, showing `Iqamah for <prayer> in HH:MM:SS` on Home
- **Jumu'ah label**: On Fridays, Dhuhr appears as `Jumua` in the prayer list, countdown, tray, and notifications
- **Scoped Stop Adhan controls**: Separate prayer, preview, and test Adhan playback; show a prayer-only red Stop Adhan button on Home and a Stop Adhan item at the top of the tray menu while a prayer Adhan plays, including background starts; scope Settings Preview/Test buttons and notification actions to their own playback (Closes #32)
- **Quran reader controls**: Add bookmark toggle controls with `Add Bookmark` and `Remove Bookmark` labels and a `No results` message when Quran search finds nothing
- **Accessibility**: Add accessible labels for icon-only controls across prayer, recitation, Quran, calendar, Adkar, and settings, and make favorite buttons toggles with `Add to Favorites` and `Remove from Favorites` labels

### Changed
- **Connected Mosque**: Reworked to read Mawaqit public mosque pages, including encoded schedule payloads, with manual refresh, daily auto-refresh, mosque timezone display, and preserved per-mode locations and timezones when switching sources
- **Location and privacy**: Auto location is no longer requested while Connected Mosque is active; changing the language no longer resends stored coordinates in Manual or City mode; superseded searches and location updates are cancelled
- **Adhan alerts**: Each prayer's adhan is announced at most once per session; prayer and test notifications request urgent priority, keep Stop Adhan when muted, and are withdrawn when playback ends or the app quits; pausing Quran recitation no longer stops an Adhan
- **Iqamah alerts**: Iqamah countdowns and alerts follow the current prayer, wait for Adhan audio to finish, and use a short grace window after restart
- **Language and time format**: Runtime language changes update tray and Time Format rows; published mosque times follow Auto, 12-hour, and 24-hour Time Format options; startup locale and translation catalog loading were reworked
- **Packaging and translations**: Snap moved to core26; Arch packaging now depends on `libgcc` instead of `gcc-libs`; Snap and Flatpak ship merged GTK and libadwaita catalogs so stock dialogs follow the app language
- **Navigation and configuration**: Sidebar navigation uses native list rows; configuration writes are atomic with restricted permissions and symlink safety

### Fixed
- **Connected Mosque schedules**: Schedules follow the mosque timezone and date across midnight and New Year; numeric share links resolve through the English or canonical mosque page; the display timezone override no longer shifts published mosque times; missing calendar dates show an unavailable message instead of reusing previous-year or calculated times
- **Location and Welcome**: Failed lookups show the real error; Welcome validates coordinates, shows city-search errors inline, and handles autostart opt-out and Flatpak denial before setup continues
- **Quran recitation**: Downloads validate server responses, use request timeouts and atomic cache writes, verify cached files, report real success and failure counts, stop with a clear error when playback cannot load, confirm before deleting downloaded verses, and make End of Juz stop at the correct boundary from any starting verse across surahs
- **Interface**: Canceling the custom Adhan chooser keeps the previous sound; resetting a font restores its default explanation

## [1.3.5] — 2026-10-16

### Added
- **Prayer estimation labels**: Fajr and Isha times are now labeled as Estimated or Alternative when a high-latitude rule produces them instead of the defining solar event
- **Latitude-substitution banner**: A banner appears when prayer times are calculated at a substituted latitude (High-Latitude & Polar Zones)

### Changed
- **Time zone data**: Time zone offsets migrated from the deprecated `chrono-tz` to `jiff` with current IANA data (2026e), so Morocco's move to +00 on 2026-09-20 and British Columbia's and Alberta's moves to permanent standard time on 2026-11-01 now compute correctly

### Fixed
- **Prayer times on a daylight-saving fall-back day**: They no longer disappear for the whole day when one time falls in the repeated hour; the earlier instant is chosen and all six times remain visible

## [1.3.4] — 2026-09-03

### Added
- **Per-mode location stores**: Manual, City, and Auto now keep their own coordinates instead of sharing one flat field, so switching modes no longer overwrites other modes' locations
- **Tooltips for Quran recitation buttons**: Play, previous/next verse, and choose reciter now show tooltips, with the play button's label updating to match playback state for better accessibility

### Fixed
- **Next-prayer lookup returning past prayers**: It assumed tomorrow's Fajr was always ahead, but at high latitudes a day's Fajr can fall on the previous evening. This caused the lookup to return a past prayer and leave the hero stuck on "It's time for Fajr". It now scans today and tomorrow, returning only genuinely future prayers
- **Iqamah countdown stale after location change**: Recomputed from the live schedule on each tick instead of being coupled to the adhan scan, so it stays accurate when the location is updated

### Changed
- **mawaqit 0.4**: Updated the prayer calculation library from 0.2 to 0.4. The Moonsighting Committee method now uses its updated rules above 60° latitude instead of the old 18-hour day-length thresholds

## [1.3.3] — 2026-08-22

### Added
- **12-hour (AM/PM) time format** — new Time Format setting with Auto, 24-hour, and 12-hour options (Closes #26)

### Fixed
- **"System Default" language not persisting** — selecting System Default in Settings showed as English after restart
- **Location not saving on city search** — changing the city via search or auto-detect was lost on restart

## [1.3.2] — 2026-08-03

### Added
- **Adkar translations** — the Adkar collection now shows native translations in French, Spanish, Turkish, and Indonesian, with the Arabic text and every translation verified against authentic published sources (listed in the README)
- **Font settings** — new Fonts section in Settings with native GTK font pickers for the interface, Arabic content, and Quran text (defaults to Amiri Quran), each with a reset-to-default (Closes #12)

### Fixed
- **Indonesian selection not persisting** — switching the UI to Indonesian was lost on restart; language index↔code mapping is now centralized and covers all six supported languages
- **Invalid adhan file toast** — the "File not usable or unsupported format" toast never appeared; it now shows correctly
- **Mawaqit refresh reliability** — Failed Mawaqit fetches are now retried hourly instead of being abandoned
- **Unavailable prayer times** — When prayer data is missing, the app now clearly displays "Prayer times unavailable — retrying" rather than showing stale times
- **Adhan preview button** — Fixed the settings preview button to accurately reflect live adhan playback status instead of being conflated with recitation state

### Changed
- **Noble Quran playback** — playback now advances on event-driven state changes instead of a 200 ms polling timer
- **Daily Adkar picks prefer favorites** — morning, evening, and night reminders now prioritize favorited Adkar over random selection
- **Adkar favorites migration** — existing favorites are migrated automatically to the new structured collection on startup
- **Location search** — city search no longer requests the timezone field from OpenStreetMap, reducing the data sent

## [1.3.1] — 2026-07-29

### Added
- **Timezone selection dialog** — Replaced manual IANA text entry with a searchable, filterable dialog featuring real-time search, local time preview, UTC offset, and location details.
- **High-latitude rule setting** — High-latitude Fajr/Isha calculation methods (`Auto (Recommended)`, `MiddleOfTheNight`, `SeventhOfTheNight`, `TwilightAngle`, `LocalRelativeEstimation`) are now user-selectable in Settings; the row is only visible above 48.6° latitude.
- **Polar estimation method setting** — Added user-selectable method (`NearestLatitude` or `Reference45`) for when the sun never rises or sets (> 66.5° latitude); the row is only visible in that zone.
- **LRE detection & auto-fallback** — Automatically falls back to `Recommended` and shows a toast (notification) if `LocalRelativeEstimation` is unreachable at the current location.
- **Polar fallback status** — Shows a toast when polar fallbacks become active or are no longer needed.

### Fixed
- **Missed notifications on sleep/clock jumps** — Replaced the 60-second window and name-based dedup with persistent time tracking (`prayer_notified_at`), ensuring notifications fire even if the device wakes after the prayer time has passed.
- **Iqamah notification timing** — Iqamah notifications now respect adhan playback and enforce a 60-second quiet period after the adhan finishes before sounding.
- **Adkar notification overlap** — Morning Adkar is now held until the Fajr adhan completes plus a 60-second settling period.

### Changed
- **Time-based notification deduplication** — Standardized prayer, upcoming, and Iqamah notifications to rely on timestamp comparisons (`last_notified_time < prayer_time`), eliminating suppressed notifications between consecutive days.
- **Modernized reciter selection dialog** — Updated UI layout with a top toolbar `SearchBar` and `Clamp`-wrapped scrolling list.

## [1.3.0] — 2026-07-12

### Added
- High-latitude `LocalRelativeEstimation` rule (48.6°–66.5°) to estimate Isha/Fajr prayer times when their astronomical angles are unreachable
- `NearestLatitude` polar fallback (>66.5°) to find the closest latitude with a valid sunrise/sunset, ensuring all prayers remain calculable

### Fixed
- Blank label in KDE tray settings (Closes #16)

### Changed
- Migrated prayer time library from `salah` to `mawaqit` to support high-latitude and polar zones

## [1.2.2] — 2026-07-07

### Added
- **Surah header updates on shared-page clicks** — header title, type,
  and subtitle now reflect the clicked surah

### Fixed
- **Verse highlighting on pages with multiple surahs** — clicking a verse
  from any surah on a shared page now correctly highlights it. (Closes #15)
- **Prev/next buttons jumping 2 pages on shared surah pages** — page advance uses absolute page
  number instead of surah-relative range. (Closes #14)
- **Recitation play on shared pages** — play function now receives both
  surah and verse explicitly
- **Recitation stop conditions on shared pages** — page/juz boundaries
  correctly computed across surah boundaries
- **Poll handler race condition** — removed fallback that raced with audio
  thread, blocking verse chaining
- **Scroll-to-verse on shared surah-start pages** — now lands at the
  correct verse instead of scrolling to the wrong position
- **Verse click detection on Arabic mushaf** — now correctly detects
  which verse was clicked on pages with multiple surahs
- **Fatiha verse 1 highlight** — bismillah now underlines when selected
- **Translated surah name labels truncating on narrow windows** — labels
  now use ellipsis truncation instead of overflowing the header

### Changed
- **Quran data cached as shared reference** — now shared
  between all callers instead of being cloned
- **Verse display length allocation removed** — removes a temporary
  string allocation on every page build
- **Arabic query detection deduplicated** — extracted to helper

## [1.2.1] — 2026-06-29

### Fixed
- **Tray icon always showing dark on GNOME/XFCE in Flatpak** — replaced
  file-path workaround with standard symbolic themed icon name; so the
  symbolic icon is used correctly on all DEs (KDE, GNOME, XFCE). (Closes #13)
- **Panics across FFI/D-Bus in tray code** — replaced 3 `.expect()` lock-poison
  panics with safe `unwrap_or_else` recovery + log warning

### Changed
- **Tray icon architecture** — removed `get_flatpak_tray_icon_path()` and its
  `$XDG_RUNTIME_DIR/tray-icon/` file-copy logic; `icon_name()` now returns the
  themed name `io.github.sniper1720.khushu-symbolic`, dropping the need for the
  `--filesystem=xdg-run/tray-icon` permission

## [1.2.0] — 2026-06-25

### Added
- **Noble Quran Recitation** — ayah-by-ayah audio playback with
  real-time ayah highlighting. Audio served by VerseByVerse Quran
  with selectable reciters. (Closes #8)

### Fixed
- **Tray icon invisible on KDE dark panel** — symbolic SVGs
  refactored to KDE gold standard; icon now renders correctly on
  both light and dark panels across GNOME and KDE. (Closes #10)
- **Arabic mushaf search scroll** — search results navigate (scroll) to the correct ayah instead of landing at the top of the page
- **Pagination boundary alignment** — ajza' breaks and surah start
  offsets corrected for accurate mushaf-style navigation

### Changed
- **Locale switching rewritten** — unified i18n architecture:
  language change now propagates through a single centralized
  handler, eliminating per-page translation drift across 21 modules

## [1.1.4] — 2026-05-28

### Added
- **Indonesian (id) translation** — full Indonesian translation contributed by WiqbalRar, including UI strings, GTK4/libadwaita context menus, and Quran translation data

### Fixed
- **Custom audio save crash** — removed `ensure_validation_thread` which spawned a background worker that called `spawn_future_local` from a non-main thread, causing a panic. Config save now runs directly in `validate_audio_async` on the main thread
- **Language not persisting after restart** — added `cfg.save()` after `cfg.set_language()` so the selected language is written to disk immediately

## [1.1.3] — 2026-05-26

### Fixed
- **Config data loss on exit** — replaced daemon save-thread race with synchronous atomic write (temp file + rename). Settings changed just before closing the app are now always persisted
- **Autostart portal command** — passed `["khushu", "--background"]` instead of the full `["flatpak", "run", APP_ID, "--background"]`. The portal wraps with `--command=` internally, so the flatpak wrapper was double-wrapped and failed silently
- **Notification toggles reverting on restart** — `sync_ui()` during initialization called `set_active()` on notification toggles, overriding the saved config values. Changed to `set_sensitive()` only during init; `set_active()` enforcement now runs only when Adhan Only Mode is interactively toggled
- **Audio preset reverting on restart** — builtin presets use `"assets/audio/"` paths as GResource lookup keys, but the startup validator checked them as filesystem paths and reset them. Added `!path.starts_with("assets/")` guard

### Changed
- **Config architecture** — removed background save thread and channel. `save()` now writes synchronously. ~1KB JSON write is microseconds — the thread was unnecessary complexity that introduced a data-loss bug

## [1.1.2] — 2026-05-13

### Improved
- **Audio playback engine** — switched from full-file decode to streaming (`sink.append(decoder)`), eliminating blocking on the audio thread
- **Qibla compass performance** — hoisted Pango layout/font outside the draw loop, added CardinalData string + bearing caches, reduced redraw to 20 FPS
- **Timer controller efficiency** — `DailyState` cache, 1-second tick does only countdown math, no redundant recomputation
- **Config persistence** — singleton save channel eliminates per-save thread spawning
- **Language change handler** — extracted 200+ line inline closure into named `handle_lang_change` function
- **Config storage** — removed weak XOR obfuscation, stored as plaintext with `0o600` permissions
- **Codebase quality** — replaced 26 production `unwrap()` calls with descriptive `expect()` messages
- **Hijri date formatting** — deduplicated month names into single `pub const HIJRI_MONTH_NAMES`

### Fixed
- **RefCell re-entrancy panics** — 17 `connect_notify_local` handlers wrapped with `freeze_notify()` RAII guard, preventing recursive borrow panics in GLib property notifications
- **Config TOCTOU race** — removed `sync_quran_state_from_disk()` which re-read config from disk while a concurrent save was in progress; in-memory `AppConfig` is now the single source of truth
- **Thread-unsafe locale setup** — removed `unsafe { std::env::set_var }` calls (undefined behavior) and replaced with safe locale handling
- **Raw FFI bindtextdomain** — replaced unsafe `extern "C"` calls with safe `gettextrs` crate
- **GIO resource access on worker thread** — confined `resources_lookup_data` to main-thread startup only

## [1.1.1] — 2026-04-25

### Added
- Added **Adhan Only Mode** toggle - disables pre-prayer, Iqamah, and Adkar notifications, keeping only Adhan notifications
- Added **Iqamah Alert** toggle - separate control for Iqamah notifications
- Added **new calculation methods** for Muslim communities:
  - France (UOIF): 12°/12° angles
  - Algeria (Ministry of Religious Affairs): 18°/17° angles with +3min Maghrib adjustment
  - KEMENAG (Indonesian Ministry of Religious Affairs): 20°/18° angles

### Fixed
- Fixed Flatpak tray icon visibility by implementing XDG portal icon path support with proper filesystem permissions

### Changed
- Improved tray activation: clicking "Open Khushu" from system tray now directly shows the app window (in foreground) instead of first showing a "ready" notification

## [1.1.0] — 2026-04-22

### Added
- Added the Noble Quran module — a fully offline reader featuring all 114 surahs with Uthmanic Arabic script (Amiri Quran font), parallel translations in five languages, persistent bookmarks, reading-position memory, full-text search with Arabic diacritics normalization, mushaf-style page navigation, and user-adjustable Arabic/translation font sizes and line spacing
- Added ICU-backed localization for city, country and timezone labels
- Added validated custom IANA timezone editing with case-insensitive normalization
- Added Connected Mosque support using Mawaqit public prayer pages as an alternative prayer times source.
- Added a stop Adhan button on the main page for quick access when notifications are missed
- Added Iqamah countdown timer on the prayer times page with per-prayer delay controls in Settings
- Added comprehensive test suite verifying Arabic language support including Amiri font application, RTL direction, and tray label translations

### Improved
- Reorganized Settings page into General, Prayer Setup, and Notifications & Audio sections
- Improved Qibla compass lifecycle handling to prevent excessive resource consumption
- Improved UI update logic for both manual and automatic language changes with better system locale detection

### Fixed
- Fixed Snap tray icon visibility via an [upstream patch to ksni](https://github.com/iovxw/ksni/pull/37) (resolves AppArmor D-Bus blocking)

## [1.0.3] — 2026-03-30

### Fixed
- Fixed Snap autostart and notification icon rendering
- Improved locale detection and fallback logic

## [1.0.2] — 2026-03-24

### Fixed
- Fixed critical autostart bug where GNOME Background Portal would dynamically delete autostart entries
- Fixed Flatpak autostart command to launch silently in the background instead of popping open the main UI
- Fixed translation extraction pipeline for proper nouns (e.g., Muslim, At-Tirmidhi) to prevent unintended fuzzy matching across languages

### Added
- Expanded AppStream metadata coverage with 3 additional screenshots
- Added comprehensive translations for all AppStream screenshot captions across all supported languages

## [1.0.1] — 2026-03-18

### Fixed
- Fixed tray icon translation extraction (Quit and Open Khushu)
- Fixed AppStream metadata translation (descriptions, keywords)
- Improved tray behavior to update labels immediately on language change

## [1.0.0] — 2026-03-04

### Added
- Accurate prayer times with 11 calculation methods (MWL, ISNA, Egypt, Makkah, Karachi, Dubai, Kuwait, Qatar, Singapore, Turkey, Moonsighting Committee)
- Adhan audio playback with volume control and mute toggle
- Pre-prayer notifications with configurable lead time
- Staggered Adkar notifications (morning, evening, post-prayer)
- Hijri calendar with adjustable offset
- Qibla compass direction
- Automatic location detection via GeoClue
- Manual city search
- System tray icon with quick actions
- Background mode with autostart support
- Multi-language: Arabic, English, French, Spanish, Turkish
- Dark, Light, and System theme modes
- Obfuscated coordinate storage for privacy
- Zero telemetry
