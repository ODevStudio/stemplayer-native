# Changelog

## Unreleased source changes

- Restored playlists appear without scanning every file at startup. Only the selected track opens, without autoplay. Offline tracks stay in the list.
- Added local AIFF PCM and Ogg Opus playback, seeking and waveform analysis.
- Expanded the track menu with Play, Play next, playback queue controls, Open containing folder, Copy file path and Properties. Removing a track only changes the playlist.
- Added playlist search, current-track and queue indicators, and bounded local UTF-8 M3U/M3U8 import and export. Selection changes update affected rows without rebuilding the list.

## 0.1.0-preview.1 (Unreleased)

- Made AAC noise-substitution output deterministic across bounded seeks with a scoped, source-documented Symphonia patch; rejected unresolved copyright placeholders in preview notices.

- Added unsigned Windows x64 portable ZIP packaging with dependency notices, SBOM, checksums, build identity, static CRT linkage, and manual CI artifact preparation.
- Patched eight dependency vulnerability findings in the ring buffer, TLS/certificate stack, and browser-opening helper; restricted three reviewed Linux D-Bus maintenance exceptions with a Windows dependency-graph check.

## 2026-08-19

- Added the native Windows application icon and aligned its four stem bars with the product waveform colors.

## 2026-07-31

- Added playlist append, bounded multi-selection, removal, context actions, and pointer reordering.
- Preserved playlist selection, playback state, and waveform-analysis state while entries are changed or reordered.
- Qualified ordinary-audio waveform frequency coloring and bounded paused-playlist analysis.
- Completed the native `stem-hls-v1` playback implementation and its bounded security and continuity checks.

## 2026-07-22

- Completed the native player foundations, domain contracts, output core, format validation, transport, mixer, UI, waveform, and diagnostics phases.
