use super::*;

const NEXT_SOURCE_LEAD_TIME: Duration = Duration::from_secs(5);

pub(super) fn listen(
    app: &AppWindow,
    quit_on_end: bool,
    controller: Arc<StudioController>,
    playlist: Arc<Mutex<Playlist>>,
    playhead: Arc<Mutex<Playhead>>,
    settings_store: SettingsStore,
    epoch: Instant,
) {
    let mut presented_waveform = controller.latest_waveform();
    present_waveform(app, presented_waveform.as_ref());
    let weak = app.as_weak();
    let visible_playhead = Arc::clone(&playhead);
    let current = Arc::clone(&controller);
    app.on_tick(move || {
        let snapshot = current.latest_snapshot();
        let Some(source) = snapshot.source() else {
            return;
        };
        let duration = source
            .end_frame_exclusive
            .get()
            .saturating_sub(source.start_frame.get());
        if duration <= 0 {
            return;
        }
        let frame = visible_playhead
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .visible_frame(epoch.elapsed());
        if let Some(app) = weak.upgrade() {
            app.set_seek_position(
                ((frame.get() - source.start_frame.get()) as f32 / duration as f32).clamp(0.0, 1.0),
            );
        }
    });

    let subscription = controller.subscribe_source_snapshots();
    let weak = app.as_weak();
    std::thread::spawn(move || {
        let mut previous_state = None;
        let mut notices = recovery::Notices::default();
        loop {
            let evidence = receive_snapshot(&subscription, Duration::from_secs(60));
            let snapshot = evidence.snapshot().clone();
            if snapshot.generation() != controller.latest_snapshot().generation() {
                continue;
            }
            let closed = snapshot.transport_state() == TransportState::Closed;
            let finished = quit_on_end && snapshot.transport_state() == TransportState::Ended;
            let (playlist_source, upcoming_source) = {
                let mut playlist = playlist
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
                let current_playlist_source = playlist.active_path().is_some_and(|path| {
                    controller.current_source_is(path)
                        && controller.latest_snapshot().generation() == snapshot.generation()
                });
                let upcoming = (current_playlist_source && should_prepare_next(&snapshot))
                    .then(|| playlist.upcoming_source())
                    .flatten();
                (current_playlist_source, upcoming)
            };
            if let Some(source) = upcoming_source {
                let _ = controller.prepare_source(source, snapshot.generation());
            }
            let notice = notices.next(evidence.source_epoch(), &snapshot);
            let source_failed =
                notice.is_some() && snapshot.transport_state() == TransportState::Error;
            let ended =
                !quit_on_end && playlist_source && recovery::is_new_end(previous_state, &snapshot);
            let recovered = if source_failed || ended {
                let mut playlist = playlist
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
                if controller.latest_snapshot().generation() != snapshot.generation() {
                    false
                } else {
                    let playlist_source = playlist
                        .active_path()
                        .is_some_and(|path| controller.current_source_is(path));
                    let play = !source_failed || controller.play_requested();
                    recovery::admit_playlist_recovery(
                        &mut playlist,
                        playlist_source,
                        source_failed,
                        play,
                        |source, play| controller.submit_source_recovery(&evidence, source, play),
                    )
                    .unwrap_or(false)
                }
            } else {
                false
            };
            previous_state = Some((snapshot.generation(), snapshot.transport_state()));
            if recovered {
                persist_playlist(&settings_store, &playlist);
            }
            let presented_playlist = Arc::clone(&playlist);
            let playhead = Arc::clone(&playhead);
            let waveform = controller.latest_waveform();
            let waveform_changed = match (&presented_waveform, &waveform) {
                (Some(previous), Some(next)) => !Arc::ptr_eq(&previous.levels, &next.levels),
                (None, None) => false,
                _ => true,
            };
            if waveform_changed {
                presented_waveform = waveform.clone();
            }
            if weak
                .upgrade_in_event_loop(move |app| {
                    playhead
                        .lock()
                        .unwrap_or_else(std::sync::PoisonError::into_inner)
                        .update(&snapshot, epoch.elapsed());
                    present(&app, &source_notice_snapshot(&snapshot));
                    if let Some(notice) = notice {
                        show_source_notice(&app, notice);
                    }
                    if waveform_changed {
                        present_waveform(&app, waveform.as_ref());
                    }
                    if recovered {
                        present_playlist(&app.as_weak(), &presented_playlist);
                    } else {
                        // A drag or removal may have remapped the active row since the snapshot.
                        let active = if playlist_source && snapshot.source().is_some() {
                            presented_playlist
                                .lock()
                                .unwrap_or_else(std::sync::PoisonError::into_inner)
                                .active()
                                .map_or(-1, |index| index as i32)
                        } else {
                            -1
                        };
                        if app.get_playlist_active_index() != active {
                            app.set_playlist_active_index(active);
                        }
                    }
                    if finished {
                        let _ = slint::quit_event_loop();
                    }
                })
                .is_err()
            {
                break;
            }
            if closed || finished {
                break;
            }
        }
    });
}

