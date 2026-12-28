//! AudioMuse-AI recommendations and Smart Fade for Nori AutoMix.

use std::collections::{HashMap, HashSet};

use nori_plugin_sdk::automix::{Analysis, Transition};
use nori_plugin_sdk::http::{Method, Request};
use nori_plugin_sdk::types::{Header, Item, Song, Value};
use nori_plugin_sdk::{notices, rows, session, settings, Automix, Category, Deciders, Glyph, ItemKind, Lifecycle, Manifest, MenuAction, Permission, Row, RowKind, Slots};

const ENGINE_SIMILAR: u32 = 0;
const ENGINE_LYRICS: u32 = 1;
const ENGINE_HYPERBOLIC: u32 = 2;
const ENGINE_DCLAP: u32 = 3;
const ENGINE_ALCHEMY: u32 = 4;
const DEFAULT_TRACKS_PER_MIX: u32 = 20;
const MAX_TRACKS_PER_MIX: u32 = 100;
const MENU_CREATE_AUTOMIX: &str = "create_audiomuse_mix";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct SmartFadeCue {
    out_end_ms: u32,
    in_start_ms: u32,
}

fn smart_fade_points(cue: SmartFadeCue, duration_ms: u32) -> (u32, u32) {
    (cue.out_end_ms.saturating_sub(duration_ms), cue.in_start_ms)
}

#[derive(Default)]
struct AudioMuseMix {
    smart_fade_cues: HashMap<(String, String), SmartFadeCue>,
    mix_generation: u64,
    last_orders: HashMap<String, Vec<String>>,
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

/// Nori 1.4.0-beta.2 exposes named settings as text through the plugin host.
/// In particular, autoMix is returned as "OFF", "SMOOTH" or "DJ", not Choice.
fn automix_enabled(value: Option<Value>) -> bool {
    match value {
        Some(Value::Choice(mode)) => mode > 0,
        Some(Value::Text(mode)) => {
            mode.eq_ignore_ascii_case("SMOOTH") || mode.eq_ignore_ascii_case("DJ")
        }
        _ => false,
    }
}

// Diagnostics stay out of the plugin settings and user-facing log.
fn diagnostic_info(_: &str) {}
fn diagnostic_warn(_: &str) {}

fn engine_name(engine: u32) -> &'static str {
    match engine {
        ENGINE_SIMILAR => "Similar Song",
        ENGINE_LYRICS => "Lyrics by song",
        ENGINE_HYPERBOLIC => "Hyperbolic Similarity",
        ENGINE_DCLAP => "DCLAP",
        ENGINE_ALCHEMY => "Song Alchemy",
        _ => "Unknown",
    }
}

fn normalize_api_base(value: String) -> Option<String> {
    let base = value.trim().trim_end_matches('/').to_string();
    (base.starts_with("http://") || base.starts_with("https://")).then_some(base)
}

fn api_base_for(row: &str) -> Option<String> {
    text_setting(row).and_then(normalize_api_base)
}

