//! AutoMix tuning plus AudioMuse-AI recommendations for Nori's automatic queue refill.

use std::collections::HashSet;

use nori_plugin_sdk::http::{Method, Request};
use nori_plugin_sdk::types::{Header, Song, Value};
use nori_plugin_sdk::{rows, session, settings, Category, Deciders, Lifecycle, Manifest, Permission, Row, RowKind};

const TEMPOS: [f64; 7] = [0.0, 2.0, 4.0, 6.0, 8.0, 10.0, 12.0];
const PARTS: [(&str, &str); 4] = [
    ("beat_match", "autoMix.beatMatch"),
    ("bass_swap", "autoMix.bassSwap"),
    ("filters", "autoMix.filters"),
    ("keep_pitch", "autoMix.keepPitch"),
];
const DEFAULT_API_URL: &str = "http://192.168.1.9:8007";
const ENGINE_SIMILAR: u32 = 0;
const ENGINE_LYRICS: u32 = 1;
const ENGINE_HYPERBOLIC: u32 = 2;
const ENGINE_DCLAP: u32 = 3;
const ENGINE_ALCHEMY: u32 = 4;

#[derive(Default)]
struct MixTuning;

fn laid(row: &str, value: &Value) -> Option<(&'static str, Option<Value>)> {
    match (row, value) {
        ("longest", Value::Level(s)) => {
            Some(("autoMix.longestSec", (*s >= 1.0).then_some(Value::Level(*s))))
        }
        ("tempo", Value::Choice(i)) => Some((
            "autoMix.tempoPct",
            (*i as usize)
                .checked_sub(1)
                .and_then(|t| TEMPOS.get(t))
                .map(|p| Value::Level(*p)),
        )),
        (row, Value::Switch(on)) => PARTS
            .iter()
            .find(|(r, _)| *r == row)
            .map(|(_, key)| (*key, (!on).then_some(Value::Switch(false)))),
        _ => None,
    }
}

fn follow(row: &str, value: &Value) {
    match laid(row, value) {
        Some((key, Some(v))) => {
            let _ = settings::override_(&[(key.to_string(), v)]);
        }
        Some((key, None)) => settings::clear(&[key.to_string()]),
        None => {}
    }
}

fn text_setting(row: &str) -> Option<String> {
    match rows::get(row) {
        Some(Value::Text(value)) => Some(value),
        _ => None,
    }
}

fn choice_setting(row: &str, default: u32) -> u32 {
    match rows::get(row) {
        Some(Value::Choice(value)) => value,
        _ => default,
    }
}

fn level_setting(row: &str, default: f64) -> f64 {
    match rows::get(row) {
        Some(Value::Level(value)) if value.is_finite() => value,
        _ => default,
    }
}

fn switch_setting(row: &str, default: bool) -> bool {
    match rows::get(row) {
        Some(Value::Switch(value)) => value,
        _ => default,
    }
}

fn api_base() -> String {
    text_setting("api_url")
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| DEFAULT_API_URL.to_string())
        .trim()
        .trim_end_matches('/')
        .to_string()
}

fn auth_headers(json: bool) -> Vec<Header> {
    let mut headers = vec![Header {
        name: "Accept".into(),
        value: "application/json".into(),
    }];
    if json {
        headers.push(Header {
            name: "Content-Type".into(),
            value: "application/json".into(),
        });
    }
    if let Some(token) = text_setting("api_token").filter(|s| !s.trim().is_empty()) {
        headers.push(Header {
            name: "Authorization".into(),
            value: format!("Bearer {}", token.trim()),
        });
    }
    headers
}

fn query_escape(value: &str) -> String {
    let mut out = String::new();
    for byte in value.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.' | b'~') {
            out.push(byte as char);
        } else {
            use std::fmt::Write;
            let _ = write!(out, "%{byte:02X}");
        }
    }
    out
}

fn server_parameter() -> Option<(&'static str, String)> {
    text_setting("server")
        .filter(|s| !s.trim().is_empty())
        .map(|s| ("server", s.trim().to_string()))
}

fn fetch_json(method: Method, url: String, body: Option<Vec<u8>>) -> Option<serde_json::Value> {
    let response = nori_plugin_sdk::http::fetch(&Request {
        method,
        url,
        headers: auth_headers(body.is_some()),
        body,
        timeout_ms: Some(8_000),
    })
    .ok()?;

    if !(200..300).contains(&response.status) {
        return None;
    }
    serde_json::from_slice(&response.body).ok()
}

