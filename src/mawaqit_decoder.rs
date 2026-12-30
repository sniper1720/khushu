//! Decodes the schedule embedded in a Mawaqit mosque page.
//!
//! Mawaqit's public mosque pages carry the year calendar as a
//! `screen-payload` script: base64 data masked with a repeating XOR key built
//! from a static constant in the site's JavaScript bundle and the payload's
//! first 16 bytes. The page also carries the mosque name and coordinates in
//! HTML. This module turns that into the same [`MawaqitCache`] the plain
//! `confData` path produces.
//!
//! This is an independent, non-official public-page reader, not an API client.
//! The static key is copied from the site bundle, which is never fetched at
//! runtime. A changed key or structure fails with [`DecodeError`] instead of
//! guessing; [`DecodeError::FormatChanged`] is the recognized format-change
//! class, while malformed payloads may return other [`DecodeError`] variants.
//! Decoded adhan, iqamah, and Jumu'ah values are validated so format changes
//! fail early; resolved iqamah and Jumu'ah values are kept in the cache.

use base64::Engine;
use chrono::Datelike;
use serde::Deserialize;
use std::collections::BTreeMap;
use std::sync::LazyLock;
use tzf_rs::EmbeddedFinder;

use crate::config::{IqamahTime, MawaqitCache};

/// XOR key copied from Mawaqit's public JavaScript bundle; a key change fails
/// as [`DecodeError::FormatChanged`].
const SCREEN_KEY: &[u8; 32] = b"k3Yq9vT2mW8xR4pL7nB1cZ6hJ0sD5fGa";
const PAYLOAD_PREFIX_BYTES: usize = 16;
const MAX_PAYLOAD_CHARS: usize = 512 * 1024;
const MAX_NAME_CHARS: usize = 200;
const MAX_TITLE_ATTRIBUTE_BYTES: usize = 4096;
const MAX_IQAMAH_OFFSET_MINUTES: i32 = 180;
const MINUTES_PER_DAY: i32 = 24 * 60;
/// Adhan calendar slot index for each iqamah prayer: Fajr, Dhuhr, Asr, Maghrib, Isha.
const IQAMAH_ADHAN_SLOTS: [usize; 5] = [0, 2, 3, 4, 5];

static TIMEZONE_FINDER: LazyLock<EmbeddedFinder> = LazyLock::new(EmbeddedFinder::new);

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DecodeError {
    InvalidPayload(&'static str),
    PayloadTooLarge,
    FormatChanged,
    MissingTimezone,
}

impl std::fmt::Display for DecodeError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::InvalidPayload(reason) => write!(formatter, "invalid Mawaqit payload: {reason}"),
            Self::PayloadTooLarge => formatter.write_str("Mawaqit payload too large"),
            Self::FormatChanged => {
                formatter.write_str("Mawaqit changed its page format. A Khushu update is required.")
            }
            Self::MissingTimezone => formatter.write_str("mosque timezone not found"),
        }
    }
}

type AdhanMonth = BTreeMap<u32, [String; 6]>;
type IqamahMonth = BTreeMap<u32, [String; 5]>;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ScreenPayload {
    calendar: Vec<AdhanMonth>,
    iqama_calendar: Vec<IqamahMonth>,
    #[serde(default)]
    jumua: Option<String>,
    #[serde(default)]
    jumua2: Option<String>,
    #[serde(default)]
    jumua3: Option<String>,
}

enum IqamahValue {
    Absolute(i32),
    Relative(i32),
}

/// Decodes a Mawaqit mosque page into a [`MawaqitCache`].
pub fn decode_page(
    html: &str,
    saved_url: &str,
    fetched_at: jiff::Timestamp,
) -> Result<MawaqitCache, DecodeError> {
    let payload_text = find_screen_payload(html)?;
    let raw = decode_payload(payload_text)?;
    let payload: ScreenPayload =
        serde_json::from_str(&raw).map_err(|_| DecodeError::FormatChanged)?;
    validate_payload(&payload)?;

    let latitude = extract_coordinate(html, "latitude")?;
    let longitude = extract_coordinate(html, "longitude")?;
    let timezone = timezone_from_coordinates(latitude, longitude)?;
    let mosque_name = extract_name(html);
    let jumuah_times = parse_jumuah(&payload)?;
    let iqamah_months = payload
        .iqama_calendar
        .iter()
        .enumerate()
        .map(|(month_index, month)| {
            let mut resolved_month = BTreeMap::new();
            for (&day, iqamah_texts) in month {
                let adhan = payload
                    .calendar
                    .get(month_index)
                    .and_then(|adhan_month| adhan_month.get(&day))
                    .ok_or(DecodeError::FormatChanged)?;
                resolved_month.insert(day, resolve_iqamah_day(adhan, iqamah_texts)?);
            }
            Ok(resolved_month)
        })
        .collect::<Result<Vec<_>, DecodeError>>()?;

    let fetched_date =
        crate::time::date_in_named_timezone_or_system(fetched_at, Some(timezone.as_str()));
    let month_index = fetched_date.month0() as usize;
    let day = fetched_date.day();
    if !payload
        .calendar
        .get(month_index)
        .is_some_and(|month| month.contains_key(&day))
        || !payload
            .iqama_calendar
            .get(month_index)
            .is_some_and(|month| month.contains_key(&day))
    {
        return Err(DecodeError::FormatChanged);
    }

    Ok(MawaqitCache {
        url: saved_url.to_string(),
        mosque_name,
        timezone: Some(timezone),
        latitude: Some(latitude),
        longitude: Some(longitude),
        country_code: None,
        resolved_city: None,
        year: fetched_date.year(),
        months: payload.calendar,
        iqamah_months,
        jumuah_times,
        fetched_on: fetched_date.to_string(),
    })
}

fn find_screen_payload(html: &str) -> Result<&str, DecodeError> {
    let lower = html.to_ascii_lowercase();
    let mut index = 0;
    while index < lower.len() {
        let Some(relative) = lower[index..].find('<') else {
            break;
        };
        let tag_start = index + relative;
        if lower[tag_start..].starts_with("<!--") {
            index = lower[tag_start + 4..]
                .find("-->")
                .map(|end| tag_start + 4 + end + 3)
                .unwrap_or(lower.len());
            continue;
        }
        let is_script = lower[tag_start..].starts_with("<script")
            && lower
                .as_bytes()
                .get(tag_start + "<script".len())
                .is_some_and(|byte| byte.is_ascii_whitespace() || *byte == b'>' || *byte == b'/');
        if !is_script {
            index = tag_start + 1;
            continue;
        }
        let Some(tag_end) = html[tag_start..].find('>').map(|end| tag_start + end) else {
            break;
        };
        let attributes = parse_attributes(&html[tag_start..=tag_end]);
        let content_start = tag_end + 1;
        let closing = lower[content_start..]
            .find("</script")
            .map(|end| content_start + end);
        if attributes.iter().any(|(attribute_name, attribute_value)| {
            attribute_name == "id" && attribute_value == "screen-payload"
        }) {
            let content_end =
                closing.ok_or(DecodeError::InvalidPayload("unterminated screen-payload"))?;
            return Ok(&html[content_start..content_end]);
        }
        index = closing
            .and_then(|close_start| {
                lower[close_start..]
                    .find('>')
                    .map(|end| close_start + end + 1)
            })
            .unwrap_or(lower.len());
    }
    Err(DecodeError::InvalidPayload("missing screen-payload"))
}

