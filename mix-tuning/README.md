# AutoMix tuning + AudioMuse-AI

This fork keeps the original AutoMix tuning controls and adds AudioMuse-AI as the source for Nori's automatic queue refill.

## AudioMuse-AI selection

Mix Tuning uses **DCLAP only** through `POST /api/clap/search_by_song`. The engine selector has been removed because the plugin is intended to use the method selected for this integration. The API URL defaults to http://192.168.1.9:8007. Configure an API token if AudioMuse-AI authentication is enabled. The optional server name is for AudioMuse-AI multi-server installations.

The **Eliminate duplicates** option is passed to DCLAP. Each AutoMix refill is capped at 20 recommendations.

### Optional Smart Fade

When enabled, the plugin sends the seed plus the DCLAP recommendations to `POST /api/recording_search/smart_fade`. AudioMuse-AI can reorder the recommendations so adjacent songs flow more naturally and returns fade-in/fade-out cue positions. This requires AudioMuse-AI's Search by Recording / neural-fingerprint index to be enabled and available.

The plugin applies those cue positions through Nori's AutoMix transition-planning extension point while retaining Nori's native transition duration and renderer. It does **not** reproduce AudioMuse-AI's full seven transition types or its custom gain/EQ/tempo curves; Nori's plugin API does not expose those audio curves. If Smart Fade is unavailable or returns an unusable response, the plugin keeps the DCLAP order and Nori's native transition plan.

## Queue behavior

When Nori asks the plugin to refill the queue, it replaces Nori's picks only while AutoMix is enabled and the AudioMuse-AI option is on. Each refill request is capped at 20 recommended songs. It uses the last queued song as AudioMuse-AI's seed, only runs on an active Subsonic profile with shuffle off, removes seed entries and duplicate IDs, and lets Nori validate recommendations against the full queue and library. The installer requests Nori's PlaybackRead permission to identify the active profile. If AudioMuse-AI is disabled, unreachable, rejects the request, or returns no usable tracks, the plugin returns no replacement and Nori keeps its own AutoMix refill.

AudioMuse-AI returns Navidrome/Subsonic song IDs. This integration therefore expects the active Nori music profile to refer to the same Navidrome library configured in AudioMuse-AI. Nori validates the returned IDs before using them; an incompatible ID is rejected and Nori retains its own result.

## Original AutoMix tuning

- At 0, **Longest transition** keeps the style's own length: 12 s for Smooth and 40 s for DJ.
- The style's tempo change is 6 % for Smooth and 10 % for DJ.
- Beat matching, bass swap, filters and pitch preservation remain controlled as before.

Saved settings stay as they are. Turn the plugin off, and AutoMix uses its style's values again.
