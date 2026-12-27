use crate::local_media::{LocalMedia, classify};
use std::path::Path;
use std::sync::atomic::AtomicBool;
use stemplayer_decode::{CompressedCodec, inspect_audio_file, inspect_compressed_container};
use stemplayer_domain::{ErrorCode, PlayerError, TrackRole};

struct Properties {
    format: &'static str,
    bits: Option<u16>,
    channels: u8,
    rate: u32,
    frames: u64,
    master: Option<bool>,
    bundle_bytes: Option<u64>,
}

fn codec_name(codec: CompressedCodec) -> &'static str {
    match codec {
        CompressedCodec::AacLc => "AAC-LC",
        CompressedCodec::Alac => "ALAC",
        CompressedCodec::Flac => "FLAC",
        CompressedCodec::Mp3 => "MP3",
        CompressedCodec::Opus => "Opus",
        CompressedCodec::Pcm => "PCM",
        CompressedCodec::Vorbis => "Vorbis",
    }
}

// Inspect on demand without building an engine or disturbing active playback.
fn inspect(path: &Path) -> Result<Properties, PlayerError> {
    let cancelled = AtomicBool::new(false);
    let kind = classify(path)
        .ok_or_else(|| PlayerError::new(ErrorCode::CodecUnsupported, "Unsupported audio file"))?;
    if matches!(kind, LocalMedia::StemMp4 | LocalMedia::M4a) {
        match inspect_compressed_container(path, &cancelled) {
            Ok(container) => {
                let first = &container.tracks[0].info;
                let uniform = container
                    .tracks
                    .iter()
                    .all(|track| track.info.codec == first.codec);
                let bits = first.bits_per_sample.filter(|&bits| {
                    container
                        .tracks
                        .iter()
                        .all(|track| track.info.bits_per_sample == Some(bits))
                });
                return Ok(Properties {
                    format: if uniform {
                        codec_name(first.codec)
                    } else {
                        "AAC-LC / ALAC"
                    },
                    bits: bits.map(u16::from),
                    channels: 2,
                    rate: container.sample_rate,
                    frames: container
                        .end_frame_exclusive
                        .get()
                        .abs_diff(container.start_frame.get()),
                    master: Some(
                        container
                            .tracks
                            .iter()
                            .any(|track| track.role == TrackRole::Master),
                    ),
                    bundle_bytes: None,
                });
            }
            Err(error) if kind == LocalMedia::StemMp4 => return Err(error),
            Err(_) => {}
        }
    }
    if matches!(kind, LocalMedia::Manifest | LocalMedia::StemWav) {
        let group = stemplayer_platform::select_local_source(path)?;
        let bundle = stemplayer_format::StudioBundle::inspect(group, false, &cancelled)?;
        let report = bundle.report();
        let bits = report
            .tracks
            .first()
            .map(|track| track.bits_per_sample)
            .filter(|&bits| {
                report
                    .tracks
                    .iter()
                    .all(|track| track.bits_per_sample == bits)
            });
        let bytes = report
            .tracks
            .iter()
            .filter_map(|track| bundle.track(track.role))
            .map(|track| track.info().identity.len())
            .sum();
        return Ok(Properties {
            format: "Studio WAV",
            bits,
            channels: 2,
            rate: report.sample_rate,
            frames: report.frames,
            master: Some(report.has_master),
            bundle_bytes: Some(bytes),
        });
    }
    let info = inspect_audio_file(path)?;
    Ok(Properties {
        format: codec_name(info.codec),
        bits: info.bits_per_sample.map(u16::from),
        channels: info.channels,
        rate: info.sample_rate,
        frames: info.declared_frames.ok_or_else(|| {
            PlayerError::new(ErrorCode::TimelineInvalid, "Unknown audio duration")
        })?,
        master: None,
        bundle_bytes: None,
    })
}

pub(crate) fn describe(path: &Path) -> Result<String, PlayerError> {
    let info = inspect(path)?;
    let millis = (u128::from(info.frames) * 1000) / u128::from(info.rate);
    let mut description = format!(
        "{}\n{}:{:02}.{:03}   |   {} Hz   |   {}",
        info.format,
        millis / 60_000,
        millis / 1000 % 60,
        millis % 1000,
        info.rate,
        if info.channels == 1 { "Mono" } else { "Stereo" }
    );
    if let Some(bits) = info.bits {
        description.push_str(&format!("   |   {bits}-bit"));
    }
    if let Some(master) = info.master {
        description.push_str("\nDrums, Bass, Other, Vocals");
        if master {
            description.push_str(" + Master");
        }
    }
    if let Some(bytes) = info
        .bundle_bytes
        .or_else(|| path.metadata().ok().map(|m| m.len()))
    {
        description.push_str(&format!("\n{:.2} MiB", bytes as f64 / 1_048_576.0));
    }
    Ok(description)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn properties_are_based_on_the_file_not_the_active_session() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../crates/stemplayer-decode/tests/fixtures");
        let aiff = describe(&root.join("mono.aiff")).unwrap();
        for field in ["PCM", "44100 Hz", "Mono", "24-bit", "0:00.100", "MiB"] {
            assert!(aiff.contains(field), "{field}");
        }
        let opus = describe(&root.join("stereo.opus")).unwrap();
        assert!(opus.contains("Opus") && opus.contains("0:02.710"));
        assert!(describe(&root.join("corrupt.mp3")).is_err());
    }
}