fn decode_payload(payload: &str) -> Result<String, DecodeError> {
    let compact: String = payload
        .chars()
        .filter(|character| !character.is_whitespace())
        .collect();
    if compact.is_empty() {
        return Err(DecodeError::InvalidPayload("empty screen-payload"));
    }
    if compact.len() > MAX_PAYLOAD_CHARS {
        return Err(DecodeError::PayloadTooLarge);
    }
    let stripped = compact.trim_end_matches('=');
    let encoded = base64::engine::general_purpose::STANDARD_NO_PAD
        .decode(stripped)
        .map_err(|_| DecodeError::InvalidPayload("screen-payload is not valid base64"))?;
    if encoded.len() < PAYLOAD_PREFIX_BYTES {
        return Err(DecodeError::InvalidPayload("screen-payload is too short"));
    }
    let mut decoded = Vec::with_capacity(encoded.len() - PAYLOAD_PREFIX_BYTES);
    for index in PAYLOAD_PREFIX_BYTES..encoded.len() {
        let offset = index - PAYLOAD_PREFIX_BYTES;
        decoded.push(
            encoded[index]
                ^ encoded[offset % PAYLOAD_PREFIX_BYTES]
                ^ SCREEN_KEY[offset % SCREEN_KEY.len()],
        );
    }
    String::from_utf8(decoded).map_err(|_| DecodeError::FormatChanged)
}

fn validate_payload(payload: &ScreenPayload) -> Result<(), DecodeError> {
    if payload.calendar.len() != 12 || payload.iqama_calendar.len() != 12 {
        return Err(DecodeError::FormatChanged);
    }
    for month in &payload.calendar {
        for (day, times) in month {
            if !(1..=31).contains(day) {
                return Err(DecodeError::FormatChanged);
            }
            for time in times {
                if parse_clock_minutes(time).is_none() {
                    return Err(DecodeError::FormatChanged);
                }
            }
        }
    }
    for month in &payload.iqama_calendar {
        for (day, iqamah_texts) in month {
            if !(1..=31).contains(day) {
                return Err(DecodeError::FormatChanged);
            }
            for iqamah_text in iqamah_texts {
                parse_iqamah_value(iqamah_text)?;
            }
        }
    }
    Ok(())
}

pub(crate) fn parse_clock_minutes(clock_text: &str) -> Option<i32> {
    let bytes = clock_text.as_bytes();
    if bytes.len() != 5 || bytes[2] != b':' {
        return None;
    }
    if !bytes[0].is_ascii_digit()
        || !bytes[1].is_ascii_digit()
        || !bytes[3].is_ascii_digit()
        || !bytes[4].is_ascii_digit()
    {
        return None;
    }
    let hour = i32::from(bytes[0] - b'0') * 10 + i32::from(bytes[1] - b'0');
    let minute = i32::from(bytes[3] - b'0') * 10 + i32::from(bytes[4] - b'0');
    (hour < 24 && minute < 60).then_some(hour * 60 + minute)
}

fn parse_iqamah_value(iqamah_text: &str) -> Result<IqamahValue, DecodeError> {
    if iqamah_text.contains(':') {
        let minutes = parse_clock_minutes(iqamah_text).ok_or(DecodeError::FormatChanged)?;
        return Ok(IqamahValue::Absolute(minutes));
    }
    let bytes = iqamah_text.as_bytes();
    if !(2..=4).contains(&bytes.len()) {
        return Err(DecodeError::FormatChanged);
    }
    let sign = match bytes[0] {
        b'+' => 1,
        b'-' => -1,
        _ => return Err(DecodeError::FormatChanged),
    };
    let digits = &bytes[1..];
    if !digits.iter().all(u8::is_ascii_digit) {
        return Err(DecodeError::FormatChanged);
    }
    let magnitude: i32 = std::str::from_utf8(digits)
        .ok()
        .and_then(|text| text.parse().ok())
        .ok_or(DecodeError::FormatChanged)?;
    if magnitude > MAX_IQAMAH_OFFSET_MINUTES {
        return Err(DecodeError::FormatChanged);
    }
    Ok(IqamahValue::Relative(sign * magnitude))
}

/// Resolves a day's iqamah values into mosque wall-clock times with the day offset
/// kept separately so a next-day time such as 24:10 remains 00:10 with offset 1.
pub(crate) fn resolve_iqamah_day(
    adhan: &[String; 6],
    iqamah: &[String; 5],
) -> Result<[IqamahTime; 5], DecodeError> {
    let mut resolved = std::array::from_fn(|_| IqamahTime {
        clock: String::new(),
        day_offset: 0,
    });
    for (slot, iqamah_text) in iqamah.iter().enumerate() {
        let minutes = match parse_iqamah_value(iqamah_text)? {
            IqamahValue::Absolute(minutes) => minutes,
            IqamahValue::Relative(offset) => {
                let adhan_minutes = parse_clock_minutes(&adhan[IQAMAH_ADHAN_SLOTS[slot]])
                    .ok_or(DecodeError::FormatChanged)?;
                adhan_minutes + offset
            }
        };
        if !(0..2 * MINUTES_PER_DAY).contains(&minutes) {
            return Err(DecodeError::FormatChanged);
        }
        resolved[slot] = IqamahTime {
            clock: format!("{:02}:{:02}", minutes / 60 % 24, minutes % 60),
            day_offset: (minutes / MINUTES_PER_DAY) as u8,
        };
    }
    Ok(resolved)
}

pub(crate) fn parse_jumuah_values(
    jumua: Option<&str>,
    jumua2: Option<&str>,
    jumua3: Option<&str>,
) -> Result<Vec<String>, DecodeError> {
    let mut jumuah_times = Vec::new();
    for jumuah_time in [jumua, jumua2, jumua3].into_iter().flatten() {
        if parse_clock_minutes(jumuah_time).is_none() {
            return Err(DecodeError::FormatChanged);
        }
        jumuah_times.push(jumuah_time.to_string());
    }
    Ok(jumuah_times)
}

fn parse_jumuah(payload: &ScreenPayload) -> Result<Vec<String>, DecodeError> {
    parse_jumuah_values(
        payload.jumua.as_deref(),
        payload.jumua2.as_deref(),
        payload.jumua3.as_deref(),
    )
}

fn extract_coordinate(html: &str, coordinate_name: &str) -> Result<f64, DecodeError> {
    let mut found_coordinates: Vec<f64> = Vec::new();
    for script in script_bodies(html) {
        collect_coordinate_values(script, coordinate_name, &mut found_coordinates)?;
    }
    match found_coordinates.as_slice() {
        [] => Err(DecodeError::FormatChanged),
        [coordinate] => {
            let coordinate_limit = if coordinate_name == "latitude" {
                90.0
            } else {
                180.0
            };
            if !coordinate.is_finite() || coordinate.abs() > coordinate_limit {
                return Err(DecodeError::FormatChanged);
            }
            Ok(*coordinate)
        }
        _ => Err(DecodeError::FormatChanged),
    }
}