fn api_bases() -> Vec<String> {
    let mut bases = Vec::new();
    for row in ["api_url", "api_url_secondary"] {
        if let Some(base) = api_base_for(row) {
            if !bases.contains(&base) {
                bases.push(base);
            }
        }
    }
    bases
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

fn fetch_json(method: Method, path: String, body: Option<Vec<u8>>) -> Option<serde_json::Value> {
    let bases = api_bases();
    if bases.is_empty() {
        diagnostic_warn(&format!("AudioMuse request skipped: no valid server address configured; endpoint={path}"));
        return None;
    }

    for (index, base) in bases.iter().enumerate() {
        let server_label = if index == 0 { "primary" } else { "secondary" };
        diagnostic_info(&format!(
            "AudioMuse HTTP request: server={server_label} address={base} endpoint={path} method={}",
            if matches!(method, Method::Get) { "GET" } else { "POST" }
        ));

        let response = nori_plugin_sdk::http::fetch(&Request {
            method,
            url: format!("{base}{path}"),
            headers: auth_headers(body.is_some()),
            body: body.clone(),
            timeout_ms: Some(8_000),
        });

        let response = match response {
            Ok(response) => response,
            Err(error) => {
                diagnostic_warn(&format!(
                    "AudioMuse transport failure: server={server_label} endpoint={path} kind={:?} detail={}",
                    error.kind, error.detail
                ));
                continue;
            }
        };

        diagnostic_info(&format!(
            "AudioMuse HTTP response: server={server_label} endpoint={path} status={} body_bytes={}",
            response.status,
            response.body.len()
        ));

        if !(200..300).contains(&response.status) {
            diagnostic_warn(&format!(
                "AudioMuse request rejected: server={server_label} endpoint={path} HTTP {}; trying next configured server if available",
                response.status
            ));
            continue;
        }

        match serde_json::from_slice(&response.body) {
            Ok(json) => {
                diagnostic_info(&format!(
                    "AudioMuse JSON accepted: server={server_label} endpoint={path}"
                ));
                return Some(json);
            }
            Err(error) => {
                diagnostic_warn(&format!(
                    "AudioMuse invalid JSON: server={server_label} endpoint={path} parse_error={error}; trying next configured server if available"
                ));
            }
        }
    }

    diagnostic_warn(&format!(
        "AudioMuse request failed on all configured servers: endpoint={path}; Nori native refill will be retained"
    ));
    None
}

fn set_connection_status(row: &str, words: &str, args: &[String]) {
    rows::set_status(row, words, args);
}

fn test_connection(setting: &str, status_row: &str) {
    let server_label = if setting == "api_url" { "primary" } else { "secondary" };
    let Some(base) = api_base_for(setting) else {
        diagnostic_warn(&format!("Connection test: {server_label} server has no valid HTTP(S) address."));
        set_connection_status(status_row, "connection_not_configured", &[]);
        return;
    };

    diagnostic_info(&format!(
        "Connection test started: server={server_label} address={base} endpoint=/api/active_tasks"
    ));

    let result = nori_plugin_sdk::http::fetch(&Request {
        method: Method::Get,
        url: format!("{base}/api/active_tasks"),
        headers: auth_headers(false),
        body: None,
        timeout_ms: Some(8_000),
    });

    match result {
        Ok(response) if (200..300).contains(&response.status) => {
            match serde_json::from_slice::<serde_json::Value>(&response.body) {
                Ok(value) => {
                    diagnostic_info(&format!(
                        "Connection test passed: server={server_label} HTTP {} JSON={} body_bytes={}",
                        response.status,
                        if value.is_array() { "array" } else if value.is_object() { "object" } else { "scalar" },
                        response.body.len()
                    ));
                    set_connection_status(status_row, "connection_ok", &[response.status.to_string()]);
                }
                Err(error) => {
                    diagnostic_warn(&format!(
                        "Connection test received invalid JSON: server={server_label} HTTP {} parse_error={error}",
                        response.status
                    ));
                    set_connection_status(status_row, "connection_invalid_json", &[]);
                }
            }
        }
        Ok(response) if response.status == 401 || response.status == 403 => {
            diagnostic_warn(&format!(
                "Connection test authentication rejected: server={server_label} HTTP {}. Check API Key and AudioMuse authentication settings.",
                response.status
            ));
            set_connection_status(status_row, "connection_unauthorized", &[response.status.to_string()]);
        }
        Ok(response) => {
            diagnostic_warn(&format!(
                "Connection test received HTTP error: server={server_label} HTTP {} body_bytes={}",
                response.status, response.body.len()
            ));
            set_connection_status(
                status_row,
                "connection_http_error",
                &[response.status.to_string()],
            );
        }
        Err(error) => {
            diagnostic_warn(&format!(
                "Connection test transport failure: server={server_label} kind={:?} detail={}",
                error.kind, error.detail
            ));
            set_connection_status(
                status_row,
                "connection_transport_error",
                &[format!("{:?}", error.kind)],
            );
        }
    }
}

fn test_selected_engine() {
    let engine = choice_setting("engine", ENGINE_SIMILAR);
    diagnostic_info(&format!(
        "Selected-engine test started: engine={} ({})",
        engine,
        engine_name(engine)
    ));

    let Some(profile) = session::current_profile() else {
        set_connection_status("engine_status", "engine_test_no_profile", &[]);
        diagnostic_warn("Selected-engine test stopped: no active music profile.");
        return;
    };
    if profile.kind != "subsonic" {
        set_connection_status("engine_status", "engine_test_wrong_profile", &[profile.kind.clone()]);
        diagnostic_warn(&format!(
            "Selected-engine test stopped: active profile kind={} (requires Subsonic/Navidrome).",
            profile.kind
        ));
        return;
    }

    let now = session::now();
    let Some(seed) = now.song else {
        set_connection_status("engine_status", "engine_test_no_song", &[]);
        diagnostic_warn("Selected-engine test stopped: no current song. Start a track from the Navidrome/Subsonic profile and retry.");
        return;
    };

    diagnostic_info(&format!(
        "Selected-engine test using current song as seed; engine={} ({}) requested_recommendations=1",
        engine,
        engine_name(engine)
    ));

    match recommendations(&seed.id, 1) {
        Some(ids) => {
            diagnostic_info(&format!(
                "Selected-engine test passed: engine={} returned_usable_track_ids={}",
                engine_name(engine),
                ids.len()
            ));
            set_connection_status("engine_status", "engine_test_ok", &[ids.len().to_string()]);
        }
        None => {
            diagnostic_warn(&format!(
                "Selected-engine test failed or returned no usable tracks: engine={}. Check the preceding HTTP/JSON diagnostics and whether this engine's index is available.",
                engine_name(engine)
            ));
            set_connection_status("engine_status", "engine_test_failed", &[]);
        }
    }
}

fn configured_mix_size(configured_count: f64) -> u32 {
    let configured = if configured_count.is_finite() {
        configured_count.round() as u32
    } else {
        DEFAULT_TRACKS_PER_MIX
    };
    configured.clamp(1, MAX_TRACKS_PER_MIX)
}

fn mix_recommendation_count(total_songs: u32) -> u32 {
    total_songs.saturating_sub(1)
}

fn mix_limit(nori_count: u32, configured_count: f64) -> u32 {
    let configured = if configured_count.is_finite() {
        configured_count.round() as u32
    } else {
        DEFAULT_TRACKS_PER_MIX
    };
    nori_count.min(configured.clamp(1, MAX_TRACKS_PER_MIX))
}

/// Shuffles only the recommendations; the seed song is managed separately and stays first.
/// A per-plugin generation counter makes repeated requests for the same seed produce
/// a new order, while the previous-order check guarantees no immediate repeat.
fn shuffle_recommendations(
    seed_id: &str,
    mut tracks: Vec<String>,
    generation: u64,
    previous: Option<&[String]>,
) -> Vec<String> {
    if tracks.len() < 2 {
        return tracks;
    }

    // FNV-1a mixes the seed ID with the invocation counter to initialize xorshift64.
    let mut state = 0xcbf29ce484222325_u64 ^ generation;
    for byte in seed_id.bytes() {
        state ^= byte as u64;
        state = state.wrapping_mul(0x100000001b3);
    }
    if state == 0 {
        state = 0x9e3779b97f4a7c15;
    }

    for index in (1..tracks.len()).rev() {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        let other = (state % (index as u64 + 1)) as usize;
        tracks.swap(index, other);
    }

    if previous.is_some_and(|old| old == tracks.as_slice()) {
        tracks.rotate_left(1);
    }
    tracks
}

fn recommendations(seed_id: &str, count: u32) -> Option<Vec<String>> {
    if seed_id.is_empty() || count == 0 {
        diagnostic_warn("Recommendation request skipped: empty seed ID or requested count is zero.");
        return None;
    }

    let engine = choice_setting("engine", ENGINE_SIMILAR);
    diagnostic_info(&format!(
        "Building AudioMuse recommendations: engine={} ({}) requested_count={count}",
        engine,
        engine_name(engine)
    ));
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
            fetch_json(Method::Get, format!("/api/similar_tracks?{query}"), None)?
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
                "/api/sem_grove/search".to_string(),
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
                "/api/hyperbolic/similar".to_string(),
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
                "/api/clap/search_by_song".to_string(),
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
                "/api/alchemy".to_string(),
                Some(serde_json::to_vec(&payload).ok()?),
            )?
        }
        _ => return None,
    };

    let ids = extract_track_ids(response, count, seed_id);
    match &ids {
        Some(ids) => diagnostic_info(&format!(
            "AudioMuse recommendation parsing complete: engine={} usable_unique_ids={} requested_count={count}",
            engine_name(engine),
            ids.len()
        )),
        None => diagnostic_warn(&format!(
            "AudioMuse returned no usable recommendation IDs for engine={} ({}); expected item_id values in an array or results array.",
            engine,
            engine_name(engine)
        )),
    }
    ids
}