fn receive_snapshot(
    subscription: &SourceSnapshotSubscription,
    timeout: Duration,
) -> SourceSnapshot {
    loop {
        if let Some(snapshot) = subscription.recv_timeout(timeout) {
            return snapshot;
        }
    }
}

fn present_waveform(app: &AppWindow, waveform: Option<&stemplayer_waveform::WaveformSnapshot>) {
    let rows = waveform
        .and_then(|snapshot| {
            let start = snapshot.start_frame.get();
            stemplayer_waveform::project_viewport(
                snapshot,
                start,
                snapshot.end_frame_exclusive.get(),
                800,
            )
            .ok()
        })
        .map(|geometry| geometry.rows)
        .unwrap_or_else(|| std::array::from_fn(|_| Vec::new()));
    let band_scales = [1usize, 2, 3].map(|index| {
        rows[index]
            .iter()
            .map(|peak| peak.maximum.max(0.0))
            .fold(f32::EPSILON, f32::max)
    });
    let colors = rows[0]
        .iter()
        .enumerate()
        .map(|(index, _)| {
            frequency_color(
                rows[1]
                    .get(index)
                    .map_or(0.0, |peak| peak.maximum.max(0.0) / band_scales[0]),
                rows[2]
                    .get(index)
                    .map_or(0.0, |peak| peak.maximum.max(0.0) / band_scales[1]),
                rows[3]
                    .get(index)
                    .map_or(0.0, |peak| peak.maximum.max(0.0) / band_scales[2]),
            )
        })
        .collect::<Vec<_>>();
    let [
        (drums_min, drums_max),
        (bass_min, bass_max),
        (other_min, other_max),
        (vocals_min, vocals_max),
    ] = rows.map(|row| {
        let minimum = row.iter().map(|peak| peak.minimum).collect::<Vec<_>>();
        let maximum = row.iter().map(|peak| peak.maximum).collect::<Vec<_>>();
        (
            ModelRc::new(VecModel::from(minimum)),
            ModelRc::new(VecModel::from(maximum)),
        )
    });
    app.set_drums_wave_min(drums_min);
    app.set_drums_wave_max(drums_max);
    app.set_bass_wave_min(bass_min);
    app.set_bass_wave_max(bass_max);
    app.set_other_wave_min(other_min);
    app.set_other_wave_max(other_max);
    app.set_vocals_wave_min(vocals_min);
    app.set_vocals_wave_max(vocals_max);
    app.set_ordinary_wave_colors(ModelRc::new(VecModel::from(colors)));
}

fn frequency_color(low: f32, mid: f32, high: f32) -> Color {
    let low = low.max(0.0);
    let mid = mid.max(0.0) * 1.15;
    let high = high.max(0.0) * 1.8;
    let total = low + mid + high;
    if total <= f32::EPSILON {
        return Color::from_rgb_u8(0, 120, 145);
    }

    let low_weight = (low / total).powf(1.8);
    let mid_weight = (mid / total).powf(1.8);
    let high_weight = (high / total).powf(1.8);
    let weight_total = low_weight + mid_weight + high_weight;
    let spectral_position =
        ((((mid_weight * 0.5 + high_weight) / weight_total) - 0.5) * 1.8 + 0.5).clamp(0.0, 1.0);
    let rgb = spectral_palette(spectral_position);
    let energy = (total * 2.0).sqrt().clamp(0.0, 1.0);
    let brightness = 0.72 + energy * 0.28;

    Color::from_rgb_u8(
        (rgb[0] * brightness).round() as u8,
        (rgb[1] * brightness).round() as u8,
        (rgb[2] * brightness).round() as u8,
    )
}

