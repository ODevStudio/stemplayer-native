# Compatibility

For ordinary audio and local track lists, see [local audio and playlists](formats/local-audio.md). A local M3U8 file is not an HLS entry point.

## HLS

The web repository owns the normative `stem-hls-v1` producer and static-hosting contract because it owns `tools/hls-packager`.

- Web repository: `https://github.com/ODevStudio/stemplayer`
- Normative web reference: commit `08dfe03cc4ada7b8cac84d6191198e25e59aeb1e`
- Format: `stem-hls-v1`
- Native client profile: [stem-hls-v1 client profile](formats/stem-hls-v1-client-profile.md)
- Last compatibility qualification: 2026-07-28

This repository owns the native client profile and native conformance results. Any duplicated format wording here is non-normative unless the client profile explicitly says otherwise. Changes to the producer contract require an exact web commit or tag and a new native compatibility qualification.
