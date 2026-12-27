use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;
use stemplayer_decode::{CompressedCodec, CompressedTrackDecoder, inspect_audio_file};

fn fixture(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures")
        .join(name)
}

#[test]
fn supported_audio_decodes_deterministically_and_seeks() {
    for name in [
        "mono.wav",
        "stereo-float.wav",
        "stereo.mp3",
        "stereo.flac",
        "stereo.ogg",
        "mono.aiff",
        "mono.oga",
        "stereo.opus",
        "stereo-aac.m4a",
        "stereo-alac.m4a",
    ] {
        let path = fixture(name);
        let info = inspect_audio_file(&path).unwrap();
        let cancelled = AtomicBool::new(false);
        let mut decoder = CompressedTrackDecoder::open_audio(&path, info.track_id).unwrap();
        let first = decoder
            .decode_window(0, 256, &cancelled)
            .unwrap_or_else(|error| panic!("{name}: {error:?}"));
        let adjacent = decoder.decode_window(256, 128, &cancelled).unwrap();
        let fresh = CompressedTrackDecoder::open_audio(&path, info.track_id)
            .unwrap()
            .decode_window(256, 128, &cancelled)
            .unwrap();
        assert_eq!(adjacent.left, fresh.left, "{name}");
        assert_eq!(adjacent.right, fresh.right, "{name}");
        let seek_frame = info.declared_frames.unwrap() / 2;
        decoder.decode_window(seek_frame, 128, &cancelled).unwrap();
        decoder.decode_window(seek_frame, 128, &cancelled).unwrap();
        decoder
            .decode_window(info.declared_frames.unwrap() - 128, 128, &cancelled)
            .unwrap();
        assert!(
            first
                .left
                .iter()
                .chain(&first.right)
                .all(|value| value.is_finite())
        );
    }
}

#[test]
fn aiff_big_endian_pcm_matches_the_original_samples() {
    let path = fixture("mono.aiff");
    let info = inspect_audio_file(&path).unwrap();
    assert_eq!(info.codec, CompressedCodec::Pcm);
    assert_eq!((info.channels, info.sample_rate), (1, 44_100));
    assert_eq!(
        (info.declared_frames, info.bits_per_sample),
        (Some(4410), Some(24))
    );
    let window = CompressedTrackDecoder::open_audio(&path, info.track_id)
        .unwrap()
        .decode_window(0, 512, &AtomicBool::new(false))
        .unwrap();
    assert_eq!(window.left, window.right);
    for (sample, bytes) in window
        .left
        .iter()
        .zip(include_bytes!("fixtures/mono.aiff")[54..].chunks_exact(3))
    {
        let expected =
            i32::from_be_bytes([bytes[0], bytes[1], bytes[2], 0]) as f32 / 2_147_483_648.0;
        assert_eq!(*sample, expected);
    }
}