fn extract_track_ids(response: serde_json::Value, count: u32, seed_id: &str) -> Option<Vec<String>> {
    let tracks = match response
        .as_array()
        .or_else(|| response.get("results").and_then(serde_json::Value::as_array))
    {
        Some(tracks) => tracks,
        None => {
            diagnostic_warn("AudioMuse response shape is not a JSON array and has no results array.");
            return None;
        }
    };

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

    if ids.is_empty() {
        diagnostic_warn("AudioMuse response contained no usable item_id values after removing seed and duplicates.");
        None
    } else {
        Some(ids)
    }
}

fn seconds_to_ms(track: &serde_json::Value, field: &str) -> Option<u32> {
    let seconds = track.get(field)?.as_f64()?;
    if !seconds.is_finite() || seconds < 0.0 || seconds > u32::MAX as f64 / 1_000.0 {
        return None;
    }
    Some((seconds * 1_000.0).round() as u32)
}

fn parse_smart_fade_order(
    response: serde_json::Value,
    seed_id: &str,
    original_ids: &[String],
) -> Option<(Vec<String>, HashMap<(String, String), SmartFadeCue>)> {
    let results = response.get("results")?.as_array()?;
    let mut allowed = HashSet::with_capacity(original_ids.len() + 1);
    allowed.insert(seed_id.to_string());
    allowed.extend(original_ids.iter().cloned());

    let mut returned = Vec::new();
    let mut seen = HashSet::new();
    let mut cues_by_id = HashMap::new();

    for track in results {
        let Some(id) = track.get("item_id").and_then(serde_json::Value::as_str) else {
            continue;
        };
        if !allowed.contains(id) || !seen.insert(id.to_string()) {
            continue;
        }
        cues_by_id.insert(
            id.to_string(),
            (
                seconds_to_ms(track, "fade_in_seconds"),
                seconds_to_ms(track, "fade_out_seconds"),
            ),
        );
        returned.push(id.to_string());
    }

    if !returned.iter().any(|id| id.as_str() != seed_id) {
        return None;
    }

    // The seed must remain first. Any selected-engine result omitted by Smart Fade is retained
    // at the end rather than silently discarded.
    let mut full_order = vec![seed_id.to_string()];
    for id in returned {
        if id != seed_id && !full_order.contains(&id) {
            full_order.push(id);
        }
    }
    for id in original_ids {
        if !full_order.contains(id) {
            full_order.push(id.clone());
        }
    }

    let mut pair_cues = HashMap::new();
    for pair in full_order.windows(2) {
        let out_end_ms = cues_by_id.get(&pair[0]).and_then(|(_, out)| *out);
        let in_start_ms = cues_by_id.get(&pair[1]).and_then(|(input, _)| *input);
        if let (Some(out_end_ms), Some(in_start_ms)) = (out_end_ms, in_start_ms) {
            pair_cues.insert(
                (pair[0].clone(), pair[1].clone()),
                SmartFadeCue { out_end_ms, in_start_ms },
            );
        }
    }

    Some((full_order.into_iter().skip(1).collect(), pair_cues))
}

