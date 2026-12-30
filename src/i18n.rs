use gettextrs::{LocaleCategory, bind_textdomain_codeset, bindtextdomain, setlocale};
use std::collections::HashMap;
use std::fs;
use std::path::Path;
use std::sync::{Arc, OnceLock, RwLock};

const MAX_CATALOG_BYTES: u64 = 4 * 1024 * 1024;

#[derive(Default)]
struct TranslationCatalog {
    khushu: HashMap<String, String>,
    libadwaita: HashMap<String, String>,
    gtk40: HashMap<String, String>,
}

static TRANSLATION_CATALOG: OnceLock<RwLock<Arc<TranslationCatalog>>> = OnceLock::new();
static STARTUP_LANGUAGE: OnceLock<String> = OnceLock::new();

/// Sets the C locale for GTK and libadwaita once, before threads or GTK start.
pub fn init_startup_locale(language: &str) {
    let resolved = resolved_locale(language);
    if language != "auto" && !language.is_empty() {
        // SAFETY: main calls this once before the Tokio runtime, audio, notification, or GTK threads exist.
        unsafe { std::env::set_var("LANGUAGE", language) };
    }
    // SAFETY: single-threaded startup, and gtk::disable_setlocale keeps GTK from replacing the C locale later.
    unsafe {
        setlocale(LocaleCategory::LcAll, "");
    }
    STARTUP_LANGUAGE.get_or_init(|| resolved);
}

/// Binds the C gettext domains after libadwaita init, before the application runtime starts.
pub fn bind_startup_domains() {
    let language = STARTUP_LANGUAGE.get().map(String::as_str).unwrap_or("en");
    bind_domains(language);
}

fn bind_domains(language: &str) {
    let locale_dir = get_locale_dir();
    let pkg = option_env!("GETTEXT_PACKAGE").unwrap_or("khushu");
    let _ = bindtextdomain(pkg, &locale_dir);
    let _ = bind_textdomain_codeset(pkg, "UTF-8");
    bind_library_domains(&locale_dir, language);
}

pub fn get_locale_dir() -> String {
    if let Some(dir) = option_env!("LOCALEDIR")
        && std::path::Path::new(dir).exists()
    {
        return dir.to_string();
    }

    if std::path::Path::new("/app/share/locale").exists() {
        return "/app/share/locale".to_string();
    }

    if let Ok(snap) = std::env::var("SNAP") {
        let app_locale = format!("{}/usr/share/khushu/locale", snap);
        if std::path::Path::new(&app_locale).exists() {
            return app_locale;
        }
        return format!("{}/usr/share/locale", snap);
    }

    if std::path::Path::new("po").exists() {
        return "po".to_string();
    }

    "./po".to_string()
}

fn locale_candidates(language: &str) -> Vec<String> {
    let normalized = language
        .split(':')
        .next()
        .unwrap_or_default()
        .split('@')
        .next()
        .unwrap_or_default()
        .split('.')
        .next()
        .unwrap_or_default()
        .trim()
        .to_string();

    if normalized.is_empty() {
        return vec!["en".to_string()];
    }

    let mut candidates = vec![normalized.clone()];
    if normalized.contains('_') {
        candidates.push(normalized.replace('_', "-"));
    } else if normalized.contains('-') {
        candidates.push(normalized.replace('-', "_"));
    }
    if let Some(base) = normalized.split(['-', '_']).next()
        && !candidates.contains(&base.to_string())
    {
        candidates.push(base.to_string());
    }
    candidates
}

fn domain_catalog_exists(locale_dir: &str, language: &str, domain: &str) -> bool {
    catalog_path(locale_dir, language, domain).is_some()
}

