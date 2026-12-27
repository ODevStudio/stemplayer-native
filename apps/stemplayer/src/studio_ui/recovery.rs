use crate::playlist::Playlist;
use stemplayer_domain::{
    BoundedText, ErrorCode, GenerationId, PlayerError, PlayerSnapshot, Severity, SourceLocator,
    TransportState, WaveformState,
};

#[derive(Default)]
pub(super) struct Notices {
    waveform: Option<(u64, ErrorCode)>,
    transport: Option<(GenerationId, ErrorCode, Severity)>,
}

impl Notices {
    pub(super) fn next(&mut self, epoch: u64, snapshot: &PlayerSnapshot) -> Option<String> {
        let error = snapshot.details().error.as_ref()?;
        let notice = super::source_notice(snapshot)?;
        // A seek changes the transport generation, not the file being analyzed.
        if error.severity == Severity::Warning
            && error.code != ErrorCode::PlaybackNotReady
            && snapshot.transport_state() != TransportState::Error
        {
            let key = (epoch, error.code);
            if self.waveform.replace(key) == Some(key) {
                return None;
            }
            if snapshot.details().waveform == WaveformState::Partial {
                return Some("Waveform incomplete".to_owned());
            }
        } else {
            let key = (snapshot.generation(), error.code, error.severity);
            if self.transport.replace(key) == Some(key) {
                return None;
            }
        }
        Some(notice)
    }
}

pub(super) fn is_new_end(
    previous: Option<(GenerationId, TransportState)>,
    snapshot: &PlayerSnapshot,
) -> bool {
    snapshot.transport_state() == TransportState::Ended
        && previous != Some((snapshot.generation(), TransportState::Ended))
}

