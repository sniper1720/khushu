use chrono::Datelike;
use reqwest::Client;
use serde_json::Value;
use std::fmt;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicUsize, Ordering};

use crate::config::MawaqitCache;
use crate::i18n::tr;
use crate::mawaqit_decoder::DecodeError;

static HTTP_CLIENT: OnceLock<Client> = OnceLock::new();
const MAWAQIT_HOST: &str = "mawaqit.net";
const MAX_HTML_BYTES: usize = 4 * 1024 * 1024;
/// Total scan budget across `confData` candidates so repeated unclosed objects cannot go quadratic.
const MAX_CONFDATA_SCAN_BYTES: usize = MAX_HTML_BYTES;

/// Manual Connected Mosque fetches in flight; the daily refresh skips while one runs
/// and drops its result if a manual fetch or cache update wins first.
static MANUAL_FETCHES_IN_FLIGHT: AtomicUsize = AtomicUsize::new(0);

pub struct ManualFetchGuard;

impl ManualFetchGuard {
    pub fn begin() -> Self {
        MANUAL_FETCHES_IN_FLIGHT.fetch_add(1, Ordering::Relaxed);
        Self
    }
}

impl Drop for ManualFetchGuard {
    fn drop(&mut self) {
        MANUAL_FETCHES_IN_FLIGHT.fetch_sub(1, Ordering::Relaxed);
    }
}

pub fn manual_fetch_in_flight() -> bool {
    MANUAL_FETCHES_IN_FLIGHT.load(Ordering::Relaxed) > 0
}

/// Mosque pages and their canonical links stay on the apex host over default HTTPS;
/// assets on other subdomains are not fetched by the reader.
fn is_allowed_mawaqit_url(url: &reqwest::Url) -> bool {
    url.scheme() == "https"
        && url.host_str() == Some(MAWAQIT_HOST)
        && url.port_or_known_default() == Some(443)
        && url.username().is_empty()
        && url.password().is_none()
}

fn client() -> &'static Client {
    HTTP_CLIENT.get_or_init(|| {
        Client::builder()
            .user_agent(crate::USER_AGENT)
            .timeout(std::time::Duration::from_secs(15))
            // Keep redirects within the Mawaqit allowlist over HTTPS, capped at reqwest's default ten.
            .redirect(reqwest::redirect::Policy::custom(|attempt| {
                let allowed =
                    attempt.previous().len() < 10 && is_allowed_mawaqit_url(attempt.url());
                if allowed {
                    attempt.follow()
                } else {
                    attempt.error("Mawaqit redirect blocked")
                }
            }))
            .build()
            .expect("Failed to create HTTP client")
    })
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum FetchError {
    RequestFailed(String),
    HttpStatus(u16),
    ResponseTooLarge(usize),
    ResponseReadFailed(String),
    ResponseNotUtf8,
}

impl FetchError {
    fn with_url(self, url: &str) -> MawaqitFetchError {
        match self {
            Self::RequestFailed(detail) => MawaqitFetchError::RequestFailed {
                url: url.to_string(),
                detail,
            },
            Self::HttpStatus(status) => MawaqitFetchError::HttpStatus {
                url: url.to_string(),
                status,
            },
            Self::ResponseTooLarge(limit) => MawaqitFetchError::ResponseTooLarge {
                url: url.to_string(),
                limit,
            },
            Self::ResponseReadFailed(detail) => MawaqitFetchError::ResponseReadFailed {
                url: url.to_string(),
                detail,
            },
            Self::ResponseNotUtf8 => MawaqitFetchError::ResponseNotUtf8 {
                url: url.to_string(),
            },
        }
    }
}

async fn fetch_html(url: &str) -> Result<String, FetchError> {
    let mut response = client()
        .get(url)
        .send()
        .await
        .map_err(|error| FetchError::RequestFailed(error.to_string()))?;
    let status = response.status();
    if !status.is_success() {
        return Err(FetchError::HttpStatus(status.as_u16()));
    }
    if response
        .content_length()
        .is_some_and(|length| length > MAX_HTML_BYTES as u64)
    {
        return Err(FetchError::ResponseTooLarge(MAX_HTML_BYTES));
    }
    let mut body = Vec::new();
    while let Some(chunk) = response
        .chunk()
        .await
        .map_err(|error| FetchError::ResponseReadFailed(error.to_string()))?
    {
        if body.len() + chunk.len() > MAX_HTML_BYTES {
            return Err(FetchError::ResponseTooLarge(MAX_HTML_BYTES));
        }
        body.extend_from_slice(&chunk);
    }
    String::from_utf8(body).map_err(|_| FetchError::ResponseNotUtf8)
}

fn normalize_mawaqit_url(raw_url: &str) -> Result<String, String> {
    let trimmed = raw_url.trim();
    if trimmed.is_empty() {
        return Err("Invalid Mawaqit URL".to_string());
    }
    let with_scheme = if trimmed.starts_with("http://") || trimmed.starts_with("https://") {
        trimmed.to_string()
    } else {
        format!("https://{}", trimmed)
    };
    let mut url =
        reqwest::Url::parse(&with_scheme).map_err(|_| "Invalid Mawaqit URL".to_string())?;
    if url.scheme() == "http" {
        url.set_scheme("https")
            .map_err(|_| "Invalid Mawaqit URL".to_string())?;
    }
    if url.host_str() == Some("www.mawaqit.net") {
        url.set_host(Some(MAWAQIT_HOST))
            .map_err(|_| "Invalid Mawaqit URL".to_string())?;
    }
    if !is_allowed_mawaqit_url(&url) {
        return Err("Invalid Mawaqit URL".to_string());
    }
    url.set_fragment(None);
    url.set_query(None);
    Ok(url.to_string())
}