fn library_locale_dir_for_domain(domain: &str, language: &str, locale_dir: &str) -> String {
    let bundled = ["gtk40", "libadwaita"];
    if bundled.contains(&domain) {
        let our_dir = std::path::Path::new(locale_dir)
            .parent()
            .map(|path| path.join("khushu/locale").to_string_lossy().to_string())
            .unwrap_or_else(|| locale_dir.to_string());
        if domain_catalog_exists(&our_dir, language, domain) {
            return our_dir;
        }
    }

    let mut candidates = vec![
        "/usr/share/locale".to_string(),
        "/usr/share/locale-langpack".to_string(),
    ];

    if let Ok(snap) = std::env::var("SNAP") {
        candidates.push(format!("{}/usr/share/locale", snap));
    }
    candidates.push(locale_dir.to_string());

    candidates
        .into_iter()
        .find(|candidate| domain_catalog_exists(candidate, language, domain))
        .unwrap_or_else(|| locale_dir.to_string())
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum MoEndian {
    Little,
    Big,
}

const MO_MAGIC_LITTLE: [u8; 4] = 0x950412de_u32.to_le_bytes();
const MO_MAGIC_BIG: [u8; 4] = 0x950412de_u32.to_be_bytes();

fn translation_catalog_lock() -> &'static RwLock<Arc<TranslationCatalog>> {
    TRANSLATION_CATALOG.get_or_init(|| RwLock::new(Arc::new(TranslationCatalog::default())))
}

fn current_translation_catalog() -> Arc<TranslationCatalog> {
    translation_catalog_lock()
        .read()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .clone()
}

fn catalog_path(locale_dir: &str, language: &str, domain: &str) -> Option<String> {
    for candidate in locale_candidates(language) {
        if candidate.is_empty()
            || !candidate.chars().all(|character| {
                character.is_ascii_alphanumeric() || matches!(character, '_' | '-')
            })
        {
            continue;
        }
        let path = format!("{locale_dir}/{candidate}/LC_MESSAGES/{domain}.mo");
        if Path::new(&path).is_file() {
            return Some(path);
        }
    }
    None
}

fn load_domain_catalog(domain: &str, language: &str, locale_dir: &str) -> HashMap<String, String> {
    let domain_dir = if domain == "khushu" {
        locale_dir.to_string()
    } else {
        library_locale_dir_for_domain(domain, language, locale_dir)
    };
    let Some(path) = catalog_path(&domain_dir, language, domain) else {
        return HashMap::new();
    };
    match fs::metadata(&path) {
        Ok(metadata) if metadata.is_file() && metadata.len() <= MAX_CATALOG_BYTES => {}
        _ => {
            log::warn!("Skipping invalid translation catalog: {path}");
            return HashMap::new();
        }
    }
    match fs::read(&path) {
        Ok(bytes) => parse_mo_catalog(&bytes),
        Err(error) => {
            log::warn!("Failed to read translation catalog {path}: {error}");
            HashMap::new()
        }
    }
}

fn load_translation_catalog(language: &str) -> TranslationCatalog {
    let locale_dir = get_locale_dir();
    TranslationCatalog {
        khushu: load_domain_catalog("khushu", language, &locale_dir),
        libadwaita: load_domain_catalog("libadwaita", language, &locale_dir),
        gtk40: load_domain_catalog("gtk40", language, &locale_dir),
    }
}

fn parse_mo_catalog(bytes: &[u8]) -> HashMap<String, String> {
    try_parse_mo_catalog(bytes).unwrap_or_default()
}

fn try_parse_mo_catalog(bytes: &[u8]) -> Option<HashMap<String, String>> {
    if bytes.len() < 28 {
        return None;
    }
    let endian = match &bytes[..4] {
        magic if magic == MO_MAGIC_LITTLE => MoEndian::Little,
        magic if magic == MO_MAGIC_BIG => MoEndian::Big,
        _ => return None,
    };
    let string_count = usize::try_from(read_mo_u32(bytes, 8, endian)?).ok()?;
    let original_table_offset = usize::try_from(read_mo_u32(bytes, 12, endian)?).ok()?;
    let translation_table_offset = usize::try_from(read_mo_u32(bytes, 16, endian)?).ok()?;
    let table_bytes = string_count.checked_mul(8)?;
    let original_table =
        bytes.get(original_table_offset..original_table_offset.checked_add(table_bytes)?)?;
    let translation_table =
        bytes.get(translation_table_offset..translation_table_offset.checked_add(table_bytes)?)?;

    let mut catalog = HashMap::new();
    for index in 0..string_count {
        let original = mo_table_string(bytes, original_table, index, endian)?;
        let translation = mo_table_string(bytes, translation_table, index, endian)?;
        // Plain tr() has no context or plural support, so skip those entries.
        if original.is_empty()
            || original.contains('\u{4}')
            || original.contains('\0')
            || translation.is_empty()
            || translation.contains('\0')
            || translation == original
        {
            continue;
        }
        catalog.insert(original.to_string(), translation.to_string());
    }
    Some(catalog)
}