fn smart_fade_recommendations(
    seed_id: &str,
    tracks: &[String],
) -> Option<(Vec<String>, HashMap<(String, String), SmartFadeCue>)> {
    if tracks.is_empty() {
        return None;
    }

    let mut item_ids = Vec::with_capacity(tracks.len() + 1);
    item_ids.push(seed_id.to_string());
    item_ids.extend(tracks.iter().cloned());

    let mut payload = serde_json::json!({
        "item_ids": item_ids,
        // Preserve the plugin's randomized sequence while still asking AudioMuse
        // for fade cues for each adjacent pair.
        "keep_order": true,
    });
    if let Some((key, value)) = server_parameter() {
        payload[key] = serde_json::Value::String(value);
    }

    let response = fetch_json(
        Method::Post,
        "/api/recording_search/smart_fade".to_string(),
        Some(serde_json::to_vec(&payload).ok()?),
    )?;

    parse_smart_fade_order(response, seed_id, tracks)
}

impl Lifecycle for AudioMuseMix {
    fn changed(&mut self, row: String, _value: Value) {
        match row.as_str() {
            "api_url" => set_connection_status("primary_status", "connection_not_tested", &[]),
            "api_url_secondary" => {
                set_connection_status("secondary_status", "connection_not_tested", &[])
            }
            "api_token" => {
                set_connection_status("primary_status", "connection_not_tested", &[]);
                set_connection_status("secondary_status", "connection_not_tested", &[]);
            }
            _ => {}
        }
    }

    fn action(&mut self, id: String) {
        match id.as_str() {
            "test_primary" => test_connection("api_url", "primary_status"),
            "test_secondary" => test_connection("api_url_secondary", "secondary_status"),
            "test_engine" => test_selected_engine(),
            _ => {}
        }
    }
}

/// Reads the complete queue in SDK-sized pages (the host caps each page at 500 songs).
fn read_queue_ids() -> Vec<String> {
    let mut ids = Vec::new();
    let mut offset = 0_u32;
    let total = session::queue_length();
    while offset < total {
        let page = session::queue(offset, 500);
        if page.is_empty() { break; }
        offset += page.len() as u32;
        ids.extend(page.into_iter().map(|song| song.id));
    }
    ids
}

fn is_subsequence<T: PartialEq>(needle: &[T], haystack: &[T]) -> bool {
    let mut at = 0;
    for item in haystack {
        if needle.get(at) == Some(item) {
            at += 1;
            if at == needle.len() { return true; }
        }
    }
    needle.is_empty()
}

/// Finds Nori's hand-added mix even when it inserts it before remaining AutoMix suggestions.
fn find_context_mix_start(before: &[String], after: &[String], expected: &[String]) -> Option<usize> {
    if expected.is_empty() || after.len() < expected.len() { return None; }
    for start in 0..=after.len() - expected.len() {
        if after[start..start + expected.len()] != *expected { continue; }
        let mut remaining = Vec::with_capacity(after.len() - expected.len());
        remaining.extend_from_slice(&after[..start]);
        remaining.extend_from_slice(&after[start + expected.len()..]);
        if !is_subsequence(&remaining, before) { continue; }
        let mut old_counts = HashMap::<&str, usize>::new();
        let mut retained_counts = HashMap::<&str, usize>::new();
        for id in before { *old_counts.entry(id.as_str()).or_default() += 1; }
        for id in &remaining { *retained_counts.entry(id.as_str()).or_default() += 1; }
        let safe = old_counts.iter().all(|(id, old_count)| {
            let retained = retained_counts.get(id).copied().unwrap_or(0);
            retained <= *old_count
                && (*old_count == retained || expected.iter().any(|added| added.as_str() == *id))
        }) && retained_counts.iter().all(|(id, retained)| {
            *retained <= old_counts.get(id).copied().unwrap_or(0)
        });
        if safe { return Some(start); }
    }
    None
}

impl AudioMuseMix {
    fn randomize_tracks(&mut self, seed_id: &str, tracks: Vec<String>) -> Vec<String> {
        if tracks.len() < 2 {
            return tracks;
        }
        self.mix_generation = self.mix_generation.wrapping_add(1);
        let previous = self.last_orders.get(seed_id).cloned();
        let ordered = shuffle_recommendations(
            seed_id,
            tracks,
            self.mix_generation,
            previous.as_deref(),
        );
        self.last_orders.insert(seed_id.to_string(), ordered.clone());
        ordered
    }

