Name:           khushu
Version:        1.3.6
Release:        1%{?dist}
Summary:        An all-in-one Muslim app for Linux

License:        GPL-3.0-or-later
URL:            https://github.com/sniper1720/khushu
Source0:        %{url}/archive/refs/tags/v%{version}.tar.gz

BuildRequires:  meson
BuildRequires:  ninja-build
BuildRequires:  gcc
BuildRequires:  cargo
BuildRequires:  rust
BuildRequires:  gtk4-devel
BuildRequires:  libadwaita-devel
BuildRequires:  pkgconf-pkg-config
BuildRequires:  alsa-lib-devel
BuildRequires:  gettext

Requires:       hicolor-icon-theme

%description
Khushu is a modern GNOME application that provides prayer times,
Qibla direction, Adkar, and mosque search. It features a clean,
adaptive UI built with GTK4 and Libadwaita.

%prep
%autosetup

%build
%meson
%meson_build

%install
%meson_install
%find_lang %{name} --all-name

%check
%meson_test

%files -f %{name}.lang
%license LICENSE
%doc README.md
%{_bindir}/%{name}
%{_datadir}/applications/io.github.sniper1720.khushu.desktop
%{_datadir}/dbus-1/services/io.github.sniper1720.khushu.service
%{_datadir}/icons/hicolor/scalable/apps/io.github.sniper1720.khushu.svg
%{_datadir}/icons/hicolor/symbolic/apps/io.github.sniper1720.khushu-symbolic.svg
%{_datadir}/metainfo/io.github.sniper1720.khushu.metainfo.xml
%{_datadir}/%{name}/locale/
%{_datadir}/%{name}/khushu-resources.gresource
%{_datadir}/fonts/truetype/%{name}/
%{_mandir}/man1/khushu.1*

%changelog
* Wed Dec 30 2026 Djalel Oukid <sniper1720@linuxtechmore.com> - 1.3.6-1
- Added next-prayer countdowns to the tray tooltip and menu, plus an optional GNOME panel label
- Updated Connected Mosque to read Mawaqit public prayer pages, with manual and daily refresh, mosque timezone display, preserved locations and timezones when switching sources, and published Iqamah times for Home and tray countdowns
- Added prayer-only Stop Adhan controls on Home and in the tray, with scoped Stop Adhan actions in Settings and notifications
- Added Friday Jumu'ah naming, showing Dhuhr as "Jumua" in the prayer list, countdown, tray, and notifications
- Added bookmark toggles, a "No results" message for Quran search, accurate Juz stop boundaries, and accessible labels across prayer, recitation, Quran, calendar, Adkar, and settings
- Improved location privacy and setup: Auto location is skipped while Connected Mosque is active, outdated searches are cancelled, and Welcome shows validation errors and Flatpak autostart denial clearly
- Improved recitation downloads with file validation, timeouts, atomic cache writes, clear failure counts and errors, and delete confirmation
- Fixed Connected Mosque scheduling across timezones and date boundaries, Iqamah and Adhan alert timing, and font reset descriptions
- Updated packaging and translations: Snap moved to core26, Arch packaging now depends on libgcc instead of gcc-libs, and stock GTK and libadwaita dialogs now follow the app language

* Fri Oct 16 2026 Djalel Oukid <sniper1720@linuxtechmore.com> - 1.3.5-1
- Added "Estimated" and "Alternative" labels to Fajr and Isha times when calculated under high-latitude rules
- Added a latitude-substitution banner when prayer times are calculated at a substituted latitude (High-Latitude & Polar Zones)
- Migrated time zone offsets from the deprecated chrono-tz to jiff with IANA 2026e
- Fixed an issue where prayer times disappeared during the autumn daylight-saving time (DST) transition

* Thu Sep 03 2026 Djalel Oukid <sniper1720@linuxtechmore.com> - 1.3.4-1
- Added per-mode location stores for Manual, City, and Auto
- Added tooltips for Quran recitation controls
- Fixed next-prayer lookup returning past prayers
- Fixed stale iqamah countdown after a location change
- Updated prayer calculation library to mawaqit 0.4

* Sat Aug 22 2026 Djalel Oukid <sniper1720@linuxtechmore.com> - 1.3.3-1
- Added 12-hour (AM/PM) time format option in Settings
- Fixed "System Default" language not persisting after restart
- Fixed location changes not saving on city search