fn read_mo_u32(bytes: &[u8], offset: usize, endian: MoEndian) -> Option<u32> {
    let end = offset.checked_add(4)?;
    let raw: [u8; 4] = bytes.get(offset..end)?.try_into().ok()?;
    Some(match endian {
        MoEndian::Little => u32::from_le_bytes(raw),
        MoEndian::Big => u32::from_be_bytes(raw),
    })
}

fn mo_table_string<'a>(
    bytes: &'a [u8],
    table: &[u8],
    index: usize,
    endian: MoEndian,
) -> Option<&'a str> {
    let entry_offset = index.checked_mul(8)?;
    let length = usize::try_from(read_mo_u32(table, entry_offset, endian)?).ok()?;
    let offset = usize::try_from(read_mo_u32(table, entry_offset + 4, endian)?).ok()?;
    let end = offset.checked_add(length)?;
    std::str::from_utf8(bytes.get(offset..end)?).ok()
}

fn bind_library_domains(locale_dir: &str, language: &str) {
    let gtk_dir = library_locale_dir_for_domain("gtk40", language, locale_dir);
    let _ = bindtextdomain("gtk40", &gtk_dir);
    let _ = bind_textdomain_codeset("gtk40", "UTF-8");

    let adw_dir = library_locale_dir_for_domain("libadwaita", language, locale_dir);
    let _ = bindtextdomain("libadwaita", &adw_dir);
    let _ = bind_textdomain_codeset("libadwaita", "UTF-8");
}

fn parse_preferred_locale(value: &str) -> Option<String> {
    value
        .split(':')
        .find(|item| !item.is_empty() && *item != "C" && *item != "POSIX")
        .map(|preferred_locale| {
            preferred_locale
                .split('.')
                .next()
                .unwrap_or("en")
                .to_string()
        })
}

pub fn detect_system_locale() -> String {
    for variable in ["LANGUAGE", "LC_ALL", "LANG"] {
        if let Ok(variable_value) = std::env::var(variable)
            && let Some(locale) = parse_preferred_locale(&variable_value)
        {
            return locale;
        }
    }
    "en".to_string()
}

pub(crate) const SUPPORTED_LANGUAGES: [&str; 6] = ["ar", "en", "fr", "es", "tr", "id"];

/// Resolves a stored locale value to its plain language+region form: `"auto"`/empty
/// falls back to the detected system locale, and POSIX charset (`.UTF-8`), Unicode
/// modifier (`@latin`), and `":…"` path suffixes are stripped. Region and underscores
/// are preserved on purpose; ICU region-aware lookups (country/timezone names) rely on them.
pub fn resolved_locale(language: &str) -> String {
    let raw_locale = if language == "auto" || language.is_empty() {
        detect_system_locale()
    } else {
        language.to_string()
    };

    raw_locale
        .trim()
        .split(':')
        .next()
        .unwrap_or_default()
        .split('@')
        .next()
        .unwrap_or_default()
        .split('.')
        .next()
        .unwrap_or_default()
        .to_string()
}

pub fn supported_language_code(language: &str) -> String {
    let resolved = resolved_locale(language);

    // ICU4X only accepts '-', not '_', as the subtag separator.
    let normalized = resolved.replace('_', "-");

    let base = icu_locale::LanguageIdentifier::try_from_str(&normalized)
        .map(|langid| langid.language.as_str().to_string())
        .unwrap_or_else(|_| normalized.split('-').next().unwrap_or_default().to_string());

    if SUPPORTED_LANGUAGES.contains(&base.as_str()) {
        base
    } else {
        "en".to_string()
    }
}