    /// Builds a complete mix from the song selected in Nori's context menu.
    /// Nori inserts hand-added songs according to queue-hand rules, not necessarily at
    /// the physical end. Match the inserted sequence before removing the old entries.
    fn create_context_mix(&mut self, seed: Song) {
        self.smart_fade_cues.clear();
        if !switch_setting("audiomuse_enabled", true) {
            diagnostic_info("Context AutoMix skipped: AudioMuse integration is disabled.");
            notices::show(notices::Tone::Problem, "mix_audiomuse_disabled", &[]);
            return;
        }
        let Some(profile) = session::current_profile() else {
            diagnostic_warn("Context AutoMix skipped: no active music profile.");
            notices::show(notices::Tone::Problem, "mix_profile_required", &[]);
            return;
        };
        if profile.kind != "subsonic" || seed.external {
            diagnostic_warn(&format!(
                "Context AutoMix skipped: requires a native Subsonic song/profile; profile_kind={} external_song={}.",
                profile.kind, seed.external
            ));
            notices::show(notices::Tone::Problem, "mix_subsonic_required", &[]);
            return;
        }

        let total_limit = configured_mix_size(level_setting("tracks_per_mix", DEFAULT_TRACKS_PER_MIX as f64));
        let requested_recommendations = mix_recommendation_count(total_limit);
        diagnostic_info(&format!(
            "Context AutoMix started: engine={} ({}) total_limit={} requested_recommendations={}",
            choice_setting("engine", ENGINE_SIMILAR),
            engine_name(choice_setting("engine", ENGINE_SIMILAR)),
            total_limit, requested_recommendations
        ));

        let mut tracks = if requested_recommendations == 0 {
            Vec::new()
        } else {
            let Some(tracks) = recommendations(&seed.id, requested_recommendations) else {
                diagnostic_warn("Context AutoMix cancelled: AudioMuse returned no usable recommendations; existing queue was not changed.");
                notices::show(notices::Tone::Problem, "mix_no_recommendations", &[]);
                return;
            };
            tracks
        };
        let mut tracks = self.randomize_tracks(&seed.id, tracks);

        if switch_setting("smart_fade", false) && !tracks.is_empty() {
            diagnostic_info("Context AutoMix: applying optional AudioMuse Smart Fade ordering.");
            match smart_fade_recommendations(&seed.id, &tracks) {
                Some((ordered, cues)) => { self.smart_fade_cues = cues; tracks = ordered; }
                None => diagnostic_warn("Context AutoMix: Smart Fade unavailable; retaining selected-engine recommendation order and Nori transition plan."),
            }
        }

        let mut ids = Vec::with_capacity(1 + tracks.len());
        ids.push(seed.id.clone());
        ids.extend(tracks.into_iter().take(requested_recommendations as usize));

        let was_shuffle = session::now().shuffle;
        if was_shuffle { session::set_shuffle(false); }
        let before = read_queue_ids();
        diagnostic_info(&format!(
            "Context AutoMix queue snapshot: previous_tracks={} requested_mix_tracks={}",
            before.len(), ids.len()
        ));

        if let Err(error) = session::add(&ids, false) {
            if was_shuffle { session::set_shuffle(true); }
            diagnostic_warn(&format!(
                "Context AutoMix cancelled: Nori could not resolve the complete new mix ({:?}); existing queue was not intentionally removed.",
                error.kind
            ));
            notices::show(notices::Tone::Problem, "mix_add_failed", &[]);
            return;
        }

        let after = read_queue_ids();
        let Some(mix_start) = find_context_mix_start(&before, &after, &ids) else {
            if was_shuffle { session::set_shuffle(true); }
            diagnostic_warn(&format!(
                "Context AutoMix could not safely identify the inserted mix: previous_tracks={} current_tracks={} requested_tracks={}; old queue entries were not removed.",
                before.len(), after.len(), ids.len()
            ));
            notices::show(notices::Tone::Problem, "mix_add_failed", &[]);
            return;
        };

        let mix_end = mix_start + ids.len();
        diagnostic_info(&format!(
            "Context AutoMix insertion verified: position={}..{} queue_tracks_before={} queue_tracks_after={}",
            mix_start, mix_end, before.len(), after.len()
        ));
        for index in (0..after.len()).rev() {
            if index < mix_start || index >= mix_end { session::remove(index as u32); }
        }
        session::set_shuffle(false);
        session::play_at(0);

        diagnostic_info(&format!(
            "Context AutoMix completed: total_tracks={} recommendations={} replaced_queue_tracks={}",
            ids.len(), ids.len().saturating_sub(1), after.len().saturating_sub(ids.len())
        ));
        notices::show(notices::Tone::Info, "mix_created", &[ids.len().to_string()]);
    }
}

impl Slots for AudioMuseMix {
    fn menu(&mut self, action: String, items: Vec<Item>) {
        if action != MENU_CREATE_AUTOMIX {
            return;
        }
        let Some(seed) = items.into_iter().find_map(|item| match item {
            Item::Song(song) => Some(song),
            _ => None,
        }) else {
            diagnostic_warn("Context AutoMix ignored: menu action did not contain a song.");
            notices::show(notices::Tone::Problem, "mix_song_required", &[]);
            return;
        };
        self.create_context_mix(seed);
    }
}