/// Normalizes the mosque page's canonical link to the HTTPS Mawaqit allowlist;
/// numeric share pages use it to name the slug page to fetch instead.
fn canonical_mawaqit_url(html: &str) -> Option<String> {
    let mut offset = 0;
    while let Some(position) = html[offset..].find("<link") {
        let start = offset + position;
        let end = html[start..].find('>').map(|end| start + end)?;
        let tag = &html[start..=end];
        if (tag.contains("rel=\"canonical\"") || tag.contains("rel='canonical'"))
            && let Some(href) = attribute_value(tag, "href")
            && let Ok(url) = normalize_mawaqit_url(&href)
        {
            return Some(url);
        }
        offset = end + 1;
    }
    None
}

fn attribute_value(tag: &str, attribute_name: &str) -> Option<String> {
    let double_prefix = format!("{attribute_name}=\"");
    if let Some(start) = tag.find(&double_prefix) {
        let value_start = start + double_prefix.len();
        let value_end = tag[value_start..].find('"')?;
        return Some(tag[value_start..value_start + value_end].to_string());
    }
    let single_prefix = format!("{attribute_name}='");
    if let Some(start) = tag.find(&single_prefix) {
        let value_start = start + single_prefix.len();
        let value_end = tag[value_start..].find('\'')?;
        return Some(tag[value_start..value_start + value_end].to_string());
    }
    None
}

/// `/id/<number>` URLs 404 without a language prefix, so fetch them as `/en/id/<number>`
/// while the cache keeps the saved URL.
fn numeric_page_url(saved_url: &str) -> String {
    let Ok(url) = reqwest::Url::parse(saved_url) else {
        return saved_url.to_string();
    };
    let segments: Vec<&str> = url
        .path_segments()
        .map(|segments| segments.filter(|segment| !segment.is_empty()).collect())
        .unwrap_or_default();
    let is_numeric_url_without_language = segments.first() == Some(&"id")
        && segments
            .get(1)
            .is_some_and(|segment| segment.chars().all(|character| character.is_ascii_digit()));
    if !is_numeric_url_without_language {
        return saved_url.to_string();
    }
    let mut with_language = url;
    let path = with_language.path().trim_start_matches('/');
    with_language.set_path(&format!("/en/{path}"));
    with_language.to_string()
}

/// Finds every `confData = {` assignment and returns the opening-brace offset.
fn confdata_object_starts(html: &str) -> Vec<usize> {
    let mut starts = Vec::new();
    let mut offset = 0;
    while let Some(position) = html[offset..].find("confData") {
        let identifier_end = offset + position + "confData".len();
        let after_name = &html[identifier_end..];
        let whitespace = after_name.len() - after_name.trim_start().len();
        let equals = identifier_end + whitespace;
        if html.as_bytes().get(equals) == Some(&b'=') {
            let after_equals = &html[equals + 1..];
            let whitespace = after_equals.len() - after_equals.trim_start().len();
            let brace = equals + 1 + whitespace;
            if html.as_bytes().get(brace) == Some(&b'{') {
                starts.push(brace);
            }
        }
        offset = identifier_end;
    }
    starts
}

/// Extracts a `confData` JSON object at `start` within `scan_budget` bytes.
/// Returns the parsed object when it has the expected keys, plus bytes consumed.
fn extract_braced_json_at(html: &str, start: usize, scan_budget: usize) -> (Option<Value>, usize) {
    let bytes = html.as_bytes();
    let scan_end = start.saturating_add(scan_budget).min(bytes.len());
    let mut depth = 0i32;
    let mut in_str = false;
    let mut escape = false;
    for end in start..scan_end {
        let current = bytes[end] as char;
        if in_str {
            if escape {
                escape = false;
            } else if current == '\\' {
                escape = true;
            } else if current == '"' {
                in_str = false;
            }
            continue;
        }
        match current {
            '"' => in_str = true,
            '{' => depth += 1,
            '}' => {
                depth -= 1;
                if depth == 0 {
                    let scanned = end - start + 1;
                    let snippet = &html[start..=end];
                    let json = serde_json::from_str::<Value>(snippet).ok().filter(|json| {
                        json.get("times").is_some()
                            && json.get("shuruq").is_some()
                            && json.get("calendar").is_some()
                    });
                    return (json, scanned);
                }
            }
            _ => {}
        }
    }
    (None, scan_end.saturating_sub(start))
}