/// Index 0 is the "System Default" row, mapped to "auto".
pub fn language_code_from_index(index: u32) -> &'static str {
    match index {
        1 => "en",
        2 => "ar",
        3 => "fr",
        4 => "es",
        5 => "tr",
        6 => "id",
        _ => "auto",
    }
}

/// Index 0 is the "System Default" row; codes start at 1.
pub fn language_index_from_code(code: &str) -> u32 {
    match code {
        "en" => 1,
        "ar" => 2,
        "fr" => 3,
        "es" => 4,
        "tr" => 5,
        "id" => 6,
        _ => 0,
    }
}

pub fn icu_locale_key(language: &str) -> String {
    let normalized = resolved_locale(language).replace('_', "-");

    normalized
        .parse::<icu_locale::Locale>()
        .map(|locale| locale.to_string())
        .or_else(|_| {
            normalized
                .split('-')
                .next()
                .unwrap_or("en")
                .parse::<icu_locale::Locale>()
                .map(|locale| locale.to_string())
        })
        .unwrap_or_else(|_| "en".to_string())
}

pub fn is_rtl(language: &str) -> bool {
    supported_language_code(language) == "ar"
}

pub fn is_arabic(language: &str) -> bool {
    supported_language_code(language) == "ar"
}

pub fn update_locale(language: &str) {
    let loaded_catalog = load_translation_catalog(&resolved_locale(language));
    let mut catalog_guard = translation_catalog_lock()
        .write()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    *catalog_guard = Arc::new(loaded_catalog);
    drop(catalog_guard);
    crate::background::update_tray_labels();
}

pub fn tr(key: &str) -> String {
    let catalog = current_translation_catalog();
    if let Some(translated) = catalog.khushu.get(key) {
        return translated.clone();
    }
    if key == "translator-credits" {
        return "Djalel Oukid".to_string();
    }
    if let Some(translated) = catalog.libadwaita.get(key) {
        return translated.clone();
    }
    if let Some(translated) = catalog.gtk40.get(key) {
        return translated.clone();
    }
    key.to_string()
}

/// Fill `{}` placeholders in a translated string from left to right.
pub(crate) fn tr_with_args(key: &str, args: &[&str]) -> String {
    let mut text = tr(key);
    for arg in args {
        text = text.replacen("{}", arg, 1);
    }
    text
}

#[cfg(test)]
mod tests {
    use super::*;

    fn build_mo(entries: &[(&str, &str)], endian: MoEndian) -> Vec<u8> {
        let string_count = entries.len() as u32;
        let original_table_offset = 28_u32;
        let translation_table_offset = original_table_offset + string_count * 8;
        let strings_offset = translation_table_offset + string_count * 8;
        let mut strings = Vec::new();
        let mut original_table = Vec::new();
        let mut translation_table = Vec::new();
        for (original, translation) in entries {
            let original_offset = strings_offset + strings.len() as u32;
            strings.extend_from_slice(original.as_bytes());
            let translation_offset = strings_offset + strings.len() as u32;
            strings.extend_from_slice(translation.as_bytes());
            match endian {
                MoEndian::Little => {
                    original_table.extend_from_slice(&(original.len() as u32).to_le_bytes());
                    original_table.extend_from_slice(&original_offset.to_le_bytes());
                    translation_table.extend_from_slice(&(translation.len() as u32).to_le_bytes());
                    translation_table.extend_from_slice(&translation_offset.to_le_bytes());
                }
                MoEndian::Big => {
                    original_table.extend_from_slice(&(original.len() as u32).to_be_bytes());
                    original_table.extend_from_slice(&original_offset.to_be_bytes());
                    translation_table.extend_from_slice(&(translation.len() as u32).to_be_bytes());
                    translation_table.extend_from_slice(&translation_offset.to_be_bytes());
                }
            }
        }
        let mut bytes = Vec::new();
        let push_u32 = |bytes: &mut Vec<u8>, encoded_value: u32| match endian {
            MoEndian::Little => bytes.extend_from_slice(&encoded_value.to_le_bytes()),
            MoEndian::Big => bytes.extend_from_slice(&encoded_value.to_be_bytes()),
        };
        push_u32(&mut bytes, 0x950412de);
        push_u32(&mut bytes, 0);
        push_u32(&mut bytes, string_count);
        push_u32(&mut bytes, original_table_offset);
        push_u32(&mut bytes, translation_table_offset);
        push_u32(&mut bytes, 0);
        push_u32(&mut bytes, 0);
        bytes.extend_from_slice(&original_table);
        bytes.extend_from_slice(&translation_table);
        bytes.extend_from_slice(&strings);
        bytes
    }

