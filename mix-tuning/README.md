# AutoMix tuning + AudioMuse-AI

This fork keeps Nori's original AutoMix tuning controls and adds AudioMuse-AI as an independent recommendation source. It supports both an immediate song-context mix and Nori's automatic queue refill. It calls the AudioMuse-AI service directly; it does not depend on the AudioMuse Navidrome plugin. Both integrations can remain enabled and use different engines.

## Recommendation engines

Choose any of the five AudioMuse-AI engines:

- **Similar Song** — `GET /api/similar_tracks`.
- **Lyrics by song** — `POST /api/sem_grove/search`; requires the SemGrove index.
- **Hyperbolic Similarity** — `POST /api/hyperbolic/similar`; requires its projection/index.
- **DCLAP** — `POST /api/clap/search_by_song`; requires the DCLAP index.
- **Song Alchemy** — `POST /api/alchemy`; uses the current song as its ADD item and the configured temperature.

Similar Song is the default engine. Nori stores Choice values as zero-based option indexes. Configure a **Primary server address** in the plugin settings; there is no built-in server address. An optional **Secondary server address** can be used as a fallback (for example, a Tailscale MagicDNS hostname ending in `.ts.net` when away from home). Nori’s current narrow LAN permission does not classify raw Tailscale `100.x` addresses as private, so direct Tailscale IPs are not reachable without granting the plugin broader any-host access; this plugin does not request that broad permission. The same optional Bearer API token is sent to both addresses. Each address has its own **Test connection** action and live status line, which checks `GET /api/active_tasks`. This verifies network access, HTTP and authentication; it does not prove that a recommendation engine's index is available. Use **Test selected recommendation engine** while a Navidrome/Subsonic song is playing to make a real one-track request through the chosen engine. The optional server name is for AudioMuse-AI multi-server installations.

**Detailed diagnostic logging** is enabled by default. It records connection attempts, transport error kinds/details, HTTP status codes, JSON parsing failures, engine selection, AutoMix autofill invocation/skip reasons, failover and fallback decisions, and requested/returned recommendation counts in Nori's plugin log. API tokens and song IDs are never written to the log. Turn this option off to suppress diagnostic entries.

For AutoMix recommendations and Smart Fade, the plugin tries the primary address first. If the request cannot be completed successfully (network error, non-2xx response or invalid JSON), it retries the secondary address. If neither address is configured or both fail, Nori retains its native AutoMix refill.

## Recommendations per Mix

**Maximum songs per AutoMix** defaults to **20** and can be configured from **1 to 100**. For the song-context action, the selected seed is included in this total, so the default requests up to 19 recommendations. For automatic queue refill, the value remains an upper limit: Nori's requested count may be lower, and an engine may return fewer usable tracks.

Eliminate duplicates applies to Similar Song and DCLAP. Radius similarity applies only to Similar Song. Song Alchemy temperature ranges from 0 to 10 and defaults to 1.

## Diagnostics

Use the connection tests to verify each configured server. Then start a Navidrome/Subsonic song and run the selected-engine test. If the test passes but AutoMix still uses Nori's native picks, inspect the plugin log for the `AutoMix autofill invoked` entry and its subsequent skip/fallback reason. If that entry is absent, Nori did not call this plugin's autofill decider for that refill. If it is present, the log identifies the active profile, shuffle/AutoMix gates, requested count, selected engine, HTTP response and number of usable IDs.

## Optional Smart Fade

When enabled, the plugin sends the seed plus the selected engine's recommendations to `POST /api/recording_search/smart_fade`. AudioMuse-AI can reorder the recommendations so adjacent songs flow more naturally and returns fade-in/fade-out cue positions. This requires AudioMuse-AI's Search by Recording / neural-fingerprint index to be enabled and available.

The plugin applies those cue positions through Nori's AutoMix transition-planning extension point while retaining Nori's native transition duration and renderer. It does **not** reproduce AudioMuse-AI's full seven transition types or its custom gain/EQ/tempo curves; Nori's plugin API does not expose those audio curves. If Smart Fade is unavailable or returns an unusable response, the plugin keeps the selected engine's original order and Nori's native transition plan.

## Create a mix from a selected song

In a Navidrome/Subsonic song's context menu, choose **Create AutoMix with AudioMuse**. The selected song is the first track and AudioMuse-AI supplies up to the remaining tracks, using the configured recommendation engine. With the default limit of 20, the request is for up to 19 recommendations plus the selected song. Seed and duplicate IDs are removed, and optional Smart Fade can reorder the recommendations while keeping the seed first.

The action builds and resolves the new list before removing the old queue. Nori places hand-added songs according to its queue-hand rules, which can put them before remaining automatic suggestions rather than at the physical end. The plugin now verifies the exact inserted sequence anywhere in the queue, accounting for automatic suggestions Nori removes when the same songs are selected manually. Only after that sequence is verified does it remove every other queue entry, disable shuffle and start playback from the selected seed. If AudioMuse returns no usable recommendations or Nori cannot resolve the IDs, the old queue is not intentionally removed. The queue contains at most the configured total number of songs; it may contain fewer if AudioMuse returns fewer usable results.

The plugin requests **PlaybackRead** and **PlaybackControl** so it can inspect and replace the queue. The context action is limited at runtime to songs from an active Navidrome/Subsonic profile.

## Queue behavior

When Nori asks the plugin to refill the queue, it replaces Nori's picks only while AutoMix is enabled and the AudioMuse-AI option is on. It uses the last queued song as AudioMuse-AI's seed, only runs on an active Subsonic profile with shuffle off, removes seed entries and duplicate IDs, and lets Nori validate recommendations against the full queue and library. The installer requests Nori's PlaybackRead permission to identify the active profile and PlaybackControl to replace the queue from the context action. If AudioMuse-AI is disabled, unreachable, rejects the request, or returns no usable tracks, the plugin returns no replacement and Nori keeps its own AutoMix refill.

AudioMuse-AI returns Navidrome/Subsonic song IDs. This integration therefore expects the active Nori music profile to refer to the same Navidrome library configured in AudioMuse-AI. Nori validates the returned IDs before using them; an incompatible ID is rejected and Nori retains its own result.

## Original AutoMix tuning

- At 0, **Longest transition** keeps the style's own length: 12 s for Smooth and 40 s for DJ.
- The style's tempo change is 6 % for Smooth and 10 % for DJ.
- Beat matching, bass swap, filters and pitch preservation remain controlled as before.

Saved settings stay as they are. Turn the plugin off, and AutoMix uses its style's values again.