fn parse_cache_from_value(
    url: &str,
    json: &Value,
    fetched_at: jiff::Timestamp,
) -> Result<MawaqitCache, String> {
    let raw_times = json
        .get("times")
        .and_then(Value::as_array)
        .ok_or_else(|| "Mawaqit fetch failed".to_string())?;
    if raw_times.len() != 5 {
        return Err("Mawaqit fetch failed".to_string());
    }
    for time in raw_times {
        let clock = time
            .as_str()
            .ok_or_else(|| "Mawaqit fetch failed".to_string())?;
        if crate::mawaqit_decoder::parse_clock_minutes(clock).is_none() {
            return Err("Mawaqit fetch failed".to_string());
        }
    }
    json.get("shuruq")
        .and_then(Value::as_str)
        .filter(|clock| crate::mawaqit_decoder::parse_clock_minutes(clock).is_some())
        .ok_or_else(|| "Mawaqit fetch failed".to_string())?;
    let timezone = json
        .get("timezone")
        .and_then(Value::as_str)
        .filter(|zone| zone.len() <= 128 && !zone.chars().any(char::is_control))
        .map(str::to_string);
    let mosque_name = json
        .get("name")
        .and_then(Value::as_str)
        .or_else(|| json.get("label").and_then(Value::as_str))
        .map(crate::mawaqit_decoder::clean_mosque_name)
        .filter(|mosque_name| !mosque_name.is_empty());
    let latitude = json
        .get("latitude")
        .and_then(Value::as_f64)
        .or_else(|| json.get("lat").and_then(Value::as_f64))
        .filter(|latitude| latitude.is_finite() && (-90.0..=90.0).contains(latitude));
    let longitude = json
        .get("longitude")
        .and_then(Value::as_f64)
        .or_else(|| json.get("lng").and_then(Value::as_f64))
        .or_else(|| json.get("lon").and_then(Value::as_f64))
        .filter(|longitude| longitude.is_finite() && (-180.0..=180.0).contains(longitude));
    let country_code = json
        .get("countryCode")
        .and_then(Value::as_str)
        .filter(|code| code.len() <= 32 && !code.chars().any(char::is_control))
        .map(str::to_string);

    let mut months: Vec<std::collections::BTreeMap<u32, [String; 6]>> = Vec::new();
    if let Some(calendar) = json.get("calendar").and_then(Value::as_array) {
        for month_obj in calendar {
            let mut month_map = std::collections::BTreeMap::new();
            if let Some(obj) = month_obj.as_object() {
                for (day, arr) in obj {
                    let Ok(day_num) = day.parse::<u32>() else {
                        continue;
                    };
                    if !(1..=31).contains(&day_num) {
                        continue;
                    }
                    let Some(row_values) = arr.as_array() else {
                        continue;
                    };
                    if row_values.len() != 6 {
                        continue;
                    }
                    let mut out: [String; 6] = Default::default();
                    let mut ok = true;
                    for (slot_index, row_value) in row_values.iter().enumerate() {
                        if let Some(clock) = row_value.as_str()
                            && crate::mawaqit_decoder::parse_clock_minutes(clock).is_some()
                        {
                            out[slot_index] = clock.to_string();
                        } else {
                            ok = false;
                            break;
                        }
                    }
                    if ok {
                        month_map.insert(day_num, out);
                    }
                }
            }
            months.push(month_map);
        }
    }
    if months.len() != 12 {
        return Err("Mawaqit fetch failed".to_string());
    }

    let Some(iqamah_calendar) = json.get("iqamaCalendar").and_then(Value::as_array) else {
        return Err("Mawaqit fetch failed".to_string());
    };
    if iqamah_calendar.len() != 12 {
        return Err("Mawaqit fetch failed".to_string());
    }
    let mut iqamah_months: Vec<std::collections::BTreeMap<u32, [crate::config::IqamahTime; 5]>> =
        Vec::with_capacity(12);
    for (month_index, month_obj) in iqamah_calendar.iter().enumerate() {
        let mut month_map = std::collections::BTreeMap::new();
        let Some(obj) = month_obj.as_object() else {
            return Err("Mawaqit fetch failed".to_string());
        };
        for (day, arr) in obj {
            let Ok(day_num) = day.parse::<u32>() else {
                return Err("Mawaqit fetch failed".to_string());
            };
            if !(1..=31).contains(&day_num) {
                return Err("Mawaqit fetch failed".to_string());
            }
            let Some(row_values) = arr.as_array() else {
                return Err("Mawaqit fetch failed".to_string());
            };
            if row_values.len() != 5 {
                return Err("Mawaqit fetch failed".to_string());
            }
            let mut raw_iqamah: [String; 5] = Default::default();
            for (slot_index, row_value) in row_values.iter().enumerate() {
                raw_iqamah[slot_index] = row_value
                    .as_str()
                    .ok_or_else(|| "Mawaqit fetch failed".to_string())?
                    .to_string();
            }
            let adhan = months
                .get(month_index)
                .and_then(|month| month.get(&day_num))
                .ok_or_else(|| "Mawaqit fetch failed".to_string())?;
            let resolved = crate::mawaqit_decoder::resolve_iqamah_day(adhan, &raw_iqamah)
                .map_err(|_| "Mawaqit fetch failed".to_string())?;
            month_map.insert(day_num, resolved);
        }
        iqamah_months.push(month_map);
    }

    let jumua = json.get("jumua");
    let jumua2 = json.get("jumua2");
    let jumua3 = json.get("jumua3");
    let jumuah_times = crate::mawaqit_decoder::parse_jumuah_values(
        jumua.and_then(Value::as_str),
        jumua2.and_then(Value::as_str),
        jumua3.and_then(Value::as_str),
    )
    .map_err(|_| "Mawaqit fetch failed".to_string())?;
    for jumua_value in [jumua, jumua2, jumua3].into_iter().flatten() {
        if !jumua_value.is_string() && !jumua_value.is_null() {
            return Err("Mawaqit fetch failed".to_string());
        }
    }

    // Stamp the calendar and top-level times with the mosque's civil date, not the
    // system date, so a fetch after mosque midnight keeps today's row and year.
    let fetched_date =
        crate::time::date_in_named_timezone_or_system(fetched_at, timezone.as_deref());
    let year = fetched_date.year();
    let fetched_on = fetched_date.to_string();

    let month_idx = fetched_date.month0() as usize;
    let day = fetched_date.day();
    if !months
        .get(month_idx)
        .is_some_and(|month_map| month_map.contains_key(&day))
        || !iqamah_months
            .get(month_idx)
            .is_some_and(|month_map| month_map.contains_key(&day))
    {
        return Err("Mawaqit fetch failed".to_string());
    }

    Ok(MawaqitCache {
        url: url.to_string(),
        mosque_name,
        timezone,
        latitude,
        longitude,
        country_code,
        resolved_city: None,
        year,
        months,
        iqamah_months,
        jumuah_times,
        fetched_on,
    })
}