* Mon Aug 03 2026 Djalel Oukid <sniper1720@linuxtechmore.com> - 1.3.2-1
- Added native Adkar translations in French, Spanish, Turkish, and Indonesian, verified against authentic sources
- Added font settings for the interface, Arabic text, and Quran
- Daily Adkar reminders now prioritize favorited Adkar over random selection
- Fixed the Indonesian UI selection not persisting after restart
- Fixed the invalid adhan file toast never showing
* Wed Jul 29 2026 Djalel Oukid <sniper1720@linuxtechmore.com> - 1.3.1-1
- Added a searchable timezone selection dialog with local time preview and UTC offset details
- Added user-selectable high-latitude rules and polar day/night fallbacks
- Added status notifications for high-latitude and polar fallback methods
- Fixed missed prayer notifications after system sleep or system clock adjustments
- Fixed Iqamah and morning Adkar notification timing to prevent overlap with Adhan playback
- Modernized the reciter selection dialog layout
* Sun Jul 12 2026 Djalel Oukid <sniper1720@linuxtechmore.com> - 1.3.0-1
- Added high-latitude prayer time estimation (LocalRelativeEstimation for 48.6°–66.5° and NearestLatitude polar fallback for >66.5°)
- Migrated prayer time library from salah to mawaqit for high-latitude and polar zone support
- Fixed blank label in KDE tray settings
* Tue Jul 07 2026 Djalel Oukid <sniper1720@linuxtechmore.com> - 1.2.2-1
- Fixed verse highlighting, navigation, and recitation on multi-Surah pages
- Surah header now updates when clicking a verse from a different Surah on multi-Surah pages
- Translated Surah name labels now truncate with ellipsis to prevent overflow on narrow windows
- Reduced memory usage by sharing Quran data between callers instead of cloning it
* Mon Jun 29 2026 Djalel Oukid <sniper1720@linuxtechmore.com> - 1.2.1-1
- Fixed tray icon always showing dark on GNOME/XFCE in Flatpak
- Fixed lock-poison panics in tray FFI/D-Bus code
- Removed tray icon file-copy workaround and its associated Flatpak filesystem permission
* Thu Jun 25 2026 Djalel Oukid <sniper1720@linuxtechmore.com> - 1.2.0-1
- Added Noble Quran Recitation with ayah-by-ayah audio playback and reciter selection
- Rewrote locale switching for consistent i18n
- Fixed KDE dark panel tray icon visibility
- Fixed Arabic mushaf search scroll navigation
- Fixed pagination boundary alignment
* Thu May 28 2026 Djalel Oukid <sniper1720@linuxtechmore.com> - 1.1.4-1
- Added Indonesian (id) translation
- Fixed custom audio save crash on non-main thread
- Fixed language not persisting after app restart
* Tue May 26 2026 Djalel Oukid <sniper1720@linuxtechmore.com> - 1.1.3-1
- Fixed config data loss on exit with synchronous atomic write
- Fixed autostart portal command double-wrapping
- Fixed notification toggles reverting on restart (sync_ui init override)
- Fixed audio preset reverting on restart (GResource path validated as file)
* Wed May 13 2026 Djalel Oukid <sniper1720@linuxtechmore.com> - 1.1.2-1
- Improved audio playback engine with streaming decode
- Improved Qibla compass performance with Pango/cardinal/bearing caching
- Improved timer controller with DailyState caching
- Improved config persistence with singleton save channel
- Fixed RefCell re-entrancy panics with freeze_notify guards
- Fixed config TOCTOU race by removing disk re-read
- Fixed thread-unsafe locale setup, FFI bindtextdomain, and GIO thread safety
- Fixed code quality with expect() replacing unwrap() calls

* Sat Apr 25 2026 Djalel Oukid <sniper1720@linuxtechmore.com> - 1.1.1-1
- Added Adhan Only Mode toggle to keep only Adhan alerts
- Added Iqamah Alert toggle to separately control Iqamah notifications
- Added new prayer calculation methods for France (UOIF), Algeria (Ministry of Religious Affairs and Wakfs), and KEMENAG (Indonesia)
- Fixed Flatpak tray icon visibility with XDG portal icon path support
- Improved tray activation: clicking "Open Khushu" from system tray now directly shows the app window

* Fri Apr 10 2026 Djalel Oukid <sniper1720@linuxtechmore.com> - 1.1.0-1
- Added a fully offline Noble Quran module featuring Uthmanic text, translations, mushaf-style navigation, diacritic-aware search, saved reading positions, and adjustable typography.
- Added Connected Mosque support using Mawaqit public prayer pages as an alternative prayer times source.
- Added ICU-backed localization for location and timezone labels.
- Added validated custom IANA timezone editing with cleaner inline feedback.
- Reorganized Settings into clearer General, Prayer Setup, and Alerts sections.
- Fixed Snap tray icon visibility via an upstream patch to ksni (resolves AppArmor D-Bus blocking).

* Mon Mar 30 2026 Djalel Oukid <sniper1720@linuxtechmore.com> - 1.0.3-1
- Fixed Snap autostart and notification icon rendering.
- Improved locale detection and fallback logic.

* Tue Mar 24 2026 Djalel Oukid <sniper1720@linuxtechmore.com> - 1.0.2-1
- Fixed Flatpak autostart failure and missing --background flag.
- Fixed over-translation of proper nouns (e.g., Muslim).
- Added new localized AppStream screenshots.

* Wed Mar 18 2026 Djalel Oukid <sniper1720@linuxtechmore.com> - 1.0.1-1
- Fixed tray icon translation extraction (Quit and Open Khushu).
- Fixed AppStream metadata translation (descriptions, keywords).
- Improved tray behavior to update labels immediately on language change.

* Fri Mar 06 2026 Djalel Oukid <sniper1720@linuxtechmore.com> - 1.0.0-1
- Initial release.