    #[test]
    fn real_catalogs_translate_the_welcome_string() {
        let locale_dir = get_locale_dir();
        assert!(
            Path::new(&locale_dir).exists(),
            "MO files must exist at {locale_dir}: build with `cargo build` first"
        );

        let fr = load_translation_catalog("fr");
        let ar = load_translation_catalog("ar");
        let fr_welcome = fr
            .khushu
            .get("Welcome to Khushu")
            .expect("French catalog entry");
        let ar_welcome = ar
            .khushu
            .get("Welcome to Khushu")
            .expect("Arabic catalog entry");

        assert_ne!(fr_welcome, "Welcome to Khushu");
        assert_ne!(ar_welcome, "Welcome to Khushu");
        assert_ne!(fr_welcome, ar_welcome);
    }

    #[test]
    fn mo_catalog_parser_reads_valid_entries_in_both_byte_orders() {
        let entries = [
            ("", "Project-Id-Version: Khushu\\n"),
            ("Hello", "Bonjour"),
            ("Same", "Same"),
            ("Empty", ""),
            ("context\u{4}Hello", "Contexte"),
            ("plural\0id", "Pluriel"),
        ];
        for endian in [MoEndian::Little, MoEndian::Big] {
            let parsed = parse_mo_catalog(&build_mo(&entries, endian));
            assert_eq!(parsed.len(), 1);
            assert_eq!(parsed.get("Hello").map(String::as_str), Some("Bonjour"));
        }
    }

    #[test]
    fn mo_catalog_parser_rejects_malformed_files_without_panicking() {
        assert!(parse_mo_catalog(&[]).is_empty());
        assert!(parse_mo_catalog(b"not a mo file").is_empty());

        let valid_mo = build_mo(&[("Hello", "Bonjour")], MoEndian::Little);
        let mut truncated_mo = valid_mo.clone();
        truncated_mo.truncate(valid_mo.len() - 1);
        assert!(parse_mo_catalog(&truncated_mo).is_empty());

        let mut bad_table_offset_mo = valid_mo.clone();
        bad_table_offset_mo[16..20].copy_from_slice(&u32::MAX.to_le_bytes());
        assert!(parse_mo_catalog(&bad_table_offset_mo).is_empty());

        let mut huge_count_mo = valid_mo;
        huge_count_mo[8..12].copy_from_slice(&u32::MAX.to_le_bytes());
        assert!(parse_mo_catalog(&huge_count_mo).is_empty());
    }

    #[test]
    fn test_supported_language_code_normalizes_locale_values() {
        assert_eq!(supported_language_code("ar_SA.UTF-8"), "ar");
        assert_eq!(supported_language_code("en_US"), "en");
        assert_eq!(supported_language_code("fr_FR@latin"), "fr");
        assert_eq!(supported_language_code("tr_TR:UTF-8"), "tr");
        assert_eq!(supported_language_code("id"), "id");
        assert_eq!(supported_language_code("es"), "es");
        assert_eq!(supported_language_code("de"), "en");
        assert_eq!(supported_language_code(""), supported_language_code("auto"));
        assert_eq!(supported_language_code("C"), "en");

        let auto = supported_language_code("auto");
        assert!(
            ["ar", "en", "fr", "es", "tr", "id"].contains(&auto.as_str()),
            "auto must resolve to a supported code, got: {auto}"
        );
    }

