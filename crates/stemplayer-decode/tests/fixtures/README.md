# Generated audio fixtures

These files are original synthetic sine tones generated with FFmpeg for codec, channel, duration, seek, and validation tests. They contain no third-party recordings and may be redistributed with the project.

- `mono.aiff`: 100 ms of 1,100 Hz at 44,100 Hz, 24-bit big-endian PCM.
- `mono.oga`: 250 ms of 440/660 Hz mixed to mono at 16,000 Hz, Ogg Opus with the voice preset at 16 kbit/s on a single audio page.
- `stereo.opus`: 2.71 seconds of 440/660 Hz at 48,000 Hz, Ogg Opus at 48 kbit/s with 20 ms frames, 312 frames of pre-skip and a trimmed final page.