impl Automix for AudioMuseMix {
    fn plan(
        &mut self,
        outgoing: Song,
        incoming: Song,
        _out: Option<Analysis>,
        _in_: Option<Analysis>,
        nori: Transition,
    ) -> Option<Transition> {
        if !switch_setting("smart_fade", false) {
            return None;
        }

        let key = (outgoing.id, incoming.id);
        let cue = *self.smart_fade_cues.get(&key)?;
        let mut plan = nori;
        // AudioMuse gives the song's end cue; Nori expects the beginning of
        // its transition. Keep Nori's duration and move its incoming cue.
        (plan.out_start_ms, plan.in_start_ms) = smart_fade_points(cue, plan.duration_ms);
        Some(plan)
    }
}

impl Deciders for AudioMuseMix {
    fn autofill(
        &mut self,
        queue_tail: Vec<Song>,
        nori: Vec<String>,
        count: u32,
    ) -> Option<Vec<String>> {
        self.smart_fade_cues.clear();
        diagnostic_info(&format!(
            "AutoMix autofill invoked: queue_tail_songs={} nori_native_suggestions={} nori_requested_count={count}",
            queue_tail.len(),
            nori.len()
        ));

        if !switch_setting("audiomuse_enabled", true) {
            diagnostic_info("AutoMix autofill skipped: AudioMuse integration switch is disabled.");
            return None;
        }
        if !automix_enabled(settings::effective("autoMix")) {
            diagnostic_info("AutoMix autofill skipped: Nori AutoMix is not enabled in the active settings.");
            return None;
        }

        let now = session::now();
        if now.shuffle {
            diagnostic_info("AutoMix autofill skipped: shuffle is enabled.");
            return None;
        }

        let Some(profile) = session::current_profile() else {
            diagnostic_warn("AutoMix autofill skipped: no active music profile.");
            return None;
        };
        if profile.kind != "subsonic" {
            diagnostic_info(&format!(
                "AutoMix autofill skipped: active profile kind={} instead of Subsonic/Navidrome.",
                profile.kind
            ));
            return None;
        }

        let Some(seed) = queue_tail.last() else {
            diagnostic_warn("AutoMix autofill skipped: Nori supplied an empty queue tail; no seed song is available.");
            return None;
        };
        if seed.external {
            diagnostic_info("AutoMix autofill skipped: last queued song is an external/provider track.");
            return None;
        }
        let seed_id = seed.id.clone();

        // Songs per Mix is a maximum. Nori's smaller requested count always wins.
        let configured_count = level_setting("tracks_per_mix", DEFAULT_TRACKS_PER_MIX as f64);
        let requested_count = count;
        let count = mix_limit(requested_count, configured_count);
        diagnostic_info(&format!(
            "AutoMix recommendation limits: configured_max={} nori_requested={} effective_request={count}; this setting is a maximum, not a guarantee of exactly that many songs.",
            configured_count.round() as u32,
            requested_count
        ));
        if count == 0 {
            diagnostic_warn("AutoMix autofill skipped: effective recommendation count is zero.");
            return None;
        }

        let Some(tracks) = recommendations(&seed_id, count) else {
            diagnostic_warn("AutoMix autofill fallback: AudioMuse did not provide usable recommendations; keeping Nori's native refill.");
            return None;
        };
        let tracks = self.randomize_tracks(&seed_id, tracks);

        let tracks = if switch_setting("smart_fade", false) {
            diagnostic_info("Smart Fade enabled: requesting AudioMuse recording-search reorder and fade cues.");
            match smart_fade_recommendations(&seed_id, &tracks) {
                Some((ordered, cues)) => {
                    diagnostic_info(&format!(
                        "Smart Fade succeeded: reordered_tracks={} transition_cues={}",
                        ordered.len(),
                        cues.len()
                    ));
                    self.smart_fade_cues = cues;
                    ordered
                }
                None => {
                    diagnostic_warn("Smart Fade unavailable or response unusable; keeping the selected engine's recommendation order and Nori's native transition plan.");
                    tracks
                }
            }
        } else {
            diagnostic_info("Smart Fade disabled; using selected engine order and Nori's native transition plan.");
            tracks
        };
        let selected: Vec<String> = tracks.into_iter().take(count as usize).collect();

        if selected.is_empty() {
            diagnostic_warn("AutoMix autofill fallback: no recommendations remained after filtering; keeping Nori's native refill.");
            None
        } else {
            diagnostic_info(&format!(
                "AutoMix autofill completed: AudioMuse_selected={} nori_native_suggestions_replaced={} requested_max={count}",
                selected.len(),
                nori.len()
            ));
            if selected.len() < count as usize {
                diagnostic_warn(&format!(
                    "AudioMuse supplied {} usable tracks, fewer than the requested maximum of {count}; Nori will receive only those tracks.",
                    selected.len()
                ));
            }
            Some(selected)
        }
    }
}