fn parse_cache_from_html(
    saved_url: &str,
    html: &str,
    fetched_at: jiff::Timestamp,
) -> Option<MawaqitCache> {
    let mut scan_budget = MAX_CONFDATA_SCAN_BYTES;
    for start in confdata_object_starts(html) {
        if scan_budget == 0 {
            break;
        }
        let (json, scanned) = extract_braced_json_at(html, start, scan_budget);
        scan_budget = scan_budget.saturating_sub(scanned);
        if let Some(json) = json
            && let Ok(cache) = parse_cache_from_value(saved_url, &json, fetched_at)
        {
            return Some(cache);
        }
    }
    None
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum MawaqitFetchError {
    InvalidUrl,
    RequestFailed {
        url: String,
        detail: String,
    },
    HttpStatus {
        url: String,
        status: u16,
    },
    ResponseTooLarge {
        url: String,
        limit: usize,
    },
    ResponseReadFailed {
        url: String,
        detail: String,
    },
    ResponseNotUtf8 {
        url: String,
    },
    DecodeTaskFailed {
        url: String,
        detail: String,
    },
    DecodeFailed {
        url: String,
        error: DecodeError,
    },
    CanonicalFallbackFailed {
        primary: Box<MawaqitFetchError>,
        canonical: Box<MawaqitFetchError>,
    },
}

impl MawaqitFetchError {
    fn is_format_changed(&self) -> bool {
        match self {
            Self::DecodeFailed {
                error: DecodeError::FormatChanged,
                ..
            } => true,
            Self::CanonicalFallbackFailed { canonical, .. } => canonical.is_format_changed(),
            _ => false,
        }
    }

    fn user_message(&self) -> &'static str {
        match self {
            Self::InvalidUrl => "Invalid Mawaqit URL",
            error if error.is_format_changed() => {
                "Mawaqit changed its page format. A Khushu update is required."
            }
            _ => "Mawaqit fetch failed",
        }
    }
}

impl fmt::Display for MawaqitFetchError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidUrl => formatter.write_str("Mawaqit URL is invalid"),
            Self::RequestFailed { url, detail } => {
                write!(formatter, "Mawaqit request to {url} failed: {detail}")
            }
            Self::HttpStatus { url, status } => {
                write!(formatter, "Mawaqit request to {url} returned HTTP {status}")
            }
            Self::ResponseTooLarge { url, limit } => {
                write!(
                    formatter,
                    "Mawaqit response from {url} exceeded {limit} bytes"
                )
            }
            Self::ResponseReadFailed { url, detail } => {
                write!(
                    formatter,
                    "reading Mawaqit response from {url} failed: {detail}"
                )
            }
            Self::ResponseNotUtf8 { url } => {
                write!(formatter, "Mawaqit response from {url} was not valid UTF-8")
            }
            Self::DecodeTaskFailed { url, detail } => {
                write!(formatter, "Mawaqit decode task for {url} failed: {detail}")
            }
            Self::DecodeFailed { url, error } => {
                write!(
                    formatter,
                    "Mawaqit page {url} could not be decoded: {error}"
                )
            }
            Self::CanonicalFallbackFailed { primary, canonical } => {
                write!(
                    formatter,
                    "{primary}; canonical fallback failed: {canonical}"
                )
            }
        }
    }
}

fn cache_from_page(
    saved_url: &str,
    html: &str,
    fetched_at: jiff::Timestamp,
) -> Result<MawaqitCache, DecodeError> {
    if let Some(cache) = parse_cache_from_html(saved_url, html, fetched_at) {
        return Ok(cache);
    }
    crate::mawaqit_decoder::decode_page(html, saved_url, fetched_at)
}

struct PageDecode {
    cache: Result<MawaqitCache, MawaqitFetchError>,
    canonical_url: Option<String>,
}

/// Decodes off the GTK main thread so a large page cannot stall the UI.
async fn decode_page_on_worker(
    saved_url: String,
    html: String,
    fetched_at: jiff::Timestamp,
) -> PageDecode {
    let worker_url = saved_url.clone();
    tokio::task::spawn_blocking(move || {
        let cache = cache_from_page(&worker_url, &html, fetched_at).map_err(|error| {
            MawaqitFetchError::DecodeFailed {
                url: worker_url.clone(),
                error,
            }
        });
        let canonical_url = match &cache {
            Err(error) if !error.is_format_changed() => canonical_mawaqit_url(&html),
            _ => None,
        };
        PageDecode {
            cache,
            canonical_url,
        }
    })
    .await
    .unwrap_or_else(|error| PageDecode {
        cache: Err(MawaqitFetchError::DecodeTaskFailed {
            url: saved_url,
            detail: error.to_string(),
        }),
        canonical_url: None,
    })
}

pub(crate) async fn fetch_mawaqit_cache_detailed(
    raw_url: &str,
) -> Result<MawaqitCache, MawaqitFetchError> {
    let saved_url = normalize_mawaqit_url(raw_url).map_err(|_| MawaqitFetchError::InvalidUrl)?;
    let fetched_at = jiff::Timestamp::now();
    let fetch_url = numeric_page_url(&saved_url);
    let html = fetch_html(&fetch_url)
        .await
        .map_err(|error| error.with_url(&fetch_url))?;

    match decode_page_on_worker(saved_url.clone(), html, fetched_at).await {
        PageDecode {
            cache: Ok(cache), ..
        } => Ok(cache),
        PageDecode {
            cache: Err(error),
            canonical_url,
        } => {
            if error.is_format_changed() {
                return Err(error);
            }
            if let Some(canonical_url) = canonical_url
                && canonical_url != fetch_url
            {
                log::debug!(
                    "Mawaqit page {fetch_url} had no usable schedule ({error}); trying canonical {canonical_url}"
                );
                let canonical_html = fetch_html(&canonical_url)
                    .await
                    .map_err(|fetch_error| fetch_error.with_url(&canonical_url));
                let canonical_result = match canonical_html {
                    Ok(canonical_html) => {
                        decode_page_on_worker(saved_url.clone(), canonical_html, fetched_at)
                            .await
                            .cache
                    }
                    Err(fetch_error) => Err(fetch_error),
                };
                match canonical_result {
                    Ok(cache) => return Ok(cache),
                    Err(canonical_error) => {
                        return Err(MawaqitFetchError::CanonicalFallbackFailed {
                            primary: Box::new(error),
                            canonical: Box::new(canonical_error),
                        });
                    }
                }
            }
            Err(error)
        }
    }
}