fn recommendations(seed_id: &str, count: u32) -> Option<Vec<String>> {
    if seed_id.is_empty() || count == 0 {
        return None;
    }

    let engine = choice_setting("engine", ENGINE_LYRICS);
    let base = api_base();
    let server = server_parameter();

    let response = match engine {
        ENGINE_SIMILAR => {
            let mut query = format!(
                "item_id={}&n={}&eliminate_duplicates={}&radius_similarity={}",
                query_escape(seed_id),
                count,
                switch_setting("eliminate_duplicates", true),
                switch_setting("radius_similarity", true),
            );
            if let Some((key, value)) = server {
                query.push('&');
                query.push_str(key);
                query.push('=');
                query.push_str(&query_escape(&value));
            }
            fetch_json(Method::Get, format!("{base}/api/similar_tracks?{query}"), None)?
        }
        ENGINE_LYRICS => {
            let mut payload = serde_json::json!({
                "item_id": seed_id,
                "limit": count.saturating_add(1),
            });
            if let Some((key, value)) = server {
                payload[key] = serde_json::Value::String(value);
            }
            fetch_json(
                Method::Post,
                format!("{base}/api/sem_grove/search"),
                Some(serde_json::to_vec(&payload).ok()?),
            )?
        }
        ENGINE_HYPERBOLIC => {
            let mut payload = serde_json::json!({"item_id": seed_id, "limit": count});
            if let Some((key, value)) = server {
                payload[key] = serde_json::Value::String(value);
            }
            fetch_json(
                Method::Post,
                format!("{base}/api/hyperbolic/similar"),
                Some(serde_json::to_vec(&payload).ok()?),
            )?
        }
        ENGINE_DCLAP => {
            let mut payload = serde_json::json!({
                "item_id": seed_id,
                "limit": count,
                "eliminate_duplicates": switch_setting("eliminate_duplicates", true),
            });
            if let Some((key, value)) = server {
                payload[key] = serde_json::Value::String(value);
            }
            fetch_json(
                Method::Post,
                format!("{base}/api/clap/search_by_song"),
                Some(serde_json::to_vec(&payload).ok()?),
            )?
        }
        ENGINE_ALCHEMY => {
            let mut payload = serde_json::json!({
                "items": [{"id": seed_id, "op": "ADD"}],
                "n": count,
                "temperature": level_setting("alchemy_temp", 1.0).clamp(0.0, 10.0),
            });
            if let Some((key, value)) = server {
                payload[key] = serde_json::Value::String(value);
            }
            fetch_json(
                Method::Post,
                format!("{base}/api/alchemy"),
                Some(serde_json::to_vec(&payload).ok()?),
            )?
        }
        _ => return None,
    };

    extract_track_ids(response, count)
}

fn extract_track_ids(response: serde_json::Value, count: u32) -> Option<Vec<String>> {
    let tracks = response
        .as_array()
        .or_else(|| response.get("results").and_then(serde_json::Value::as_array))?;

    let mut ids = Vec::with_capacity(count as usize);
    for track in tracks {
        if track
            .get("is_seed")
            .and_then(serde_json::Value::as_bool)
            .unwrap_or(false)
        {
            continue;
        }
        let id = track.get("item_id").and_then(|value| {
            value.as_str().map(str::to_string).or_else(|| {
                value.as_u64().map(|number| number.to_string())
            })
        });
        let Some(id) = id.filter(|id| !id.is_empty()) else {
            continue;
        };
        if !ids.contains(&id) {
            ids.push(id);
        }
        if ids.len() >= count as usize {
            break;
        }
    }

    (!ids.is_empty()).then_some(ids)
}

impl Lifecycle for MixTuning {
    fn start(&mut self) {
        for row in ["longest", "tempo"]
            .into_iter()
            .chain(PARTS.iter().map(|(row, _)| *row))
        {
            if let Some(value) = rows::get(row) {
                follow(row, &value);
            }
        }
    }

    fn changed(&mut self, row: String, value: Value) {
        follow(&row, &value);
    }
}

