# Local audio and playlists

This profile describes the native source build. Keep it aligned with the [local file routes](../../apps/stemplayer/src/local_media.rs), [decoder tests](../../crates/stemplayer-decode/tests/audio.rs) and [playlist checks](../../apps/stemplayer/src/playlist/m3u.rs).

## Ordinary audio

The file picker, dropped files and playlist restore use the same local extensions. Extensions select a route, not a codec. Inspection requires one audio track, mono or stereo, a positive bounded duration and a supported sample rate (8,000 to 384,000 Hz). Mono is duplicated for playback.

| File | Profile |
| --- | --- |
| `.wav` | PCM, including supported IEEE float formats. Recognized stem role names belong to a [Studio WAV bundle](studio-wav-v1.md). |
| `.aif`, `.aiff` | AIFF signed big-endian integer PCM, 8/16/24/32 bits. One COMM and one SSND chunk with matching frame count, zero offset and zero block size. At most 4,096 chunks and 1 MiB of auxiliary chunk payloads. No AIFF-C. |
| `.mp3`, `.flac` | MP3 or native FLAC. |
| `.ogg`, `.oga`, `.opus` | Ogg Vorbis or Ogg Opus. Opus requires a version 1 identification header, mapping family 0 and a zero-origin 48 kHz timeline. The audible range excludes pre-skip and final padding. Non-contiguous reads request 480 ms of preroll, limited by the start of the stream. |
| `.m4a` | AAC-LC or ALAC, subject to container and timeline validation. |

The [stem MP4/M4A profile](stem-mp4-supported-profile.md) is unchanged. The `.mp4` route is for stem containers, not general video or ordinary MP4 audio.

## Local track lists

Open or drop one UTF-8 `.m3u8` or `.m3u` file explicitly. An optional BOM, blank lines, comments and EXTINF lines are accepted. Folder discovery does not expand playlists. Import appends tracks in file order, deduplicating sources and grouping WAV stems. The playback queue is separate and is not saved.

- Maximum 1 MiB, 512 track entries, 32 path components per entry. Resolved track paths must fit the player's 1,024-byte local source limit.
- Use files inside the playlist directory or its descendants. Relative paths and absolute paths under that directory are accepted. No parent traversal, links within entries, directories, nested lists, URLs or HLS directives. A rejected reference fails the import; audio contents are still validated when opened.
- Save to a **new** file in a common parent folder. Entries use relative paths prefixed with `./`, including filenames beginning with `#`. Existing files are never overwritten.

Only the separate URL action can start [stem HLS](stem-hls-v1-client-profile.md).