fn script_bodies(html: &str) -> Vec<&str> {
    let lower = html.to_ascii_lowercase();
    let mut bodies = Vec::new();
    let mut index = 0;
    while index < lower.len() {
        let Some(relative) = lower[index..].find('<') else {
            break;
        };
        let tag_start = index + relative;
        if lower[tag_start..].starts_with("<!--") {
            index = lower[tag_start + 4..]
                .find("-->")
                .map(|end| tag_start + 4 + end + 3)
                .unwrap_or(lower.len());
            continue;
        }
        let is_script = lower[tag_start..].starts_with("<script")
            && lower
                .as_bytes()
                .get(tag_start + "<script".len())
                .is_some_and(|byte| byte.is_ascii_whitespace() || *byte == b'>' || *byte == b'/');
        if !is_script {
            index = tag_start + 1;
            continue;
        }
        let Some(tag_end) = html[tag_start..].find('>').map(|end| tag_start + end) else {
            break;
        };
        let content_start = tag_end + 1;
        if let Some(relative_close) = lower[content_start..].find("</script") {
            let close_start = content_start + relative_close;
            bodies.push(&html[content_start..close_start]);
            index = lower[close_start..]
                .find('>')
                .map(|end| close_start + end + 1)
                .unwrap_or(lower.len());
        } else {
            bodies.push(&html[content_start..]);
            break;
        }
    }
    bodies
}

fn collect_coordinate_values(
    script: &str,
    coordinate_name: &str,
    found_coordinates: &mut Vec<f64>,
) -> Result<(), DecodeError> {
    let bytes = script.as_bytes();
    let mut index = 0;
    while index < bytes.len() {
        match bytes[index] {
            b'/' if bytes.get(index + 1) == Some(&b'/') => {
                index = script[index..]
                    .find('\n')
                    .map(|end| index + end + 1)
                    .unwrap_or(script.len());
            }
            b'/' if bytes.get(index + 1) == Some(&b'*') => {
                index = script[index + 2..]
                    .find("*/")
                    .map(|end| index + 2 + end + 2)
                    .unwrap_or(script.len());
            }
            b'\'' | b'"' | b'`' => {
                let quote = bytes[index];
                index += 1;
                while index < bytes.len() {
                    if bytes[index] == b'\\' {
                        index = (index + 2).min(bytes.len());
                    } else if bytes[index] == quote {
                        index += 1;
                        break;
                    } else {
                        index += 1;
                    }
                }
            }
            byte if byte.is_ascii_alphabetic() || byte == b'_' => {
                let keyword_start = index;
                index += 1;
                while index < bytes.len()
                    && (bytes[index].is_ascii_alphanumeric() || bytes[index] == b'_')
                {
                    index += 1;
                }
                let keyword = &script[keyword_start..index];
                if !matches!(keyword, "let" | "var" | "const") {
                    continue;
                }
                let Some(identifier_start) = skip_ascii_whitespace(bytes, index) else {
                    continue;
                };
                if !bytes
                    .get(identifier_start)
                    .is_some_and(|byte| byte.is_ascii_alphabetic() || *byte == b'_')
                {
                    continue;
                }
                let mut identifier_end = identifier_start + 1;
                while identifier_end < bytes.len()
                    && (bytes[identifier_end].is_ascii_alphanumeric()
                        || bytes[identifier_end] == b'_')
                {
                    identifier_end += 1;
                }
                if &script[identifier_start..identifier_end] != coordinate_name {
                    continue;
                }
                let Some(equals) = skip_ascii_whitespace(bytes, identifier_end) else {
                    continue;
                };
                if bytes.get(equals) != Some(&b'=') || bytes.get(equals + 1) == Some(&b'=') {
                    continue;
                }
                let Some(number_start) = skip_ascii_whitespace(bytes, equals + 1) else {
                    continue;
                };
                let mut number_end = number_start;
                while number_end < bytes.len()
                    && !bytes[number_end].is_ascii_whitespace()
                    && bytes[number_end] != b';'
                {
                    number_end += 1;
                }
                if number_end == number_start {
                    return Err(DecodeError::FormatChanged);
                }
                let Some(after_number) = skip_ascii_whitespace(bytes, number_end) else {
                    continue;
                };
                if bytes.get(after_number) != Some(&b';') {
                    continue;
                }
                let coordinate: f64 = script[number_start..number_end]
                    .parse()
                    .map_err(|_| DecodeError::FormatChanged)?;
                if !coordinate.is_finite() {
                    return Err(DecodeError::FormatChanged);
                }
                if !found_coordinates
                    .iter()
                    .any(|existing| existing.to_bits() == coordinate.to_bits())
                {
                    found_coordinates.push(coordinate);
                }
            }
            _ => index += 1,
        }
    }
    Ok(())
}

fn skip_ascii_whitespace(bytes: &[u8], mut index: usize) -> Option<usize> {
    while index < bytes.len() && bytes[index].is_ascii_whitespace() {
        index += 1;
    }
    (index < bytes.len()).then_some(index)
}

fn timezone_from_coordinates(latitude: f64, longitude: f64) -> Result<String, DecodeError> {
    let timezone_name = TIMEZONE_FINDER.get_tz_name(longitude, latitude);
    if timezone_name.is_empty() {
        return Err(DecodeError::MissingTimezone);
    }
    jiff::tz::TimeZone::get(timezone_name).map_err(|_| DecodeError::MissingTimezone)?;
    Ok(timezone_name.to_string())
}

fn extract_name(html: &str) -> Option<String> {
    let text = strip_non_text(html);
    let lower = text.to_ascii_lowercase();
    let mut offset = 0;
    while let Some(relative) = lower[offset..].find("<h1") {
        let tag_start = offset + relative;
        let after_name = tag_start + "<h1".len();
        if !text
            .as_bytes()
            .get(after_name)
            .is_some_and(|byte| byte.is_ascii_whitespace() || *byte == b'>')
        {
            offset = after_name;
            continue;
        }
        let Some(tag_end) = text[tag_start..].find('>').map(|end| tag_start + end) else {
            break;
        };
        let content_start = tag_end + 1;
        let Some(content_end) = lower[content_start..]
            .find("</h1>")
            .map(|end| content_start + end)
        else {
            break;
        };
        let plain_text = strip_tags(&text[content_start..content_end]);
        let mosque_name = clean_mosque_name(&plain_text);
        if !mosque_name.is_empty() {
            return Some(mosque_name);
        }
        offset = content_end + "</h1>".len();
    }
    extract_og_title(&text)
}