fn spectral_palette(position: f32) -> [f32; 3] {
    if position < 0.22 {
        mix_color([255.0, 72.0, 47.0], [255.0, 45.0, 130.0], position / 0.22)
    } else if position < 0.48 {
        mix_color(
            [255.0, 45.0, 130.0],
            [185.0, 70.0, 255.0],
            (position - 0.22) / 0.26,
        )
    } else if position < 0.72 {
        mix_color(
            [185.0, 70.0, 255.0],
            [57.0, 125.0, 255.0],
            (position - 0.48) / 0.24,
        )
    } else {
        mix_color(
            [57.0, 125.0, 255.0],
            [0.0, 205.0, 255.0],
            (position - 0.72) / 0.28,
        )
    }
}

fn mix_color(start: [f32; 3], end: [f32; 3], position: f32) -> [f32; 3] {
    [
        start[0] + (end[0] - start[0]) * position,
        start[1] + (end[1] - start[1]) * position,
        start[2] + (end[2] - start[2]) * position,
    ]
}

fn should_prepare_next(snapshot: &PlayerSnapshot) -> bool {
    if snapshot.transport_state() != TransportState::Playing {
        return false;
    }
    let (Some(source), Some(position)) = (snapshot.source(), snapshot.position()) else {
        return false;
    };
    let lead_frames = i64::from(source.sample_rate.get()) * NEXT_SOURCE_LEAD_TIME.as_secs() as i64;
    source
        .end_frame_exclusive
        .get()
        .saturating_sub(position.absolute_frame().get())
        <= lead_frames
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn frequency_color_uses_spectral_anchors() {
        let bass = frequency_color(1.0, 0.0, 0.0).to_argb_u8();
        assert_eq!((bass.red, bass.green, bass.blue), (255, 72, 47));

        let high = frequency_color(0.0, 0.0, 1.0).to_argb_u8();
        assert_eq!((high.red, high.green, high.blue), (0, 205, 255));

        let quiet = frequency_color(0.0, 0.0, 0.0).to_argb_u8();
        assert_eq!((quiet.red, quiet.green, quiet.blue), (0, 120, 145));
    }

    #[test]
    fn next_source_preparation_starts_only_in_the_last_five_playing_seconds() {
        let source = stemplayer_domain::SourceMetadata {
            display_name: stemplayer_domain::DisplayName::truncated("track.wav"),
            kind: stemplayer_domain::SourceKind::LocalAudioFile,
            has_master: false,
            sample_rate: stemplayer_domain::SampleRate::new(48_000).unwrap(),
            channel_count: stemplayer_domain::ChannelCount::new(2).unwrap(),
            start_frame: SourceFrame::new(0),
            end_frame_exclusive: SourceFrame::new(480_000),
        };
        let snapshot = |state, frame| {
            PlayerSnapshot::new(
                state,
                stemplayer_domain::GenerationId::INITIAL,
                Some(stemplayer_domain::PlaybackPosition::new(
                    SourceFrame::new(frame),
                    stemplayer_domain::Microseconds::new(0),
                )),
                Some(source.clone()),
                vec![],
            )
            .unwrap()
        };

        assert!(!should_prepare_next(&snapshot(
            TransportState::Playing,
            239_999
        )));
        assert!(should_prepare_next(&snapshot(
            TransportState::Playing,
            240_000
        )));
        assert!(!should_prepare_next(&snapshot(
            TransportState::Paused,
            240_000
        )));
    }

    #[test]
    fn snapshot_listener_survives_idle_timeouts() {
        let controller = StudioController::new();
        let subscription = controller.subscribe_source_snapshots();
        let sender = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(20));
            controller.shutdown_and_join();
        });
        let snapshot = receive_snapshot(&subscription, Duration::from_millis(1));
        sender.join().unwrap();
        assert_eq!(
            snapshot.snapshot().transport_state(),
            TransportState::Closed
        );
    }
}