// Return true only if a playlist change needs to be presented and persisted.
pub(super) fn admit_playlist_recovery(
    playlist: &mut Playlist,
    playlist_source: bool,
    source_failed: bool,
    play: bool,
    admit: impl FnOnce(Option<SourceLocator>, bool) -> Result<bool, PlayerError>,
) -> Result<bool, PlayerError> {
    // An idle open (including startup) must not probe the rest of the
    // playlist or consume the queue when its file is unavailable.
    if playlist_source && (!source_failed || play) {
        let mut candidate = playlist.clone();
        let next = if source_failed {
            candidate.next_after_error()
        } else {
            candidate.next()
        };
        if let Some((_, path)) = next {
            let path = path.to_str().ok_or_else(|| {
                PlayerError::new(
                    ErrorCode::ManifestPathUnsafe,
                    "Source path is not valid Unicode",
                )
            })?;
            let source = SourceLocator::LocalPath(BoundedText::new(path)?);
            let admitted = admit(Some(source), play)?;
            if admitted {
                *playlist = candidate;
            }
            return Ok(admitted);
        }
    }
    if source_failed {
        admit(None, false)?;
    }
    Ok(false)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::playlist::PlaylistItem;

    #[test]
    fn a_waveform_warning_is_shown_once_per_open_and_never_masks_playback_failure() {
        let mut notices = Notices::default();
        let first = GenerationId::INITIAL;
        let seek = first.next().unwrap();
        let warning = |generation, code| {
            let mut error = PlayerError::new(code, "Synthetic warning");
            error.severity = Severity::Warning;
            let snapshot =
                PlayerSnapshot::new(TransportState::Playing, generation, None, None, vec![])
                    .unwrap();
            let mut details = snapshot.details().clone();
            details.error = Some(error);
            details.waveform = WaveformState::Partial;
            snapshot.with_details(details)
        };
        let code = ErrorCode::DecodeFailed;
        assert_eq!(
            notices.next(1, &warning(first, code)).as_deref(),
            Some("Waveform incomplete")
        );
        assert!(notices.next(1, &warning(seek, code)).is_none());
        assert!(
            notices
                .next(1, &warning(seek, ErrorCode::PlaybackNotReady))
                .is_some()
        );
        assert!(notices.next(1, &warning(seek, code)).is_none());
        let failure = super::super::playlist_error_snapshot(
            PlayerSnapshot::new(TransportState::Error, seek, None, None, vec![]).unwrap(),
            PlayerError::new(code, "Audio decode failed"),
        );
        assert_eq!(
            notices.next(1, &failure).as_deref(),
            Some("Track unavailable: Audio decode failed")
        );
        assert!(notices.next(1, &failure).is_none());
        assert!(
            notices
                .next(2, &warning(seek.next().unwrap(), code))
                .is_some()
        );
    }

    fn playlist() -> Playlist {
        let mut playlist = Playlist::default();
        playlist.append(
            (0..3)
                .map(|index| PlaylistItem {
                    label: format!("Track {index}"),
                    source: format!("track-{index}.mp3").into(),
                })
                .collect(),
        );
        playlist.select(2, true, false);
        playlist
    }

    #[test]
    fn coalesced_ends_from_distinct_generations_each_advance_once() {
        let first = GenerationId::INITIAL;
        let second = first.next().unwrap();
        let ended = |generation| {
            PlayerSnapshot::new(TransportState::Ended, generation, None, None, vec![]).unwrap()
        };
        assert!(is_new_end(None, &ended(first)));
        assert!(is_new_end(
            Some((first, TransportState::Playing)),
            &ended(first)
        ));
        assert!(!is_new_end(
            Some((first, TransportState::Ended)),
            &ended(first)
        ));
        assert!(is_new_end(
            Some((first, TransportState::Ended)),
            &ended(second)
        ));
        assert!(!is_new_end(
            Some((second, TransportState::Ended)),
            &ended(second)
        ));
    }

    #[test]
    fn stale_full_closed_and_exhausted_admission_leave_the_playlist_unchanged() {
        for source_failed in [false, true] {
            for rejection in [
                None,
                Some(ErrorCode::CommandQueueFull),
                Some(ErrorCode::PlaybackSessionClosed),
                Some(ErrorCode::ValueOutOfRange),
            ] {
                let mut playlist = playlist();
                let rows = playlist.rows();
                let sources = playlist.sources();
                let result = admit_playlist_recovery(
                    &mut playlist,
                    true,
                    source_failed,
                    true,
                    |source, play| {
                        assert_eq!(
                            source,
                            Some(SourceLocator::LocalPath(
                                BoundedText::new("track-1.mp3").unwrap()
                            ))
                        );
                        assert!(play);
                        rejection.map_or(Ok(false), |code| {
                            Err(PlayerError::new(code, "Synthetic rejection"))
                        })
                    },
                );
                assert_eq!(result.is_err(), rejection.is_some());
                if let Ok(admitted) = result {
                    assert!(!admitted);
                }
                assert_eq!(playlist.rows(), rows);
                assert_eq!(playlist.sources(), sources);
                assert_eq!(playlist.selected(), Some(2));
                assert_eq!(playlist.active_source(), Some("track-0.mp3".into()));
            }
        }
    }

    #[test]
    fn a_rejected_transition_does_not_consume_the_playback_queue() {
        let mut list = playlist();
        list.select(2, false, false);
        list.queue_selected(true);
        for admit in [false, true] {
            let committed =
                admit_playlist_recovery(&mut list, true, false, true, |source, play| {
                    assert!(play);
                    assert_eq!(
                        source,
                        Some(SourceLocator::LocalPath(
                            BoundedText::new("track-2.mp3").unwrap()
                        ))
                    );
                    Ok(admit)
                })
                .unwrap();
            assert_eq!(committed, admit);
            assert_eq!(list.row_states().nth(2).unwrap().2, i32::from(!admit));
        }
        assert_eq!(list.active(), Some(2));
    }

    #[test]
    fn failed_idle_open_never_probes_another_track_or_changes_the_selection() {
        let mut list = playlist();
        list.select(2, false, false);
        list.queue_selected(true);
        let rows = list.rows();
        let active = list.active();
        let mut unloaded = false;
        assert!(
            !admit_playlist_recovery(&mut list, true, true, false, |source, play| {
                assert_eq!(source, None);
                assert!(!play);
                unloaded = true;
                Ok(true)
            })
            .unwrap()
        );
        assert!(unloaded);
        assert_eq!(list.rows(), rows);
        assert_eq!(list.active(), active);
        assert_eq!(list.row_states().nth(2).unwrap().2, 1);
    }

    #[test]
    fn successful_recovery_commits_selection_and_associated_play_together() {
        for (source_failed, play) in [(false, false), (false, true), (true, true)] {
            let mut playlist = playlist();
            assert!(
                admit_playlist_recovery(
                    &mut playlist,
                    true,
                    source_failed,
                    play,
                    |source, admitted_play| {
                        assert_eq!(
                            source,
                            Some(SourceLocator::LocalPath(
                                BoundedText::new("track-1.mp3").unwrap()
                            ))
                        );
                        assert_eq!(admitted_play, play);
                        Ok(true)
                    },
                )
                .unwrap()
            );
            assert_eq!(playlist.selected(), Some(1));
            assert_eq!(playlist.active_source(), Some("track-1.mp3".into()));
            assert_eq!(
                playlist
                    .rows()
                    .iter()
                    .map(|(_, selected)| *selected)
                    .collect::<Vec<_>>(),
                [false, true, false]
            );
        }
    }

    #[test]
    fn exhausted_end_retains_the_source_and_unrelated_errors_only_unload() {
        let mut playlist = playlist();
        playlist.activate(2);
        assert!(
            !admit_playlist_recovery(&mut playlist, true, false, true, |_, _| {
                panic!("An exhausted normal end must not unload")
            })
            .unwrap()
        );
        let rows = playlist.rows();
        let mut unloaded = false;
        assert!(
            !admit_playlist_recovery(&mut playlist, false, true, true, |source, play| {
                assert_eq!(source, None);
                assert!(!play);
                unloaded = true;
                Ok(true)
            })
            .unwrap()
        );
        assert!(unloaded);
        assert_eq!(playlist.rows(), rows);
        assert_eq!(playlist.active_source(), Some("track-2.mp3".into()));
    }
}