fn extract_og_title(html: &str) -> Option<String> {
    let lower = html.to_ascii_lowercase();
    let mut offset = 0;
    while let Some(relative) = lower[offset..].find("<meta") {
        let tag_start = offset + relative;
        let after_name = tag_start + "<meta".len();
        if !html
            .as_bytes()
            .get(after_name)
            .is_some_and(|byte| byte.is_ascii_whitespace() || *byte == b'>' || *byte == b'/')
        {
            offset = after_name;
            continue;
        }
        let Some(tag_end) = html[tag_start..].find('>').map(|end| tag_start + end) else {
            break;
        };
        let attributes = parse_attributes(&html[tag_start..=tag_end]);
        let property = attributes
            .iter()
            .find(|(attribute_name, _)| attribute_name == "property")
            .map(|(_, attribute_value)| attribute_value.as_str());
        if property.is_some_and(|attribute_value| attribute_value.eq_ignore_ascii_case("og:title"))
            && let Some((_, content)) = attributes
                .iter()
                .find(|(attribute_name, _)| attribute_name == "content")
                .filter(|(_, attribute_value)| attribute_value.len() <= MAX_TITLE_ATTRIBUTE_BYTES)
        {
            let mosque_name = clean_mosque_name(content);
            if !mosque_name.is_empty() {
                return Some(mosque_name);
            }
        }
        offset = tag_end + 1;
    }
    None
}

fn parse_attributes(tag: &str) -> Vec<(String, String)> {
    let mut attributes = Vec::new();
    let bytes = tag.as_bytes();
    let mut index = 0;
    while index < bytes.len() {
        if bytes[index].is_ascii_whitespace()
            || bytes[index] == b'<'
            || bytes[index] == b'>'
            || bytes[index] == b'/'
        {
            index += 1;
            continue;
        }
        let name_start = index;
        while index < bytes.len()
            && !bytes[index].is_ascii_whitespace()
            && bytes[index] != b'='
            && bytes[index] != b'>'
            && bytes[index] != b'/'
        {
            index += 1;
        }
        if name_start == index {
            index += 1;
            continue;
        }
        let attribute_name = tag[name_start..index].to_ascii_lowercase();
        while index < bytes.len() && bytes[index].is_ascii_whitespace() {
            index += 1;
        }
        if index >= bytes.len() || bytes[index] != b'=' {
            continue;
        }
        index += 1;
        while index < bytes.len() && bytes[index].is_ascii_whitespace() {
            index += 1;
        }
        if index >= bytes.len() {
            break;
        }
        let attribute_value = if bytes[index] == b'"' || bytes[index] == b'\'' {
            let quote = bytes[index];
            index += 1;
            let value_start = index;
            while index < bytes.len() && bytes[index] != quote {
                index += 1;
            }
            let attribute_value = tag[value_start..index].to_string();
            if index < bytes.len() {
                index += 1;
            }
            attribute_value
        } else {
            let value_start = index;
            while index < bytes.len() && !bytes[index].is_ascii_whitespace() && bytes[index] != b'>'
            {
                index += 1;
            }
            tag[value_start..index].to_string()
        };
        attributes.push((attribute_name, attribute_value));
    }
    attributes
}

fn strip_non_text(html: &str) -> String {
    let lower = html.to_ascii_lowercase();
    let mut text = String::with_capacity(html.len());
    let mut index = 0;
    while index < html.len() {
        if html[index..].starts_with("<!--") {
            match lower[index + 4..].find("-->") {
                Some(end) => {
                    index = index + 4 + end + 3;
                    continue;
                }
                None => break,
            }
        }
        let is_script = lower[index..].starts_with("<script");
        let is_style = lower[index..].starts_with("<style");
        if is_script || is_style {
            let closing = if is_script { "</script" } else { "</style" };
            match lower[index..].find(closing) {
                Some(end) => match lower[index + end..].find('>') {
                    Some(gt) => {
                        index = index + end + gt + 1;
                        continue;
                    }
                    None => break,
                },
                None => break,
            }
        }
        let character = html[index..].chars().next().expect("valid char boundary");
        text.push(character);
        index += character.len_utf8();
    }
    text
}

fn strip_tags(text: &str) -> String {
    let mut plain = String::with_capacity(text.len());
    let mut in_tag = false;
    for character in text.chars() {
        match character {
            '<' => in_tag = true,
            '>' if in_tag => in_tag = false,
            _ if !in_tag => plain.push(character),
            _ => {}
        }
    }
    plain
}

pub(crate) fn clean_mosque_name(raw_text: &str) -> String {
    let decoded = decode_entities(raw_text);
    let words: Vec<String> = decoded
        .split_whitespace()
        .map(|word| {
            word.chars()
                .filter(|character| !character.is_control())
                .collect::<String>()
        })
        .filter(|word| !word.is_empty())
        .collect();
    let joined = words.join(" ");
    joined
        .chars()
        .take(MAX_NAME_CHARS)
        .collect::<String>()
        .trim()
        .to_string()
}