const MANIFEST: Manifest = Manifest {
    // LAN hosts plus Tailscale MagicDNS; raw 100.64/10 IPs are not classified as LAN by Nori.
    net: &["lan", "*.ts.net"],
    permissions: &[Permission::PlaybackRead, Permission::PlaybackControl],
    menu: &[MenuAction::new(MENU_CREATE_AUTOMIX, Glyph::Sparkle, &[ItemKind::Song])],
    rows: &[
        Row::new("note", RowKind::Note),
        Row::new("audio_section", RowKind::Section),
        Row::switch("audiomuse_enabled", true),
        Row::choice(
            "engine",
            &["similar_song", "lyrics_by_song", "hyperbolic", "dclap", "song_alchemy"],
            ENGINE_SIMILAR,
        ),
        Row::level("tracks_per_mix", 1.0, 100.0, 1.0, DEFAULT_TRACKS_PER_MIX as f64)
            .unit("tracks")
            .hint("tracks_per_mix_hint"),
        Row::level("alchemy_temp", 0.0, 10.0, 0.1, 1.0).hint("alchemy_hint"),
        Row::switch("eliminate_duplicates", true).hint("duplicates_hint"),
        Row::switch("radius_similarity", true).hint("radius_hint"),
        Row::switch("smart_fade", false).hint("smart_fade_hint"),
        Row::new("test_engine", RowKind::Action).glyph(Glyph::Search),
        Row::new("engine_status", RowKind::Status),
        Row::new("api_section", RowKind::Section),
        Row::new("api_url", RowKind::Text).hint("api_url_hint"),
        Row::new("test_primary", RowKind::Action).glyph(Glyph::Globe),
        Row::new("primary_status", RowKind::Status),
        Row::new("api_url_secondary", RowKind::Text).hint("api_url_secondary_hint"),
        Row::new("test_secondary", RowKind::Action).glyph(Glyph::Globe),
        Row::new("secondary_status", RowKind::Status),
        Row::new("api_token", RowKind::Secret).hint("api_token_hint"),
        Row::new("server", RowKind::Text).hint("server_hint"),
    ],
    category: Category::Playback,
    ..Manifest::new("community.byronbjgb.audiomuse-mix")
};