impl Deciders for MixTuning {
    fn autofill(
        &mut self,
        queue_tail: Vec<Song>,
        _nori: Vec<String>,
        count: u32,
    ) -> Option<Vec<String>> {
        if !switch_setting("audiomuse_enabled", true) {
            return None;
        }

        let profile = session::current_profile()?;
        if profile.kind != "subsonic" {
            return None;
        }

        let seed = queue_tail.last()?;
        if seed.external {
            return None;
        }
        let seed_id = seed.id.clone();

        let queue_length = session::queue_length();
        let mut queue_start = 0;
        let mut already_queued = HashSet::new();
        while queue_start < queue_length {
            let requested = queue_length.saturating_sub(queue_start).min(500);
            let page = session::queue(queue_start, requested);
            if page.is_empty() {
                break;
            }
            queue_start += page.len() as u32;
            already_queued.extend(page.into_iter().map(|song| song.id));
        }
        already_queued.extend(queue_tail.into_iter().map(|song| song.id));

        let tracks = recommendations(&seed_id, count)?;
        let selected: Vec<String> = tracks
            .into_iter()
            .filter(|id| !already_queued.contains(id))
            .take(count as usize)
            .collect();

        if selected.is_empty() {
            None
        } else {
            Some(selected)
        }
    }
}

const MANIFEST: Manifest = Manifest {
    net: &["lan"],
    permissions: &[Permission::PlaybackRead],
    overrides: &[
        "autoMix.longestSec",
        "autoMix.tempoPct",
        "autoMix.beatMatch",
        "autoMix.bassSwap",
        "autoMix.filters",
        "autoMix.keepPitch",
    ],
    rows: &[
        Row::new("note", RowKind::Note),
        Row::level("longest", 0.0, 40.0, 1.0, 0.0)
            .unit("seconds")
            .hint("longest_hint"),
        Row::choice("tempo", &["style", "t0", "t2", "t4", "t6", "t8", "t10", "t12"], 0),
        Row::switch("beat_match", true),
        Row::switch("bass_swap", true),
        Row::switch("filters", true),
        Row::switch("keep_pitch", true),
        Row::new("audio_section", RowKind::Section),
        Row::switch("audiomuse_enabled", true),
        Row::choice(
            "engine",
            &["similar_song", "lyrics_by_song", "hyperbolic", "dclap", "song_alchemy"],
            ENGINE_LYRICS,
        ),
        Row::level("alchemy_temp", 0.0, 10.0, 0.1, 1.0).hint("alchemy_hint"),
        Row::switch("eliminate_duplicates", true).hint("duplicates_hint"),
        Row::switch("radius_similarity", true).hint("radius_hint"),
        Row::new("api_url", RowKind::Text).hint("api_url_hint"),
        Row::new("api_token", RowKind::Secret).hint("api_token_hint"),
        Row::new("server", RowKind::Text).hint("server_hint"),
    ],
    category: Category::Playback,
    ..Manifest::new("fm.nori.mix-tuning")
};

nori_plugin_sdk::plugin!(MixTuning, MANIFEST, lifecycle, deciders);

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn api_query_escapes_non_url_characters() {
        assert_eq!(query_escape("track 1/2"), "track%201%2F2");
        assert_eq!(query_escape("abc-_.~"), "abc-_.~");
    }

    #[test]
    fn response_parser_skips_seed_and_duplicate_tracks() {
        let response = serde_json::json!({
            "results": [
                {"item_id": "seed", "is_seed": true},
                {"item_id": "track-a"},
                {"item_id": "track-a"},
                {"item_id": "track-b"}
            ]
        });
        assert_eq!(
            extract_track_ids(response, 2),
            Some(vec!["track-a".to_string(), "track-b".to_string()])
        );
    }

    #[test]
    fn tuning_rows_keep_their_original_override_behavior() {
        assert_eq!(
            laid("tempo", &Value::Choice(4)),
            Some(("autoMix.tempoPct", Some(Value::Level(4.0))))
        );
        assert_eq!(
            laid("beat_match", &Value::Switch(false)),
            Some(("autoMix.beatMatch", Some(Value::Switch(false))))
        );
        assert_eq!(
            laid("keep_pitch", &Value::Switch(true)),
            Some(("autoMix.keepPitch", None))
        );
    }
}