fn decode_entities(text: &str) -> String {
    let mut decoded = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(amp) = rest.find('&') {
        decoded.push_str(&rest[..amp]);
        let after = &rest[amp + 1..];
        let Some(end) = after.find(';').filter(|end| *end <= 12) else {
            decoded.push('&');
            rest = after;
            continue;
        };
        let entity = &after[..end];
        let replacement = match entity {
            "amp" => Some('&'),
            "lt" => Some('<'),
            "gt" => Some('>'),
            "quot" => Some('"'),
            "apos" => Some('\''),
            "nbsp" => Some(' '),
            _ if entity.starts_with("#x") || entity.starts_with("#X") => {
                u32::from_str_radix(&entity[2..], 16)
                    .ok()
                    .and_then(char::from_u32)
            }
            _ if entity.starts_with('#') => {
                entity[1..].parse::<u32>().ok().and_then(char::from_u32)
            }
            _ => None,
        };
        if let Some(character) = replacement {
            decoded.push(character);
            rest = &after[end + 1..];
        } else {
            decoded.push('&');
            rest = after;
        }
    }
    decoded.push_str(rest);
    decoded
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{Value, json};

    const SAVED_URL: &str = "https://mawaqit.net/en/test-mosque";
    const FETCHED_AT: &str = "2026-12-18T12:00:00Z";
    const TODAY_ADHAN: [&str; 6] = ["06:00", "07:30", "12:30", "15:00", "17:00", "18:30"];
    const TODAY_IQAMAH: [&str; 5] = ["+10", "13:00", "+15", "+10", "20:00"];

    fn encode_raw(decoded: &[u8], key: &[u8; 32]) -> String {
        let mut encoded = vec![0u8; PAYLOAD_PREFIX_BYTES + decoded.len()];
        for (index, byte) in encoded.iter_mut().take(PAYLOAD_PREFIX_BYTES).enumerate() {
            *byte = index as u8;
        }
        for (offset, byte) in decoded.iter().enumerate() {
            encoded[offset + PAYLOAD_PREFIX_BYTES] =
                byte ^ encoded[offset % PAYLOAD_PREFIX_BYTES] ^ key[offset % key.len()];
        }
        base64::engine::general_purpose::STANDARD.encode(encoded)
    }

    fn encode_payload(json: &str, key: &[u8; 32]) -> String {
        encode_raw(json.as_bytes(), key)
    }

    fn payload_with_rows(
        month_index: usize,
        day: u32,
        adhan: &[&str; 6],
        iqamah: &[&str; 5],
    ) -> Value {
        let mut calendar: Vec<Value> = (0..12).map(|_| json!({})).collect();
        calendar[month_index] = json!({ (day.to_string()): adhan });
        let mut iqama_calendar: Vec<Value> = (0..12).map(|_| json!({})).collect();
        iqama_calendar[month_index] = json!({ (day.to_string()): iqamah });
        json!({
            "calendar": calendar,
            "iqamaCalendar": iqama_calendar,
            "ignored": { "extra": true }
        })
    }

    fn valid_payload() -> Value {
        let mut payload = payload_with_rows(11, 18, &TODAY_ADHAN, &TODAY_IQAMAH);
        payload["jumua"] = json!("13:00");
        payload["jumua2"] = json!(null);
        payload["jumua3"] = json!("14:00");
        payload
    }

    fn page_with_payload(payload: &str, body: &str) -> String {
        format!(
            r#"<html><head><meta property="og:title" content="Fallback Mosque"></head><body>{body}<script type="application/octet-stream" id="screen-payload">{payload}</script></body></html>"#
        )
    }

    fn page_for_json(payload: &Value) -> String {
        let encoded = encode_payload(&payload.to_string(), SCREEN_KEY);
        page_with_payload(
            &encoded,
            "<h1>Test Mosque</h1><script>let latitude = 48.8566; let longitude = 2.3522;</script>",
        )
    }

    fn valid_page() -> String {
        let payload = encode_payload(&valid_payload().to_string(), SCREEN_KEY);
        page_with_payload(
            &payload,
            r#"<h1>Test &amp; Mosque</h1><script>let latitude = 48.8566; let longitude = 2.3522;</script>"#,
        )
    }

    fn fetched_at() -> jiff::Timestamp {
        FETCHED_AT.parse().unwrap()
    }

    #[test]
    fn accepts_unpadded_and_whitespace_wrapped_payload() {
        let payload = encode_payload(&valid_payload().to_string(), SCREEN_KEY);
        let unwrapped = payload.trim_end_matches('=');
        let wrapped = format!("{}\n  {}", &unwrapped[..20], &unwrapped[20..]);
        let html = page_with_payload(
            &wrapped,
            "<h1>Mosque</h1><script>let latitude = 48.8566; let longitude = 2.3522;</script>",
        );
        let cache = decode_page(&html, SAVED_URL, fetched_at()).expect("decoded");
        assert_eq!(cache.timezone.as_deref(), Some("Europe/Paris"));
    }

    #[test]
    fn falls_back_to_og_title_when_h1_is_missing() {
        let payload = encode_payload(&valid_payload().to_string(), SCREEN_KEY);
        let html = page_with_payload(
            &payload,
            "<script>var latitude = 48.8566; var longitude = 2.3522;</script>",
        );
        let cache = decode_page(&html, SAVED_URL, fetched_at()).expect("decoded");
        assert_eq!(cache.mosque_name.as_deref(), Some("Fallback Mosque"));
    }

    #[test]
    fn parses_og_title_attributes_in_any_order_and_decodes_entities() {
        let payload = encode_payload(&valid_payload().to_string(), SCREEN_KEY);
        let html = format!(
            r#"<html><head><meta content='Zaytuna &amp; Masjid' property='og:title'></head><body><script>let latitude = 48.8566; let longitude = 2.3522;</script><script id="screen-payload" type="application/octet-stream">{payload}</script></body></html>"#
        );
        let cache = decode_page(&html, SAVED_URL, fetched_at()).expect("decoded");
        assert_eq!(cache.mosque_name.as_deref(), Some("Zaytuna & Masjid"));
    }

    #[test]
    fn ignores_oversized_og_title_attributes() {
        let payload = encode_payload(&valid_payload().to_string(), SCREEN_KEY);
        let huge_title = "x".repeat(MAX_TITLE_ATTRIBUTE_BYTES + 1);
        let with_valid_fallback = format!(
            r#"<html><head><meta property="og:title" content="{huge_title}"><meta content="Real &amp; Mosque" property="og:title"></head><body><script>let latitude = 48.8566; let longitude = 2.3522;</script><script id="screen-payload">{payload}</script></body></html>"#
        );
        let cache = decode_page(&with_valid_fallback, SAVED_URL, fetched_at()).expect("decoded");
        assert_eq!(cache.mosque_name.as_deref(), Some("Real & Mosque"));

        let only_oversized = format!(
            r#"<html><head><meta property="og:title" content="{huge_title}"></head><body><script>let latitude = 48.8566; let longitude = 2.3522;</script><script id="screen-payload">{payload}</script></body></html>"#
        );
        let cache = decode_page(&only_oversized, SAVED_URL, fetched_at()).expect("decoded");
        assert_eq!(cache.mosque_name, None);
    }

    #[test]
    fn reads_h1_text_around_nested_tags() {
        let html = valid_page();
        let with_logo = html.replace(
            "<h1>Test &amp; Mosque</h1>",
            "<h1>\n <img class=\"mosque-logo\" src=\"https://cdn.mawaqit.net/logo.png\"/>\n  Test &amp; Mosque\n  <img src=\"x\"/>\n</h1>",
        );
        let cache = decode_page(&with_logo, SAVED_URL, fetched_at()).expect("decoded");
        assert_eq!(cache.mosque_name.as_deref(), Some("Test & Mosque"));
    }

    #[test]
    fn ignores_name_decoys_in_comments_and_scripts() {
        let payload = encode_payload(&valid_payload().to_string(), SCREEN_KEY);
        let html = page_with_payload(
            &payload,
            r#"<!-- <h1>Wrong Comment Name</h1> --><script>var decoy = "<h1>Wrong Script Name</h1>"; let latitude = 48.8566; let longitude = 2.3522;</script><h1>Right Mosque</h1>"#,
        );
        let cache = decode_page(&html, SAVED_URL, fetched_at()).expect("decoded");
        assert_eq!(cache.mosque_name.as_deref(), Some("Right Mosque"));
    }

    #[test]
    fn caps_long_names_and_drops_control_characters() {
        let payload = encode_payload(&valid_payload().to_string(), SCREEN_KEY);
        let long_name = "x".repeat(400);
        let html = page_with_payload(
            &payload,
            &format!(
                "<h1>{long_name}</h1><script>let latitude = 48.8566; let longitude = 2.3522;</script>"
            ),
        );
        let cache = decode_page(&html, SAVED_URL, fetched_at()).expect("decoded");
        assert_eq!(
            cache
                .mosque_name
                .as_deref()
                .map(|mosque_name| mosque_name.chars().count()),
            Some(MAX_NAME_CHARS)
        );

        let control_name = "Mosque\u{0007} Name";
        let html = page_with_payload(
            &payload,
            &format!(
                "<h1>{control_name}</h1><script>let latitude = 48.8566; let longitude = 2.3522;</script>"
            ),
        );
        let cache = decode_page(&html, SAVED_URL, fetched_at()).expect("decoded");
        assert_eq!(cache.mosque_name.as_deref(), Some("Mosque Name"));
    }

    #[test]
    fn finds_the_real_payload_script_and_ignores_decoys() {
        let payload = encode_payload(&valid_payload().to_string(), SCREEN_KEY);
        let html = format!(
            r#"<html><body>
            <!-- <script id="screen-payload">AAAAAAAAAAAAAAAAAAAAAA==</script> -->
            <script>var text = '<script id="screen-payload">AAAAAAAA<\/script>'; let latitude = 48.8566; let longitude = 2.3522;</script>
            <h1>Mosque</h1>
            <script id='screen-payload' type='application/octet-stream'>{payload}</script>
            </body></html>"#
        );
        let cache = decode_page(&html, SAVED_URL, fetched_at()).expect("decoded");
        assert_eq!(cache.timezone.as_deref(), Some("Europe/Paris"));
    }

    #[test]
    fn rejects_missing_and_malformed_payloads() {
        let missing = "<html><body><h1>Mosque</h1></body></html>";
        assert_eq!(
            decode_page(missing, SAVED_URL, fetched_at()),
            Err(DecodeError::InvalidPayload("missing screen-payload"))
        );

        let empty_html = page_with_payload("  ", "<h1>Mosque</h1>");
        assert!(matches!(
            decode_page(&empty_html, SAVED_URL, fetched_at()),
            Err(DecodeError::InvalidPayload(_))
        ));

        let bad_base64 = page_with_payload("!!!not base64!!!", "<h1>Mosque</h1>");
        assert!(matches!(
            decode_page(&bad_base64, SAVED_URL, fetched_at()),
            Err(DecodeError::InvalidPayload(_))
        ));

        let short = base64::engine::general_purpose::STANDARD.encode([0u8; 8]);
        let short_html = page_with_payload(&short, "<h1>Mosque</h1>");
        assert_eq!(
            decode_page(&short_html, SAVED_URL, fetched_at()),
            Err(DecodeError::InvalidPayload("screen-payload is too short"))
        );

        let huge = "A".repeat(MAX_PAYLOAD_CHARS + 4);
        let huge_html = page_with_payload(&huge, "<h1>Mosque</h1>");
        assert_eq!(
            decode_page(&huge_html, SAVED_URL, fetched_at()),
            Err(DecodeError::PayloadTooLarge)
        );

        let invalid_utf8 = encode_raw(&[0xff, 0xfe, 0xfd], SCREEN_KEY);
        let utf8_html = page_with_payload(&invalid_utf8, "<h1>Mosque</h1>");
        assert_eq!(
            decode_page(&utf8_html, SAVED_URL, fetched_at()),
            Err(DecodeError::FormatChanged)
        );

        let invalid_json = encode_payload("{not json", SCREEN_KEY);
        let json_html = page_with_payload(
            &invalid_json,
            "<h1>Mosque</h1><script>let latitude = 48.8566; let longitude = 2.3522;</script>",
        );
        assert_eq!(
            decode_page(&json_html, SAVED_URL, fetched_at()),
            Err(DecodeError::FormatChanged)
        );

        let wrong_key = encode_payload(&valid_payload().to_string(), &[b'x'; 32]);
        let wrong_key_html = page_with_payload(
            &wrong_key,
            "<h1>Mosque</h1><script>let latitude = 48.8566; let longitude = 2.3522;</script>",
        );
        assert_eq!(
            decode_page(&wrong_key_html, SAVED_URL, fetched_at()),
            Err(DecodeError::FormatChanged)
        );
    }

    #[test]
    fn rejects_malformed_calendars_iqamah_and_jumuah() {
        let mut cases: Vec<Value> = Vec::new();

        let mut short_calendar = valid_payload();
        short_calendar["calendar"].as_array_mut().unwrap().pop();
        cases.push(short_calendar);

        let mut short_iqamah = valid_payload();
        short_iqamah["iqamaCalendar"].as_array_mut().unwrap().pop();
        cases.push(short_iqamah);

        let mut missing_iqamah = valid_payload();
        missing_iqamah
            .as_object_mut()
            .unwrap()
            .remove("iqamaCalendar");
        cases.push(missing_iqamah);

        let mut missing_calendar = valid_payload();
        missing_calendar.as_object_mut().unwrap().remove("calendar");
        cases.push(missing_calendar);

        let mut day_zero = valid_payload();
        day_zero["calendar"][11] = json!({ "0": TODAY_ADHAN });
        cases.push(day_zero);

        let mut day_32 = valid_payload();
        day_32["iqamaCalendar"][11] = json!({ "32": TODAY_IQAMAH });
        cases.push(day_32);

        for bad_time in ["24:00", "12:60", "7:30", "ab:cd"] {
            let mut bad = valid_payload();
            bad["calendar"][11]["18"][0] = json!(bad_time);
            cases.push(bad);
        }

        let mut five_slots = valid_payload();
        five_slots["calendar"][11]["18"] = json!(["06:00", "07:30", "12:30", "15:00", "17:00"]);
        cases.push(five_slots);

        let mut wrong_type = valid_payload();
        wrong_type["calendar"][11]["18"][0] = json!(600);
        cases.push(wrong_type);

        for bad_iqamah in ["10", "+181", "-181", "12:60", "+1000", ""] {
            let mut bad = valid_payload();
            bad["iqamaCalendar"][11]["18"][0] = json!(bad_iqamah);
            cases.push(bad);
        }

        for bad_jumuah in [json!("25:00"), json!("12:60"), json!(""), json!(1300)] {
            let mut bad = valid_payload();
            bad["jumua"] = bad_jumuah;
            cases.push(bad);
        }

        for payload in cases {
            let html = page_for_json(&payload);
            assert_eq!(
                decode_page(&html, SAVED_URL, fetched_at()),
                Err(DecodeError::FormatChanged),
                "payload should be rejected: {payload}"
            );
        }
    }

    #[test]
    fn rejects_missing_today_rows() {
        let mut missing_adhan = valid_payload();
        missing_adhan["calendar"][11] = json!({});
        assert_eq!(
            decode_page(&page_for_json(&missing_adhan), SAVED_URL, fetched_at()),
            Err(DecodeError::FormatChanged)
        );

        let mut missing_iqamah = valid_payload();
        missing_iqamah["iqamaCalendar"][11] = json!({});
        assert_eq!(
            decode_page(&page_for_json(&missing_iqamah), SAVED_URL, fetched_at()),
            Err(DecodeError::FormatChanged)
        );
    }

    fn iqamah_minutes(times: &[IqamahTime; 5]) -> [u16; 5] {
        std::array::from_fn(|index| {
            let (hours, minutes) = times[index]
                .clock
                .split_once(':')
                .expect("resolved clock has a colon");
            (hours.parse::<u16>().expect("hour") + u16::from(times[index].day_offset) * 24) * 60
                + minutes.parse::<u16>().expect("minute")
        })
    }

    #[test]
    fn resolves_relative_iqamah_and_rollover() {
        let late_adhan = [
            "05:00".to_string(),
            "06:00".to_string(),
            "12:00".to_string(),
            "15:00".to_string(),
            "18:00".to_string(),
            "23:50".to_string(),
        ];
        let late_iqamah = [
            "05:30".to_string(),
            "12:30".to_string(),
            "15:30".to_string(),
            "18:30".to_string(),
            "+30".to_string(),
        ];
        let rolled = resolve_iqamah_day(&late_adhan, &late_iqamah).unwrap();
        assert_eq!(rolled[4].clock, "00:20");
        assert_eq!(rolled[4].day_offset, 1);

        let early_adhan = [
            "00:10".to_string(),
            "06:00".to_string(),
            "12:00".to_string(),
            "15:00".to_string(),
            "18:00".to_string(),
            "19:00".to_string(),
        ];
        let negative_iqamah = [
            "-5".to_string(),
            "12:00".to_string(),
            "15:00".to_string(),
            "18:00".to_string(),
            "19:00".to_string(),
        ];
        assert_eq!(
            iqamah_minutes(&resolve_iqamah_day(&early_adhan, &negative_iqamah).unwrap())[0],
            5
        );

        let too_early_adhan = [
            "00:02".to_string(),
            "06:00".to_string(),
            "12:00".to_string(),
            "15:00".to_string(),
            "18:00".to_string(),
            "19:00".to_string(),
        ];
        assert_eq!(
            resolve_iqamah_day(&too_early_adhan, &negative_iqamah),
            Err(DecodeError::FormatChanged)
        );
    }

    #[test]
    fn decodes_against_the_mosque_local_date_across_new_year() {
        // 2026-12-31T23:30Z is already 2027-01-01 in Paris (UTC+1).
        let payload = payload_with_rows(0, 1, &TODAY_ADHAN, &TODAY_IQAMAH);
        let html = page_for_json(&payload);
        let fetched_at: jiff::Timestamp = "2026-12-31T23:30:00Z".parse().unwrap();
        let cache = decode_page(&html, SAVED_URL, fetched_at).expect("decoded");
        assert_eq!(cache.year, 2027);
        assert_eq!(cache.fetched_on, "2027-01-01");
    }

    #[test]
    fn extracts_coordinates_only_from_script_assignments() {
        let payload = encode_payload(&valid_payload().to_string(), SCREEN_KEY);
        let decoys = r#"
        <!-- <script>let latitude = 99; let longitude = 99;</script> -->
        <script>
          var line_comment = 1; // let latitude = 15;
          /* let longitude = 16; */
          var strings = ["let latitude = 12;", 'var longitude = 13;', `const latitude = 14;`];
          let latitude = 48.8566;
          var longitude = 2.3522;
        </script>
        let latitude = 77;
        let longitude = 77;
        "#;
        let html = page_with_payload(&payload, decoys);
        let cache = decode_page(&html, SAVED_URL, fetched_at()).expect("decoded");
        assert_eq!(cache.latitude, Some(48.8566));
        assert_eq!(cache.longitude, Some(2.3522));

        let repeated = page_with_payload(
            &payload,
            r#"<h1>Mosque</h1><script>let latitude = 48.8566; let longitude = 2.3522;</script><script>const latitude = 48.8566; const longitude = 2.3522;</script>"#,
        );
        assert!(decode_page(&repeated, SAVED_URL, fetched_at()).is_ok());

        let conflicting = page_with_payload(
            &payload,
            r#"<h1>Mosque</h1><script>let latitude = 48.8566; let longitude = 2.3522;</script><script>let latitude = 49.0;</script>"#,
        );
        assert_eq!(
            decode_page(&conflicting, SAVED_URL, fetched_at()),
            Err(DecodeError::FormatChanged)
        );

        let missing = page_with_payload(
            &payload,
            "<h1>Mosque</h1><script>let latitude = 48.8566;</script>",
        );
        assert_eq!(
            decode_page(&missing, SAVED_URL, fetched_at()),
            Err(DecodeError::FormatChanged)
        );

        let out_of_range = page_with_payload(
            &payload,
            "<h1>Mosque</h1><script>let latitude = 90.1; let longitude = 2.3522;</script>",
        );
        assert_eq!(
            decode_page(&out_of_range, SAVED_URL, fetched_at()),
            Err(DecodeError::FormatChanged)
        );

        let infinite = page_with_payload(
            &payload,
            "<h1>Mosque</h1><script>let latitude = 1e400; let longitude = 2.3522;</script>",
        );
        assert_eq!(
            decode_page(&infinite, SAVED_URL, fetched_at()),
            Err(DecodeError::FormatChanged)
        );

        let no_semicolon = page_with_payload(
            &payload,
            "<h1>Mosque</h1><script>let latitude = 48.8566 let longitude = 2.3522;</script>",
        );
        assert_eq!(
            decode_page(&no_semicolon, SAVED_URL, fetched_at()),
            Err(DecodeError::FormatChanged)
        );
    }

    // Encoded once in the Mawaqit screen-payload wire format. Keeping the bytes
    // literal catches an accidental change to the key or codec that the test
    // encoder, which shares the production key, would otherwise mirror.
    const FROZEN_ENCODED_PAYLOAD: &str = "AAECAwQFBgcICQoLDA0ODxAQOBNRFjxRBCwQSQVCA29MEmxJGnNLEm5CBGNCFmUVFh4gDxEILxkeIx4IIxUFYQZXYgg8fQBZeAlJbRVJeVlRAWtQEVFjB19tAlFyG092DV9wEEt9AVh4CUltFUl4VlEBa1BgDg8ZRzdDEjNYPSJbCi5WBi0SVRlCBGNCFmUVFh4gDxEILxkeIx4IIxUFPhsUPR4cIhwUPxUCbQhTa1QwEHBDDVF+F1RtCENuG1JhHF51EEt9G15yG1VtC1tzXlsQBg9gX3BfEDNHEnwDXHIEVXACRXMSBTdUDC4KSXNMWgZhQg1RLw==";

    #[test]
    fn decodes_a_frozen_payload_known_answer() {
        let html = format!(
            r#"<html><body><h1>Frozen &amp; Mosque</h1><script>let latitude = 48.8566; let longitude = 2.3522;</script><script type="application/octet-stream" id="screen-payload">{FROZEN_ENCODED_PAYLOAD}</script></body></html>"#
        );
        let cache = decode_page(&html, SAVED_URL, fetched_at()).expect("frozen payload decodes");
        assert_eq!(cache.url, SAVED_URL);
        assert_eq!(cache.mosque_name.as_deref(), Some("Frozen & Mosque"));
        assert_eq!(cache.timezone.as_deref(), Some("Europe/Paris"));
        assert_eq!(cache.latitude, Some(48.8566));
        assert_eq!(cache.longitude, Some(2.3522));
        assert_eq!(cache.year, 2026);
        assert_eq!(cache.fetched_on, "2026-12-18");
        assert_eq!(cache.months.len(), 12);
        assert_eq!(
            cache.months[11].get(&18),
            Some(&[
                "06:00".to_string(),
                "07:30".to_string(),
                "12:30".to_string(),
                "15:00".to_string(),
                "17:00".to_string(),
                "18:30".to_string(),
            ])
        );
        assert_eq!(
            cache.iqamah_months[11].get(&18),
            Some(&[
                IqamahTime {
                    clock: "06:10".to_string(),
                    day_offset: 0,
                },
                IqamahTime {
                    clock: "13:00".to_string(),
                    day_offset: 0,
                },
                IqamahTime {
                    clock: "15:15".to_string(),
                    day_offset: 0,
                },
                IqamahTime {
                    clock: "17:10".to_string(),
                    day_offset: 0,
                },
                IqamahTime {
                    clock: "20:00".to_string(),
                    day_offset: 0,
                },
            ])
        );
        assert_eq!(
            cache.jumuah_times,
            vec!["13:00".to_string(), "14:00".to_string()]
        );
    }

    #[test]
    fn seven_mosque_schedule_matrix_matches_known_day_one_values() {
        struct Fixture {
            mosque_name: &'static str,
            h1: &'static str,
            latitude: f64,
            longitude: f64,
            timezone: &'static str,
            adhan: [&'static str; 6],
            iqamah: [&'static str; 5],
            resolved: [u16; 5],
            jumuah: &'static [&'static str],
        }
        let fixtures = [
            Fixture {
                mosque_name: "ISGC - Chattanooga",
                h1: "ISGC - Chattanooga",
                latitude: 35.048553,
                longitude: -85.146509,
                timezone: "America/New_York",
                adhan: ["06:34", "07:49", "12:44", "15:21", "17:40", "18:55"],
                iqamah: ["+10", "13:00", "+15", "+10", "20:00"],
                resolved: [404, 780, 936, 1070, 1200],
                jumuah: &["13:00", "14:00"],
            },
            Fixture {
                mosque_name: "Maryam Center",
                h1: "Maryam Center",
                latitude: 38.3684744,
                longitude: -77.5256896,
                timezone: "America/New_York",
                adhan: ["05:52", "07:27", "12:14", "15:21", "17:04", "18:35"],
                iqamah: ["06:15", "13:30", "15:30", "17:05", "19:00"],
                resolved: [375, 810, 930, 1025, 1140],
                jumuah: &["12:30", "13:30"],
            },
            Fixture {
                mosque_name: "AMCC - Longwood",
                h1: "<img src=\"logo.png\"/>AMCC - Longwood",
                latitude: 28.6950793,
                longitude: -81.3496096,
                timezone: "America/New_York",
                adhan: ["06:09", "07:18", "12:29", "16:03", "17:40", "18:50"],
                iqamah: ["06:40", "13:30", "16:13", "17:50", "19:10"],
                resolved: [400, 810, 973, 1070, 1150],
                jumuah: &["13:30", "14:40"],
            },
            Fixture {
                mosque_name: "Mosquée Al-Salam - Malesherbes",
                h1: "Mosquée Al-Salam - Malesherbes",
                latitude: 48.293501288657,
                longitude: 2.4012851715088,
                timezone: "Europe/Paris",
                adhan: ["07:06", "08:41", "13:05", "14:49", "17:10", "19:00"],
                iqamah: ["+10", "+10", "+10", "+5", "+10"],
                resolved: [436, 795, 899, 1035, 1150],
                jumuah: &["13:00"],
            },
            Fixture {
                mosque_name: "Aisha Center",
                h1: "Aisha Center",
                latitude: 28.5106,
                longitude: -81.1976,
                timezone: "America/New_York",
                adhan: ["06:08", "07:17", "12:29", "15:21", "17:40", "18:49"],
                iqamah: ["+30", "13:40", "16:00", "+10", "+15"],
                resolved: [398, 820, 960, 1070, 1144],
                jumuah: &["13:40", "14:40"],
            },
            Fixture {
                mosque_name: "Madinatul Uloom",
                h1: "Madinatul Uloom",
                latitude: 38.6773488,
                longitude: -77.2688376,
                timezone: "America/New_York",
                adhan: ["05:53", "07:27", "12:14", "15:19", "17:02", "18:34"],
                iqamah: ["07:30", "14:30", "16:30", "18:01", "20:30"],
                resolved: [450, 870, 990, 1081, 1230],
                jumuah: &["12:15", "13:15", "14:10"],
            },
            Fixture {
                mosque_name: "Manassas Muslim Association",
                h1: "Manassas Muslim Association",
                latitude: 38.7610124,
                longitude: -77.4524416,
                timezone: "America/New_York",
                adhan: ["05:53", "07:28", "12:13", "15:19", "17:02", "18:34"],
                iqamah: ["06:30", "13:30", "15:45", "17:02", "19:45"],
                resolved: [390, 810, 945, 1022, 1185],
                jumuah: &["12:30", "13:30", "14:30"],
            },
        ];

        for fixture in fixtures {
            let payload_json = json!({
                "calendar": [
                    { "1": fixture.adhan },
                    {}, {}, {}, {}, {}, {}, {}, {}, {}, {}, {}
                ],
                "iqamaCalendar": [
                    { "1": fixture.iqamah },
                    {}, {}, {}, {}, {}, {}, {}, {}, {}, {}, {}
                ],
                "jumua": fixture.jumuah.first().copied(),
                "jumua2": fixture.jumuah.get(1).copied(),
                "jumua3": fixture.jumuah.get(2).copied(),
            });
            let encoded = encode_payload(&payload_json.to_string(), SCREEN_KEY);
            let html = page_with_payload(
                &encoded,
                &format!(
                    r#"<h1>{}</h1><script>var latitude = {}; var longitude = {};</script>"#,
                    fixture.h1, fixture.latitude, fixture.longitude
                ),
            );
            let fetched_at: jiff::Timestamp = "2026-01-01T12:00:00Z".parse().unwrap();
            let cache = decode_page(&html, SAVED_URL, fetched_at).expect(fixture.mosque_name);
            assert_eq!(cache.mosque_name.as_deref(), Some(fixture.mosque_name));
            assert_eq!(cache.timezone.as_deref(), Some(fixture.timezone));
            assert_eq!(cache.year, 2026);
            assert_eq!(cache.fetched_on, "2026-01-01");
            assert_eq!(
                cache.months[0].get(&1),
                Some(&fixture.adhan.map(str::to_string))
            );

            let parsed: ScreenPayload =
                serde_json::from_value(payload_json).expect("fixture payload");
            assert_eq!(
                parse_jumuah(&parsed).unwrap(),
                fixture
                    .jumuah
                    .iter()
                    .map(|time| time.to_string())
                    .collect::<Vec<_>>()
            );
            let adhan = fixture.adhan.map(str::to_string);
            let iqamah = fixture.iqamah.map(str::to_string);
            assert_eq!(
                iqamah_minutes(&resolve_iqamah_day(&adhan, &iqamah).unwrap()),
                fixture.resolved,
                "{}",
                fixture.mosque_name
            );
        }
    }
}