nori_plugin_sdk::plugin!(AudioMuseMix, MANIFEST, lifecycle, automix, deciders, slots);

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn manifest_includes_required_network_hosts() {
        assert_eq!(MANIFEST.net, &["lan", "*.ts.net"]);
    }

    #[test]
    fn automix_guard_accepts_noris_named_text_values() {
        assert!(!automix_enabled(Some(Value::Text("OFF".into()))));
        assert!(automix_enabled(Some(Value::Text("SMOOTH".into()))));
        assert!(automix_enabled(Some(Value::Text("DJ".into()))));
        assert!(automix_enabled(Some(Value::Text("dj".into()))));
        assert!(!automix_enabled(Some(Value::Text("ALBUMS".into()))));
        assert!(!automix_enabled(None));
    }

    #[test]
    fn automix_guard_keeps_choice_compatibility() {
        assert!(!automix_enabled(Some(Value::Choice(0))));
        assert!(automix_enabled(Some(Value::Choice(1))));
        assert!(automix_enabled(Some(Value::Choice(2))));
    }

    #[test]
    fn engine_choices_follow_noris_zero_based_choice_indexes() {
        assert_eq!(ENGINE_SIMILAR, 0);
        assert_eq!(ENGINE_LYRICS, 1);
        assert_eq!(ENGINE_HYPERBOLIC, 2);
        assert_eq!(ENGINE_DCLAP, 3);
        assert_eq!(ENGINE_ALCHEMY, 4);
    }

    #[test]
    fn context_mix_is_found_before_remaining_automix_entries() {
        let before = vec!["current".to_string(), "picked".to_string(), "rec-a".to_string(), "auto-b".to_string()];
        let after = vec!["current".to_string(), "picked".to_string(), "seed".to_string(), "rec-a".to_string(), "rec-b".to_string(), "auto-b".to_string()];
        let expected = vec!["seed".to_string(), "rec-a".to_string(), "rec-b".to_string()];
        assert_eq!(find_context_mix_start(&before, &after, &expected), Some(2));
    }

    #[test]
    fn context_mix_accepts_nori_removing_only_matching_auto_entries() {
        let before = vec!["current".to_string(), "new".to_string(), "keep".to_string()];
        let after = vec!["current".to_string(), "seed".to_string(), "new".to_string(), "keep".to_string()];
        let expected = vec!["seed".to_string(), "new".to_string()];
        assert_eq!(find_context_mix_start(&before, &after, &expected), Some(1));
    }

    #[test]
    fn context_mix_rejects_unrelated_queue_mutations() {
        let before = vec!["current".to_string(), "old".to_string(), "keep".to_string()];
        let after = vec!["current".to_string(), "seed".to_string(), "new".to_string(), "unrelated".to_string()];
        let expected = vec!["seed".to_string(), "new".to_string()];
        assert_eq!(find_context_mix_start(&before, &after, &expected), None);
    }

    #[test]
    fn context_mix_counts_the_seed_inside_the_total_limit() {
        assert_eq!(configured_mix_size(20.0), 20);
        assert_eq!(mix_recommendation_count(20), 19);
        assert_eq!(mix_recommendation_count(1), 0);
        assert_eq!(configured_mix_size(1.0), 1);
        assert_eq!(configured_mix_size(150.0), 100);
        assert_eq!(configured_mix_size(f64::NAN), 20);
    }

    #[test]
    fn configured_mix_limit_defaults_to_twenty_and_is_bounded() {
        assert_eq!(mix_limit(100, 20.0), 20);
        assert_eq!(mix_limit(100, 1.0), 1);
        assert_eq!(mix_limit(100, 45.0), 45);
        assert_eq!(mix_limit(100, 0.0), 1);
        assert_eq!(mix_limit(100, 150.0), 100);
        assert_eq!(mix_limit(8, 20.0), 8);
        assert_eq!(mix_limit(100, f64::NAN), 20);
    }

    #[test]
    fn api_url_normalization_requires_http_scheme_and_removes_trailing_slashes() {
        assert_eq!(
            normalize_api_base(" http://audiomuse.example:8007/// ".to_string()),
            Some("http://audiomuse.example:8007".to_string())
        );
        assert_eq!(normalize_api_base("100.64.0.2:8007".to_string()), None);
        assert_eq!(normalize_api_base("".to_string()), None);
    }

    #[test]
    fn api_query_escapes_non_url_characters() {
        assert_eq!(query_escape("track 1/2"), "track%201%2F2");
        assert_eq!(query_escape("abc-_.~"), "abc-_.~");
    }

    #[test]
    fn repeated_requests_shuffle_same_recommendations_without_repeating_last_order() {
        let original = vec![
            "a".to_string(),
            "b".to_string(),
            "c".to_string(),
            "d".to_string(),
            "e".to_string(),
        ];
        let first = shuffle_recommendations("seed", original.clone(), 1, None);
        let second = shuffle_recommendations("seed", original.clone(), 2, Some(&first));
        let third = shuffle_recommendations("seed", original.clone(), 3, Some(&second));

        assert_ne!(first, second);
        assert_ne!(second, third);
        let mut first_sorted = first.clone();
        let mut second_sorted = second.clone();
        let mut third_sorted = third.clone();
        first_sorted.sort();
        second_sorted.sort();
        third_sorted.sort();
        let mut expected = original;
        expected.sort();
        assert_eq!(first_sorted, expected);
        assert_eq!(second_sorted, expected);
        assert_eq!(third_sorted, expected);
    }

    #[test]
    fn shuffle_keeps_single_recommendation_unchanged() {
        let tracks = vec!["only-track".to_string()];
        assert_eq!(shuffle_recommendations("seed", tracks.clone(), 1, None), tracks);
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
    fn smart_fade_reorders_only_requested_tracks_and_builds_adjacent_cues() {
        let response = serde_json::json!({
            "results": [
                {"item_id": "seed", "fade_in_seconds": 0.0, "fade_out_seconds": 100.0},
                {"item_id": "track-b", "fade_in_seconds": 5.0, "fade_out_seconds": 150.0},
                {"item_id": "unrequested", "fade_in_seconds": 2.0, "fade_out_seconds": 3.0},
                {"item_id": "track-a", "fade_in_seconds": 10.0, "fade_out_seconds": 200.0},
                {"item_id": "track-b", "fade_in_seconds": 5.0, "fade_out_seconds": 150.0}
            ]
        });
        let original = vec!["track-a".to_string(), "track-b".to_string()];
        let (ordered, cues) = parse_smart_fade_order(response, "seed", &original).unwrap();

        assert_eq!(ordered, vec!["track-b".to_string(), "track-a".to_string()]);
        assert_eq!(
            cues.get(&("seed".to_string(), "track-b".to_string())),
            Some(&SmartFadeCue { out_end_ms: 100_000, in_start_ms: 5_000 })
        );
        assert_eq!(
            cues.get(&("track-b".to_string(), "track-a".to_string())),
            Some(&SmartFadeCue { out_end_ms: 150_000, in_start_ms: 10_000 })
        );
    }

    #[test]
    fn smart_fade_cues_keep_noris_transition_duration() {
        let cue = SmartFadeCue { out_end_ms: 100_000, in_start_ms: 5_000 };
        assert_eq!(smart_fade_points(cue, 8_000), (92_000, 5_000));
        assert_eq!(smart_fade_points(cue, 120_000), (0, 5_000));
    }

    #[test]
    fn smart_fade_parser_keeps_candidates_missing_from_its_response() {
        let response = serde_json::json!({
            "results": [
                {"item_id": "seed", "fade_in_seconds": 0.0, "fade_out_seconds": 80.0},
                {"item_id": "track-b", "fade_in_seconds": 4.0, "fade_out_seconds": 90.0}
            ]
        });
        let original = vec!["track-a".to_string(), "track-b".to_string()];
        let (ordered, _) = parse_smart_fade_order(response, "seed", &original).unwrap();
        assert_eq!(ordered, vec!["track-b".to_string(), "track-a".to_string()]);
    }

}
