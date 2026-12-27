//! AutoMix tuning plus AudioMuse-AI recommendations for Nori's automatic queue refill.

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
// Nori Choice values are zero-based option indexes, as defined by Row::choice.
const ENGINE_SIMILAR: u32 = 0;
const ENGINE_LYRICS: u32 = 1;
const ENGINE_HYPERBOLIC: u32 = 2;
const ENGINE_DCLAP: u32 = 3;
const ENGINE_ALCHEMY: u32 = 4;
const MAX_TRACKS_PER_MIX: u32 = 20;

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

    let engine = choice_setting("engine", ENGINE_SIMILAR);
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

    extract_track_ids(response, count, seed_id)
}

fn extract_track_ids(response: serde_json::Value, count: u32, seed_id: &str) -> Option<Vec<String>> {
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
        let Some(id) = id.filter(|id| !id.is_empty() && id != seed_id) else {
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
        if !switch_setting("audiomuse_enabled", true)
            || !matches!(settings::effective("autoMix"), Some(Value::Choice(mode)) if mode > 0)
        {
            return None;
        }

        let now = session::now();
        if now.shuffle {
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

        // Keep each AudioMuse recommendation batch bounded, even if Nori requests more.
        let count = count.min(MAX_TRACKS_PER_MIX);
        if count == 0 {
            return None;
        }

        let tracks = recommendations(&seed_id, count)?;
        let selected: Vec<String> = tracks.into_iter().take(count as usize).collect();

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
            ENGINE_SIMILAR,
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
    fn engine_choices_follow_noris_zero_based_choice_indexes() {
        assert_eq!(ENGINE_SIMILAR, 0);
        assert_eq!(ENGINE_LYRICS, 1);
        assert_eq!(ENGINE_HYPERBOLIC, 2);
        assert_eq!(ENGINE_DCLAP, 3);
        assert_eq!(ENGINE_ALCHEMY, 4);
        assert_eq!(choice_setting("engine", ENGINE_SIMILAR), ENGINE_SIMILAR);
    }

    #[test]
    fn mix_recommendations_are_capped_at_twenty_tracks() {
        assert_eq!(100_u32.min(MAX_TRACKS_PER_MIX), 20);
        assert_eq!(20_u32.min(MAX_TRACKS_PER_MIX), 20);
        assert_eq!(8_u32.min(MAX_TRACKS_PER_MIX), 8);
    }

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
                {"item_id": "seed"},
                {"item_id": "track-a"},
                {"item_id": "track-a"},
                {"item_id": "track-b"}
            ]
        });
        assert_eq!(
            extract_track_ids(response, 2, "seed"),
            Some(vec!["track-a".to_string(), "track-b".to_string()])
        );
    }

    #[test]
    fn tuning_rows_keep_their_original_override_behavior() {
        match laid("tempo", &Value::Choice(3)) {
            Some(("autoMix.tempoPct", Some(Value::Level(value)))) => {
                assert!((value - 4.0).abs() < f64::EPSILON);
            }
            _ => panic!("tempo choice should map to a 4.0 percentage override"),
        }

        match laid("beat_match", &Value::Switch(false)) {
            Some(("autoMix.beatMatch", Some(Value::Switch(false)))) => {}
            _ => panic!("disabled beat matching should set the false override"),
        }

        match laid("keep_pitch", &Value::Switch(true)) {
            Some(("autoMix.keepPitch", None)) => {}
            _ => panic!("enabled keep-pitch should clear the override"),
        }
    }
}