#[test]
fn aiff_pcm_widths_preserve_channels_and_skip_odd_chunk_padding() {
    let root = std::env::temp_dir().join(format!("stemplayer-pcm-{}", std::process::id()));
    std::fs::create_dir(&root).unwrap();
    let path = root.join("pcm.aif");
    for width in 1..=4 {
        for channels in [1, 2] {
            let mut bytes = include_bytes!("fixtures/mono.aiff")[..54].to_vec();
            bytes[21] = channels;
            bytes[22..26].copy_from_slice(&3_u32.to_be_bytes());
            bytes[27] = width * 8;
            bytes[42..46].copy_from_slice(&(8 + 3 * u32::from(channels * width)).to_be_bytes());
            for _ in 0..3 {
                for sample in [0x4000_0000_i32, -0x2000_0000]
                    .iter()
                    .take(usize::from(channels))
                {
                    bytes.extend_from_slice(&sample.to_be_bytes()[..usize::from(width)]);
                }
            }
            if !bytes.len().is_multiple_of(2) {
                bytes.push(0);
            }
            let size = (bytes.len() - 8) as u32;
            bytes[4..8].copy_from_slice(&size.to_be_bytes());
            std::fs::write(&path, bytes).unwrap();
            let info = inspect_audio_file(&path).unwrap();
            assert_eq!(info.bits_per_sample, Some(width * 8));
            assert_eq!(info.declared_frames, Some(3));
            let samples = CompressedTrackDecoder::open_audio(&path, info.track_id)
                .unwrap()
                .decode_window(0, 3, &AtomicBool::new(false))
                .unwrap();
            assert_eq!(samples.left, [0.5; 3]);
            assert_eq!(samples.right, [if channels == 1 { 0.5 } else { -0.25 }; 3]);
        }
    }
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn opus_preskip_and_end_padding_are_applied_once_across_page_seeks() {
    let path = fixture("stereo.opus");
    let info = inspect_audio_file(&path).unwrap();
    assert_eq!(info.codec, CompressedCodec::Opus);
    assert_eq!((info.channels, info.sample_rate), (2, 48_000));
    let length = 130_080;
    assert_eq!(info.declared_frames, Some(length));
    let mut decoder = CompressedTrackDecoder::open_audio(&path, info.track_id).unwrap();
    let cancelled = AtomicBool::new(false);
    let mut audio = Vec::new();
    while audio.len() < length as usize {
        let start = audio.len() as u64;
        let window = decoder
            .decode_window(start, (length - start).min(4096) as u32, &cancelled)
            .unwrap();
        audio.extend(window.left);
    }
    // The test tone begins at t=0. Including the encoder delay shifts its phase.
    let sine = |i: usize| (std::f32::consts::TAU * 440.0 * i as f32 / 48_000.0).sin();
    let correlation: f32 = (0..4096).map(|i| audio[i] * sine(i)).sum();
    assert!(correlation > 350.0, "unexpected Opus phase: {correlation}");
    for frame in [48_000, 320, 95_988, length - 512] {
        let seeked = decoder.decode_window(frame, 512, &cancelled).unwrap();
        let repeated = decoder.decode_window(frame, 512, &cancelled).unwrap();
        assert_eq!(seeked.left, repeated.left);
        let reference = &audio[frame as usize..][..512];
        let mse: f32 = seeked
            .left
            .iter()
            .zip(reference)
            .map(|(a, b)| (a - b).powi(2))
            .sum::<f32>()
            / 512.0;
        assert!(mse < 0.0001, "Opus seek at {frame} differs by {mse}");
    }
    assert!(decoder.decode_window(length, 1, &cancelled).is_err());
}

#[test]
fn short_ogg_opus_has_one_audible_timeline_and_duplicates_mono() {
    let path = fixture("mono.oga");
    let info = inspect_audio_file(&path).unwrap();
    assert_eq!(info.codec, CompressedCodec::Opus);
    assert_eq!((info.channels, info.sample_rate), (1, 48_000));
    assert_eq!(info.declared_frames, Some(12_000));
    let mut decoder = CompressedTrackDecoder::open_audio(&path, info.track_id).unwrap();
    let cancelled = AtomicBool::new(false);
    let mut reference = Vec::new();
    for frame in [0, 4000, 8000] {
        reference.extend(decoder.decode_window(frame, 4000, &cancelled).unwrap().left);
    }
    let window = decoder.decode_window(11_360, 640, &cancelled).unwrap();
    assert_eq!(window.left, window.right);
    assert!(
        window
            .left
            .iter()
            .zip(&reference[11_360..])
            .all(|(a, b)| (a - b).abs() < 0.02)
    );
    assert!(window.left.iter().any(|sample| sample.abs() > 0.05));
}

#[test]
fn invalid_aiff_size_layout_and_sample_counts_fail_before_decode() {
    let root = std::env::temp_dir().join(format!("stemplayer-aiff-{}", std::process::id()));
    std::fs::create_dir(&root).unwrap();
    let path = root.join("invalid.aif");
    let mut bytes = *include_bytes!("fixtures/mono.aiff");
    for (offset, value) in [
        (7, 0),
        (11, b'C'),
        (21, 3),
        (25, 0),
        (27, 7),
        (45, 0),
        (49, 1),
    ] {
        let old = std::mem::replace(&mut bytes[offset], value);
        std::fs::write(&path, bytes).unwrap();
        assert!(inspect_audio_file(&path).is_err(), "AIFF byte {offset}");
        bytes[offset] = old;
    }
    // Chunks after SSND also count against the metadata budget.
    let mut oversized = bytes.to_vec();
    let payload = 1024 * 1024 + 2_u32;
    oversized.extend_from_slice(b"NAME");
    oversized.extend_from_slice(&payload.to_be_bytes());
    oversized.resize(oversized.len() + payload as usize, 0);
    let size = (oversized.len() - 8) as u32;
    oversized[4..8].copy_from_slice(&size.to_be_bytes());
    std::fs::write(&path, oversized).unwrap();
    assert_eq!(
        inspect_audio_file(&path).unwrap_err().code,
        stemplayer_domain::ErrorCode::MetadataTooLarge
    );
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn mono_is_duplicated_and_stereo_is_preserved() {
    let cancelled = AtomicBool::new(false);
    let mono = fixture("mono.wav");
    let mono_info = inspect_audio_file(&mono).unwrap();
    let mono_window = CompressedTrackDecoder::open_audio(&mono, mono_info.track_id)
        .unwrap()
        .decode_window(0, 512, &cancelled)
        .unwrap();
    assert_eq!(mono_window.left, mono_window.right);

    let stereo = fixture("stereo-float.wav");
    let stereo_info = inspect_audio_file(&stereo).unwrap();
    let stereo_window = CompressedTrackDecoder::open_audio(&stereo, stereo_info.track_id)
        .unwrap()
        .decode_window(0, 512, &cancelled)
        .unwrap();
    assert!(
        stereo_window
            .left
            .iter()
            .zip(&stereo_window.right)
            .any(|(left, right)| left != right)
    );
}

#[test]
fn invalid_tracks_duration_cancellation_and_replacement_are_rejected() {
    for name in ["corrupt.mp3", "multichannel.wav", "multi-track.m4a"] {
        assert!(inspect_audio_file(&fixture(name)).is_err(), "{name}");
    }

    let source = fixture("stereo.flac");
    let info = inspect_audio_file(&source).unwrap();
    let mut decoder = CompressedTrackDecoder::open_audio(&source, info.track_id).unwrap();
    assert!(
        decoder
            .decode_window(0, 64, &AtomicBool::new(true))
            .is_err()
    );

    let target = std::env::temp_dir().join(format!(
        "stemplayer-audio-replacement-{}-{}.flac",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    std::fs::copy(source, &target).unwrap();
    let info = inspect_audio_file(&target).unwrap();
    let mut decoder = CompressedTrackDecoder::open_audio(&target, info.track_id).unwrap();
    let mut bytes = std::fs::read(&target).unwrap();
    bytes.push(0);
    std::fs::write(&target, bytes).unwrap();
    assert!(
        decoder
            .decode_window(0, 64, &AtomicBool::new(false))
            .is_err()
    );
    std::fs::remove_file(target).unwrap();
}
