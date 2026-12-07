cargo = find_program('cargo')

buildtype = get_option('buildtype')
cargo_options = []
target_subdir = 'debug'

# Cargo does not use Meson's C optimization flags. debhelper and Fedora's
# %meson configure with --buildtype=plain and pass their own compiler flags,
# so treat plain as a packaged build; otherwise the binary ships with Cargo's
# dev profile.
if buildtype == 'release' or buildtype == 'plain'
  cargo_options += ['--release']
  target_subdir = 'release'
endif

cargo_options_str = ' '.join(cargo_options)

cargo_inputs = files(
  'main.rs', 'adkar.rs', 'audio.rs', 'autostart.rs', 'background.rs',
  'calendar.rs', 'config.rs', 'home_ui.rs', 'i18n.rs', 'location.rs',
  'mawaqit.rs', 'nav_ui.rs', 'notifications.rs', 'pages.rs', 'platform.rs',
  'qibla.rs', 'qibla_ui.rs', 'quran.rs', 'reciter_ui.rs', 'settings_ui.rs',
  'time.rs', 'timer_controller.rs', 'tz_dialog.rs', 'welcome.rs',
  '../build.rs', '../Cargo.toml', '../Cargo.lock',
)
resource_manifest = files('../data/khushu.gresource.xml')
resource_inputs = resource_manifest + files(
  '../data/adkar/ar.json',
  '../data/adkar/translations/en.json',
  '../data/adkar/translations/fr.json',
  '../data/adkar/translations/es.json',
  '../data/adkar/translations/tr.json',
  '../data/adkar/translations/id.json',
  '../data/audio/Madinah.mp3',
  '../data/audio/Makkah.mp3',
  '../data/icons/hicolor/scalable/apps/io.github.sniper1720.khushu.svg',
  '../data/icons/hicolor/scalable/actions/qibla-symbolic.svg',
  '../data/icons/hicolor/scalable/actions/noble-quran-symbolic.svg',
  '../data/quran/chapters.json',
  '../data/quran/pages_index.json',
  '../data/quran/juzs.json',
  '../data/quran/hizbs.json',
  '../data/quran/manzils.json',
  '../data/quran/sajdas.json',
  '../data/quran/quran_pages_index.json',
  '../data/quran/ar.json',
  '../data/quran/translations/en.json',
  '../data/quran/translations/fr.json',
  '../data/quran/translations/es.json',
  '../data/quran/translations/tr.json',
  '../data/quran/translations/id.json',
)

cargo_build = custom_target('khushu-cargo-build',
  build_by_default: true,
  # Cargo tracks its own inputs; Meson must list them to rebuild the copied binary.
  input: cargo_inputs + resource_inputs,
  output: [meson.project_name()],
  console: true,
  install: true,
  install_dir: bindir,
  command: [
    'sh', '-c',
    'APP_ID=io.github.sniper1720.khushu GETTEXT_PACKAGE=khushu LOCALEDIR=@0@ VERSION=@1@ @2@ build @5@ --manifest-path @3@ && cp @4@/target/@6@/khushu @OUTPUT@'.format(
      localedir,
      meson.project_version(),
      cargo.full_path(),
      meson.project_source_root() + '/Cargo.toml',
      meson.project_source_root(),
      cargo_options_str,
      target_subdir
    )
  ]
)

glib_compile_resources = find_program('glib-compile-resources')
khushu_resources = custom_target('khushu-resources',
  input: resource_inputs,
  output: 'khushu-resources.gresource',
  command: [
    glib_compile_resources,
    '--target=@OUTPUT@',
    '--sourcedir=' + meson.current_source_dir() + '/../data',
    resource_manifest
  ],
  install: true,
  install_dir: join_paths(datadir, 'khushu')
)
