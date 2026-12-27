use super::*;
use crate::local_media::{LocalMedia, classify};

pub(super) fn open_local_session(
    path: &Path,
    generation: GenerationId,
    cancelled: &AtomicBool,
) -> Result<PlaybackSession, PlayerError> {
    if cancelled.load(Ordering::Acquire) {
        return Err(PlayerError::new(
            ErrorCode::BundleAborted,
            "Source operation was cancelled",
        ));
    }
    match classify(path) {
        Some(LocalMedia::StemMp4) => PlaybackSession::open_compressed(path, generation, cancelled),
        Some(LocalMedia::M4a) => {
            match PlaybackSession::open_compressed(path, generation, cancelled) {
                Err(error) if error.code != ErrorCode::BundleAborted => {
                    PlaybackSession::open_audio_cancelled(path, generation, cancelled)
                }
                result => result,
            }
        }
        Some(LocalMedia::Audio) => {
            PlaybackSession::open_audio_cancelled(path, generation, cancelled)
        }
        None if !path.is_dir() => Err(PlayerError::new(
            ErrorCode::CodecUnsupported,
            "Selected file is not a supported audio or stem source",
        )),
        Some(LocalMedia::Manifest | LocalMedia::StemWav) | None => {
            let group = stemplayer_platform::select_local_source(path)?;
            let bundle = StudioBundle::inspect(group, false, cancelled)?;
            PlaybackSession::new(bundle, generation)
        }
    }
}

pub(super) fn waveform_fingerprint(
    session: &PlaybackSession,
) -> Result<SourceFingerprint, PlayerError> {
    let evidence = session
        .fingerprint_inputs()
        .into_iter()
        .map(|(descriptor, path)| SourceEvidence::from_path(&path, descriptor))
        .collect::<Result<Vec<_>, _>>()?;
    SourceFingerprint::from_evidence(&evidence)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::studio_controller::lifecycle_tests::harness;

    fn render(engine: &mut PlaybackEngine, output: &mut [StereoFrame]) -> usize {
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            let rendered = engine.render(output).unwrap();
            if rendered > 0 {
                return rendered;
            }
            assert!(Instant::now() < deadline, "Audio decoder stalled");
            thread::yield_now();
        }
    }

    #[test]
    fn ogg_vorbis_waveform_playback_and_seeks_agree_through_the_last_frame() {
        check_playback("stereo.ogg", false);
    }

    #[test]
    fn aiff_and_opus_analyze_play_and_seek_through_the_last_audible_frame() {
        assert_eq!(check_playback("mono.aiff", false), 4410);
        assert_eq!(check_playback("mono.oga", true), 12_000);
        assert_eq!(check_playback("stereo.opus", true), 130_080);
    }

    fn check_playback(name: &str, opus: bool) -> i64 {
        let path = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../crates/stemplayer-decode/tests/fixtures")
            .join(name);
        let (controller, _) = harness();
        let mut state = WorkerState::new(None, false);
        state
            .open(path.to_str().unwrap(), &controller.shared)
            .unwrap();
        let deadline = Instant::now() + Duration::from_secs(5);
        while state.analysis.is_some() {
            assert!(Instant::now() < deadline);
            state.analyze(&controller.shared).unwrap();
        }
        let snapshot = controller.latest_snapshot();
        assert_eq!(snapshot.details().waveform, WaveformState::Ready);
        assert!(snapshot.details().error.is_none());
        let end = snapshot.source().unwrap().end_frame_exclusive;
        assert_eq!(
            controller.latest_waveform().unwrap().analyzed_end_frame,
            end
        );

        let engine = state.engine_mut().unwrap();
        engine.play().unwrap();
        let mut decoded = Vec::new();
        let mut block = [StereoFrame::default(); RENDER_FRAMES];
        while !engine.source_exhausted() {
            let count = render(engine, &mut block);
            decoded.extend_from_slice(&block[..count]);
        }
        assert_eq!(decoded.len() as i64, end.get());
        assert!(decoded.iter().any(|frame| frame.left != 0.0));
        for start in [decoded.len() / 2, 256, decoded.len() - 128] {
            engine.seek(SourceFrame::new(start as i64)).unwrap();
            assert_eq!(render(engine, &mut block[..128]), 128);
            let reference = &decoded[start..start + 128];
            if opus {
                // A predictive decoder starting from bounded preroll may differ slightly.
                for (actual, expected) in block.iter().zip(reference) {
                    assert!((actual.left - expected.left).abs() < 0.04);
                    assert!((actual.right - expected.right).abs() < 0.04);
                }
            } else {
                assert_eq!(&block[..128], reference);
            }
        }
        assert!(engine.finish_if_output_drained(0).unwrap());
        end.get()
    }
}
