# AudioMuse Mix

AudioMuse Mix connects Nori's AutoMix queue to an AudioMuse-AI server. It keeps recommendation selection and Smart Fade separate from Nori's built-in AutoMix tuning, so both plugins can be installed together.

## What it does

- Replaces Nori's automatic queue suggestions with AudioMuse-AI recommendations when AutoMix is enabled, shuffle is off, and the active profile is Navidrome/Subsonic.
- Adds **Create AudioMuse Mix** to a Navidrome/Subsonic song's context menu. The selected song stays first; the plugin resolves and verifies the new queue before replacing the old one.
- Supports Similar Song, Lyrics by Song, Hyperbolic Similarity, DCLAP and Song Alchemy.
- Offers optional Smart Fade ordering and transition cues. Nori still renders transitions using its native transition duration and renderer.

AudioMuse returns Navidrome/Subsonic song IDs, so recommendation-based queue operations require the active Nori profile to use the same library configured in AudioMuse-AI. This plugin does not provide recommendations for YouTube Music or other providers.

## Settings

- **Use AudioMuse-AI** enables AudioMuse recommendations for automatic AutoMix refill and the song context action.
- **Recommendation method** selects one of the five AudioMuse engines.
- **Maximum songs** sets the upper limit (1–100; default 20). Nori may request fewer tracks, and AudioMuse may return fewer usable results.
- **Song Alchemy temperature** controls variety for that engine.
- **Eliminate duplicates** applies to Similar Song and DCLAP.
- **Radius similarity** applies only to Similar Song.
- **Smart Fade** asks AudioMuse-AI to reorder tracks and provide fade cue positions. It requires the Search by Recording / neural-fingerprint index.

## Server connection

Set the primary AudioMuse-AI address, including scheme and port. An optional secondary address is used as a fallback if the primary cannot complete a request. A Tailscale MagicDNS hostname ending in `.ts.net` is supported; direct Tailscale `100.x` IPs are not permitted by Nori's narrow network permission. An optional Bearer API token is sent to both addresses. The server name is only needed for multi-server AudioMuse-AI installations.

Use **Test primary connection** or **Test secondary connection** to check HTTP access and authentication. **Test selected recommendation method** makes a one-track recommendation request using the currently playing Navidrome/Subsonic song. A successful connection test does not guarantee that every AudioMuse engine's index is available.

## Working with AutoMix tuning

Install **Mix Tuning** separately for Nori's native tempo, beat matching, bass swap, filters, pitch preservation and transition-length controls. AudioMuse Mix does not override those settings. The two plugins have separate identifiers and can run together.