pub async fn fetch_mawaqit_cache(raw_url: &str) -> Result<MawaqitCache, String> {
    // Mawaqit error strings (expose to xgettext)
    if false {
        let _ = tr("Invalid Mawaqit URL");
        let _ = tr("Mawaqit fetch failed");
        let _ = tr("Mawaqit changed its page format. A Khushu update is required.");
    }
    match fetch_mawaqit_cache_detailed(raw_url).await {
        Ok(cache) => Ok(cache),
        Err(error) => {
            log::error!("{error}");
            Err(error.user_message().to_string())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{Value, json};

    const TODAY_ADHAN: [&str; 6] = ["05:44", "07:20", "13:58", "17:32", "20:30", "21:57"];
    const TODAY_IQAMAH: [&str; 5] = ["+10", "14:10", "+15", "+10", "21:10"];

    fn twelve_months_with(
        month_index: usize,
        day: u32,
        adhan: &[&str; 6],
        iqamah: &[&str; 5],
    ) -> (Vec<Value>, Vec<Value>) {
        let mut calendar = vec![json!({}); 12];
        calendar[month_index] = json!({ day.to_string(): adhan });
        let mut iqamah_calendar = vec![json!({}); 12];
        iqamah_calendar[month_index] = json!({ day.to_string(): iqamah });
        (calendar, iqamah_calendar)
    }

    #[test]
    fn manual_fetch_guard_tracks_in_flight_requests() {
        assert!(!manual_fetch_in_flight());

        let first_guard = ManualFetchGuard::begin();
        assert!(manual_fetch_in_flight());
        {
            let _second_guard = ManualFetchGuard::begin();
            assert!(manual_fetch_in_flight());
        }
        assert!(manual_fetch_in_flight());

        drop(first_guard);
        assert!(!manual_fetch_in_flight());
    }

    #[test]
    fn upgrades_plaintext_mawaqit_urls() {
        assert_eq!(
            normalize_mawaqit_url("http://mawaqit.net/en/mosque").unwrap(),
            "https://mawaqit.net/en/mosque"
        );
        assert!(normalize_mawaqit_url("mawaqit.net/en/mosque").is_ok());
        assert!(normalize_mawaqit_url("https://mawaqit.net/en/mosque").is_ok());
    }

    #[test]
    fn allowlist_accepts_only_https_apex_on_default_port() {
        assert!(is_allowed_mawaqit_url(
            &reqwest::Url::parse("https://mawaqit.net/en/mosque").unwrap()
        ));
        assert!(is_allowed_mawaqit_url(
            &reqwest::Url::parse("https://mawaqit.net:443/en/mosque").unwrap()
        ));
        assert!(!is_allowed_mawaqit_url(
            &reqwest::Url::parse("http://mawaqit.net/en/mosque").unwrap()
        ));
        assert!(!is_allowed_mawaqit_url(
            &reqwest::Url::parse("https://cdn.mawaqit.net/en/mosque").unwrap()
        ));
        assert!(!is_allowed_mawaqit_url(
            &reqwest::Url::parse("https://mawaqit.net:8443/en/mosque").unwrap()
        ));
        assert!(!is_allowed_mawaqit_url(
            &reqwest::Url::parse("https://user:pass@mawaqit.net/en/mosque").unwrap()
        ));
        assert!(!is_allowed_mawaqit_url(
            &reqwest::Url::parse("https://mawaqit.net.evil.example/en/mosque").unwrap()
        ));
    }

    #[test]
    fn normalizes_www_and_rejects_other_hosts_and_ports() {
        assert_eq!(
            normalize_mawaqit_url("https://www.mawaqit.net/en/mosque").unwrap(),
            "https://mawaqit.net/en/mosque"
        );
        assert!(normalize_mawaqit_url("https://mawaqit.net:443/en/mosque").is_ok());
        assert!(normalize_mawaqit_url("https://mawaqit.net:8443/en/mosque").is_err());
        assert!(normalize_mawaqit_url("https://cdn.mawaqit.net/en/mosque").is_err());
        assert!(normalize_mawaqit_url("https://mawaqit.net.evil.example/en/mosque").is_err());
        assert!(normalize_mawaqit_url("https://user@mawaqit.net/en/mosque").is_err());
    }

    #[test]
    fn extracts_the_canonical_url_from_a_numeric_page() {
        let html = r#"<html><head><link rel="canonical" href="https://mawaqit.net/en/grande-mosquee-de-paris" /></head></html>"#;
        assert_eq!(
            canonical_mawaqit_url(html).as_deref(),
            Some("https://mawaqit.net/en/grande-mosquee-de-paris")
        );
        let foreign = r#"<link rel="canonical" href="https://example.com/en/mosque">"#;
        assert_eq!(canonical_mawaqit_url(foreign), None);
    }

    #[test]
    fn maps_language_less_numeric_share_links_to_english() {
        assert_eq!(
            numeric_page_url("https://mawaqit.net/id/256"),
            "https://mawaqit.net/en/id/256"
        );
        assert_eq!(
            numeric_page_url("https://mawaqit.net/en/id/256"),
            "https://mawaqit.net/en/id/256"
        );
        assert_eq!(
            numeric_page_url("https://mawaqit.net/fr/id/256"),
            "https://mawaqit.net/fr/id/256"
        );
        assert_eq!(
            numeric_page_url("https://mawaqit.net/en/mosque"),
            "https://mawaqit.net/en/mosque"
        );
    }

    fn encoded_screen_json(json: &str) -> String {
        use base64::Engine;
        const KEY: &[u8; 32] = b"k3Yq9vT2mW8xR4pL7nB1cZ6hJ0sD5fGa";
        let raw = json.as_bytes();
        let mut encoded = vec![0u8; 16 + raw.len()];
        for (index, byte) in encoded.iter_mut().take(16).enumerate() {
            *byte = index as u8;
        }
        for (offset, byte) in raw.iter().enumerate() {
            encoded[16 + offset] = byte ^ encoded[offset % 16] ^ KEY[offset % 32];
        }
        base64::engine::general_purpose::STANDARD.encode(encoded)
    }

    #[test]
    fn routes_pages_to_plain_confdata_or_the_screen_payload_decoder() {
        let fetched_at: jiff::Timestamp = "2026-12-18T12:00:00Z".parse().unwrap();
        let empty_calendars = r#"{"calendar":[{},{},{},{},{},{},{},{},{},{},{},{}],"iqamaCalendar":[{},{},{},{},{},{},{},{},{},{},{},{}]}"#;
        let payload = encoded_screen_json(empty_calendars);
        let format_changed_html = format!(
            r#"<h1>Mosque</h1><script>let latitude = 48.8566; let longitude = 2.3522;</script><script id="screen-payload">{payload}</script>"#
        );
        assert_eq!(
            cache_from_page(
                "https://mawaqit.net/en/mosque",
                &format_changed_html,
                fetched_at
            ),
            Err(DecodeError::FormatChanged)
        );

        let (calendar, iqamah_calendar) = twelve_months_with(11, 18, &TODAY_ADHAN, &TODAY_IQAMAH);
        let plain_json = json!({
            "times": ["05:44", "13:58", "17:32", "20:30", "21:57"],
            "shuruq": "07:20",
            "timezone": "Europe/Paris",
            "name": "Plain Mosque",
            "calendar": calendar,
            "iqamaCalendar": iqamah_calendar,
        })
        .to_string();
        let plain_html = format!("<script>var confData = {plain_json};</script>");
        let plain_cache = cache_from_page("https://mawaqit.net/en/mosque", &plain_html, fetched_at)
            .expect("plain confData page");
        assert_eq!(plain_cache.mosque_name.as_deref(), Some("Plain Mosque"));
        assert_eq!(plain_cache.timezone.as_deref(), Some("Europe/Paris"));

        let mut calendar = vec![serde_json::json!({}); 12];
        calendar[11] = serde_json::json!({
            "18": ["06:00", "07:30", "12:30", "15:00", "17:00", "18:30"]
        });
        let mut iqama_calendar = vec![serde_json::json!({}); 12];
        iqama_calendar[11] = serde_json::json!({
            "18": ["+10", "13:00", "+15", "+10", "20:00"]
        });
        let payload_json = serde_json::json!({
            "calendar": calendar,
            "iqamaCalendar": iqama_calendar
        })
        .to_string();
        let encoded = encoded_screen_json(&payload_json);
        let decoded_html = format!(
            r#"<h1>Decoded Mosque</h1><script>let latitude = 48.8566; let longitude = 2.3522;</script><script id="screen-payload">{encoded}</script>"#
        );
        let decoded_cache =
            cache_from_page("https://mawaqit.net/en/mosque", &decoded_html, fetched_at)
                .expect("encoded payload page");
        assert_eq!(decoded_cache.mosque_name.as_deref(), Some("Decoded Mosque"));
        assert_eq!(decoded_cache.timezone.as_deref(), Some("Europe/Paris"));
        assert_eq!(decoded_cache.year, 2026);
        assert!(decoded_cache.months[11].contains_key(&18));

        let missing_payload = r#"<html><body><h1>Mosque</h1></body></html>"#;
        assert_eq!(
            cache_from_page("https://mawaqit.net/en/mosque", missing_payload, fetched_at),
            Err(DecodeError::InvalidPayload("missing screen-payload"))
        );
    }

    #[test]
    fn fetch_errors_map_to_user_messages() {
        let format_changed = MawaqitFetchError::DecodeFailed {
            url: "https://mawaqit.net/en/mosque".to_string(),
            error: DecodeError::FormatChanged,
        };
        let missing = MawaqitFetchError::DecodeFailed {
            url: "https://mawaqit.net/en/mosque".to_string(),
            error: DecodeError::InvalidPayload("missing screen-payload"),
        };
        let canonical = MawaqitFetchError::CanonicalFallbackFailed {
            primary: Box::new(missing),
            canonical: Box::new(format_changed.clone()),
        };

        assert_eq!(
            MawaqitFetchError::InvalidUrl.user_message(),
            "Invalid Mawaqit URL"
        );
        assert_eq!(
            format_changed.user_message(),
            "Mawaqit changed its page format. A Khushu update is required."
        );
        assert_eq!(
            canonical.user_message(),
            "Mawaqit changed its page format. A Khushu update is required."
        );
        assert_eq!(
            FetchError::HttpStatus(503)
                .with_url("https://mawaqit.net/en/mosque")
                .user_message(),
            "Mawaqit fetch failed"
        );
    }

    #[test]
    fn bounds_repeated_unclosed_confdata_candidates() {
        let html = format!("<html>{}</html>", "confData={".repeat(120_000));
        let fetched_at: jiff::Timestamp = "2026-11-29T12:00:00Z".parse().unwrap();
        assert!(
            parse_cache_from_html("https://mawaqit.net/en/mosque", &html, fetched_at).is_none()
        );
    }

    #[test]
    fn sanitizes_plain_confdata_fields_and_rejects_invalid_clock_times() {
        let fetched_at: jiff::Timestamp = "2026-11-29T12:00:00Z".parse().unwrap();
        let long_name = format!("Mosque\u{0007} {}", "x".repeat(400));
        let payload = serde_json::json!({
            "name": long_name,
            "timezone": "Europe/Paris",
            "latitude": 120.0,
            "longitude": 2.3522,
            "countryCode": "FR\u{0000}",
            "times": ["05:44", "13:58", "17:32", "20:30", "21:57"],
            "shuruq": "07:20",
            "calendar": [
                {"1": ["07:05", "08:44", "12:59", "14:48", "17:08", "18:35"], "32": ["00:00", "00:00", "00:00", "00:00", "00:00", "00:00"]},
                {}, {}, {}, {}, {}, {}, {}, {}, {}, {}, {}
            ],
        });
        let mut payload = payload;
        let (calendar, iqamah_calendar) = twelve_months_with(10, 29, &TODAY_ADHAN, &TODAY_IQAMAH);
        payload["calendar"] = json!(calendar);
        payload["iqamaCalendar"] = json!(iqamah_calendar);
        let cache = parse_cache_from_value("https://mawaqit.net/x", &payload, fetched_at)
            .expect("sanitized confData");
        let mosque_name = cache.mosque_name.as_deref().expect("mosque name");
        assert_eq!(mosque_name.chars().count(), 200);
        assert!(!mosque_name.contains('\u{0007}'));
        assert_eq!(cache.latitude, None);
        assert_eq!(cache.longitude, Some(2.3522));
        assert_eq!(cache.country_code, None);
        assert!(cache.months[10].contains_key(&29));
        assert!(!cache.months[10].contains_key(&32));

        let mut bad_times = payload.clone();
        bad_times["times"][0] = serde_json::json!("5:44");
        assert!(parse_cache_from_value("https://mawaqit.net/x", &bad_times, fetched_at).is_err());
        let mut bad_shuruq = payload.clone();
        bad_shuruq["shuruq"] = serde_json::json!("25:00");
        assert!(parse_cache_from_value("https://mawaqit.net/x", &bad_shuruq, fetched_at).is_err());
    }

    #[test]
    fn parses_confdata_with_a_large_object_before_times() {
        // confData with more than 8000 bytes before "times" must still parse;
        // the extractor scans forward from the object start, not backward from the key.
        let padding = "x".repeat(10_000);
        let (calendar, iqamah_calendar) = twelve_months_with(10, 29, &TODAY_ADHAN, &TODAY_IQAMAH);
        let payload = json!({
            "pad": padding,
            "times": ["05:44", "13:58", "17:32", "20:30", "21:57"],
            "shuruq": "07:20",
            "timezone": "Europe/Paris",
            "name": "Large Mosque",
            "calendar": calendar,
            "iqamaCalendar": iqamah_calendar,
        })
        .to_string();
        let html = format!("<script>var confData = {payload};</script>");
        let fetched_at: jiff::Timestamp = "2026-11-29T12:00:00Z".parse().unwrap();
        let cache = parse_cache_from_html("https://mawaqit.net/en/large", &html, fetched_at)
            .expect("large confData");
        assert_eq!(cache.mosque_name.as_deref(), Some("Large Mosque"));
        assert_eq!(cache.months.len(), 12);
    }

    #[test]
    fn parses_the_public_schedule_page() {
        let (mut calendar, iqamah_calendar) =
            twelve_months_with(10, 29, &TODAY_ADHAN, &TODAY_IQAMAH);
        calendar[0] = json!({
            "1": ["07:05", "08:44", "12:59", "14:48", "17:08", "18:35"]
        });
        let payload = json!({
            "showCityInTitle": false,
            "times": ["05:44", "13:58", "17:32", "20:30", "21:57"],
            "shuruq": "07:20",
            "timezone": "Europe/Paris",
            "name": "Phone Mosque",
            "calendar": calendar,
            "iqamaCalendar": iqamah_calendar,
        });
        let html = format!("<html><body><script>var confData = {payload};</script></body></html>");
        let fetched_at: jiff::Timestamp = "2026-11-29T12:00:00Z".parse().unwrap();
        let cache = parse_cache_from_html("https://mawaqit.net/en/mosque", &html, fetched_at)
            .expect("public schedule confData");
        assert_eq!(cache.url, "https://mawaqit.net/en/mosque");
        assert_eq!(cache.mosque_name.as_deref(), Some("Phone Mosque"));
        assert_eq!(cache.timezone.as_deref(), Some("Europe/Paris"));
        assert_eq!(cache.months.len(), 12);
        assert_eq!(
            cache.months[0].get(&1),
            Some(&[
                "07:05".to_string(),
                "08:44".to_string(),
                "12:59".to_string(),
                "14:48".to_string(),
                "17:08".to_string(),
                "18:35".to_string(),
            ])
        );
        assert_eq!(
            cache.months[10].get(&29),
            Some(&[
                "05:44".to_string(),
                "07:20".to_string(),
                "13:58".to_string(),
                "17:32".to_string(),
                "20:30".to_string(),
                "21:57".to_string(),
            ])
        );
    }

    #[test]
    fn plain_confdata_roundtrips_iqamah_and_jumuah_and_requires_both_calendars() {
        let fetched_at: jiff::Timestamp = "2026-11-29T12:00:00Z".parse().unwrap();
        let (calendar, iqamah_calendar) = twelve_months_with(10, 29, &TODAY_ADHAN, &TODAY_IQAMAH);
        let payload = json!({
            "times": ["05:44", "13:58", "17:32", "20:30", "21:57"],
            "shuruq": "07:20",
            "timezone": "Europe/Paris",
            "name": "Roundtrip Mosque",
            "calendar": calendar,
            "iqamaCalendar": iqamah_calendar,
            "jumua": "12:30",
            "jumua2": null,
            "jumua3": "14:30",
        });
        let cache = parse_cache_from_value("https://mawaqit.net/x", &payload, fetched_at)
            .expect("plain cache with iqamah and jumuah");
        assert_eq!(
            cache.jumuah_times,
            vec!["12:30".to_string(), "14:30".to_string()]
        );
        assert_eq!(
            cache.iqamah_months[10].get(&29),
            Some(&[
                crate::config::IqamahTime {
                    clock: "05:54".to_string(),
                    day_offset: 0,
                },
                crate::config::IqamahTime {
                    clock: "14:10".to_string(),
                    day_offset: 0,
                },
                crate::config::IqamahTime {
                    clock: "17:47".to_string(),
                    day_offset: 0,
                },
                crate::config::IqamahTime {
                    clock: "20:40".to_string(),
                    day_offset: 0,
                },
                crate::config::IqamahTime {
                    clock: "21:10".to_string(),
                    day_offset: 0,
                },
            ])
        );

        let mut missing_iqamah = payload.clone();
        missing_iqamah
            .as_object_mut()
            .unwrap()
            .remove("iqamaCalendar");
        assert!(
            parse_cache_from_value("https://mawaqit.net/x", &missing_iqamah, fetched_at).is_err()
        );

        let mut short_calendar = payload.clone();
        short_calendar["calendar"].as_array_mut().unwrap().pop();
        assert!(
            parse_cache_from_value("https://mawaqit.net/x", &short_calendar, fetched_at).is_err()
        );

        let mut missing_today_iqamah = payload.clone();
        missing_today_iqamah["iqamaCalendar"][10] = json!({});
        assert!(
            parse_cache_from_value("https://mawaqit.net/x", &missing_today_iqamah, fetched_at)
                .is_err()
        );

        let mut bad_iqamah = payload.clone();
        bad_iqamah["iqamaCalendar"][10]["29"][0] = json!("+181");
        assert!(parse_cache_from_value("https://mawaqit.net/x", &bad_iqamah, fetched_at).is_err());

        for bad_jumuah in [json!("25:00"), json!(1300)] {
            let mut bad_jumuah_payload = payload.clone();
            bad_jumuah_payload["jumua"] = bad_jumuah;
            assert!(
                parse_cache_from_value("https://mawaqit.net/x", &bad_jumuah_payload, fetched_at)
                    .is_err()
            );
        }
    }

    #[test]
    fn skips_an_invalid_candidate_and_parses_the_next() {
        let (calendar, iqamah_calendar) = twelve_months_with(10, 29, &TODAY_ADHAN, &TODAY_IQAMAH);
        let valid_payload = json!({
            "times": ["05:44", "13:58", "17:32", "20:30", "21:57"],
            "shuruq": "07:20",
            "timezone": "Europe/Paris",
            "name": "Phone Mosque",
            "calendar": calendar,
            "iqamaCalendar": iqamah_calendar,
        });
        let html = format!(
            r#"
        <script>var confData = {{"times":["00:00"],"shuruq":"00:00","calendar":[]}};</script>
        <script>var confData = {valid_payload};</script>
        "#
        );
        let fetched_at: jiff::Timestamp = "2026-11-29T12:00:00Z".parse().unwrap();
        let cache = parse_cache_from_html("https://mawaqit.net/en/mosque", &html, fetched_at)
            .expect("valid candidate after decoy");
        assert_eq!(cache.mosque_name.as_deref(), Some("Phone Mosque"));
    }

    fn new_year_cache(fetched_at: &str, timezone: &str) -> MawaqitCache {
        let mut calendar = vec![json!({}); 12];
        calendar[0] = json!({
            "1": ["05:00", "06:00", "12:00", "15:00", "18:00", "19:00"]
        });
        calendar[11] = json!({
            "31": ["05:00", "06:00", "12:00", "15:00", "18:00", "19:00"]
        });
        let mut iqamah_calendar = vec![json!({}); 12];
        iqamah_calendar[0] = json!({
            "1": ["05:10", "12:10", "15:10", "18:10", "19:10"]
        });
        iqamah_calendar[11] = json!({
            "31": ["05:10", "12:10", "15:10", "18:10", "19:10"]
        });
        let payload = serde_json::json!({
            "name": "New Year Mosque",
            "timezone": timezone,
            "times": ["05:00", "12:00", "15:00", "18:00", "19:00"],
            "shuruq": "06:00",
            "calendar": calendar,
            "iqamaCalendar": iqamah_calendar,
        });
        parse_cache_from_value(
            "https://mawaqit.net/x",
            &payload,
            fetched_at.parse().expect("fixed timestamp"),
        )
        .expect("cache payload")
    }

    #[test]
    fn stamps_the_cache_with_the_mosque_date_across_new_year() {
        // 2026-12-31T23:30Z is 2027-01-01 in Kiritimati (UTC+14) but still
        // 2026-12-31 in Adak (UTC-10); cache year and injected times must follow each date.
        let kiritimati = new_year_cache("2026-12-31T23:30:00Z", "Pacific/Kiritimati");
        assert_eq!(kiritimati.year, 2027);
        assert_eq!(kiritimati.fetched_on, "2027-01-01");
        assert_eq!(
            kiritimati.months[0].get(&1),
            Some(&[
                "05:00".to_string(),
                "06:00".to_string(),
                "12:00".to_string(),
                "15:00".to_string(),
                "18:00".to_string(),
                "19:00".to_string(),
            ])
        );

        let adak = new_year_cache("2026-12-31T23:30:00Z", "America/Adak");
        assert_eq!(adak.year, 2026);
        assert_eq!(adak.fetched_on, "2026-12-31");
        assert_eq!(
            adak.months[11].get(&31),
            Some(&[
                "05:00".to_string(),
                "06:00".to_string(),
                "12:00".to_string(),
                "15:00".to_string(),
                "18:00".to_string(),
                "19:00".to_string(),
            ])
        );
    }
}
