# AutoMix tuning + AudioMuse-AI

This fork keeps the original AutoMix tuning controls and adds AudioMuse-AI as the source for Nori's automatic queue refill.

## AudioMuse-AI selection

Choose one of the five AudioMuse-AI engines:

- **Similar Song** — GET /api/similar_tracks.
- **Lyrics by song** — POST /api/sem_grove/search; requires the SemGrove index.
- **Hyperbolic Similarity** — POST /api/hyperbolic/similar; requires the hyperbolic projection.
- **DCLAP** — POST /api/clap/search_by_song; requires CLAP and the DCLAP index.
- **Song Alchemy** — POST /api/alchemy; uses the current song as its only ADD item and the configured temperature.

Similar Song is the default engine. Nori stores Choice values as zero-based option indexes; the first option is index 0. The API URL defaults to http://192.168.1.9:8007. Configure an API token if AudioMuse-AI authentication is enabled. The optional server name is for AudioMuse-AI multi-server installations.

Eliminate duplicates applies to Similar Song and DCLAP. Radius similarity applies only to Similar Song. Song Alchemy temperature ranges from 0 to 10 and defaults to 1.

## Queue behavior

When Nori asks the plugin to refill the queue, it replaces Nori's picks only while AutoMix is enabled and the AudioMuse-AI option is on. Each refill request is capped at 20 recommended songs. It uses the last queued song as AudioMuse-AI's seed, only runs on an active Subsonic profile with shuffle off, removes seed entries and duplicate IDs, and lets Nori validate recommendations against the full queue and library. The installer requests Nori's PlaybackRead permission to identify the active profile. If AudioMuse-AI is disabled, unreachable, rejects the request, or returns no usable tracks, the plugin returns no replacement and Nori keeps its own AutoMix refill.

AudioMuse-AI returns Navidrome/Subsonic song IDs. This integration therefore expects the active Nori music profile to refer to the same Navidrome library configured in AudioMuse-AI. Nori validates the returned IDs before using them; an incompatible ID is rejected and Nori retains its own result.

## Original AutoMix tuning

- At 0, **Longest transition** keeps the style's own length: 12 s for Smooth and 40 s for DJ.
- The style's tempo change is 6 % for Smooth and 10 % for DJ.
- Beat matching, bass swap, filters and pitch preservation remain controlled as before.

Saved settings stay as they are. Turn the plugin off, and AutoMix uses its style's values again.