    #[test]
    fn preferred_locale_uses_first_non_c_entry() {
        assert_eq!(
            parse_preferred_locale("fr_FR.UTF-8:en_US"),
            Some("fr_FR".to_string())
        );
        assert_eq!(
            parse_preferred_locale("C:POSIX:ar_SA.UTF-8"),
            Some("ar_SA".to_string())
        );
        assert_eq!(parse_preferred_locale("C"), None);
        assert_eq!(parse_preferred_locale(""), None);
    }

    #[test]
    fn catalog_path_rejects_path_components() {
        let root = std::env::temp_dir().join(format!("khushu-catalog-path-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        for relative in [
            "fr/LC_MESSAGES",
            "fr/evil/LC_MESSAGES",
            "fr evil/LC_MESSAGES",
        ] {
            let directory = root.join(relative);
            fs::create_dir_all(&directory).expect("catalog test directory");
            fs::write(directory.join("khushu.mo"), b"").expect("catalog test file");
        }
        let locale_dir = root.to_str().expect("temp path is UTF-8");

        assert!(catalog_path(locale_dir, "fr", "khushu").is_some());
        assert!(catalog_path(locale_dir, "fr/evil", "khushu").is_none());
        assert!(catalog_path(locale_dir, "fr evil", "khushu").is_none());

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn test_resolved_locale_strips_suffixes_but_keeps_region() {
        assert_eq!(resolved_locale("en_US.UTF-8"), "en_US");
        assert_eq!(resolved_locale("fr_FR@latin"), "fr_FR");
        assert_eq!(resolved_locale("ar_SA"), "ar_SA");
        assert_eq!(resolved_locale("  tr_TR:UTF-8 "), "tr_TR");
        assert_eq!(resolved_locale("en"), "en");

        assert_eq!(resolved_locale("auto"), detect_system_locale());
        assert_eq!(resolved_locale(""), detect_system_locale());
    }

    #[test]
    fn test_icu_locale_key_is_region_aware() {
        assert_eq!(icu_locale_key("ar_SA"), "ar-SA");
        assert_eq!(icu_locale_key("en_US.UTF-8"), "en-US");
        assert_eq!(icu_locale_key("fr_FR@latin"), "fr-FR");
        assert_eq!(icu_locale_key("fr"), "fr");
        assert_eq!(icu_locale_key("123_invalid"), "en");
    }

    #[test]
    fn test_is_rtl_only_for_arabic() {
        assert!(is_rtl("ar"));
        assert!(is_rtl("ar_SA.UTF-8"));
        assert!(!is_rtl("en"));
        assert!(!is_rtl("en_US"));
        assert!(!is_rtl("fr"));
        assert!(!is_rtl("de"));
    }

    #[test]
    fn test_is_arabic_normalizes_before_comparing() {
        assert!(is_arabic("ar"));
        assert!(is_arabic("ar_SA.UTF-8"));
        assert!(is_arabic("ar-DZ"));
        assert!(!is_arabic("en"));
        assert!(!is_arabic("en_US"));
        assert!(!is_arabic("fr_FR.UTF-8@latin"));
        assert!(!is_arabic("tr"));
    }

    #[test]
    fn test_language_index_mapping_round_trips() {
        let codes = [
            ("en", 1),
            ("ar", 2),
            ("fr", 3),
            ("es", 4),
            ("tr", 5),
            ("id", 6),
        ];
        for (code, index) in codes {
            assert_eq!(language_index_from_code(code), index);
            assert_eq!(language_code_from_index(index), code);
        }
    }

    #[test]
    fn test_language_index_mapping_falls_back_to_default() {
        assert_eq!(language_index_from_code("auto"), 0);
        assert_eq!(language_index_from_code("xx"), 0);
        assert_eq!(language_code_from_index(0), "auto");
        assert_eq!(language_code_from_index(99), "auto");
    }
}
