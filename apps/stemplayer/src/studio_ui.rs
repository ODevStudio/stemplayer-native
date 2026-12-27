use crate::playlist::Playlist;
use crate::settings::SettingsStore;
use crate::studio_controller::{SourceSnapshot, SourceSnapshotSubscription, StudioController};
use crate::{AppWindow, PlaylistRow};
use slint::winit_030::{EventResult, WinitWindowAccessor, winit::event::WindowEvent};
use slint::{Color, ComponentHandle, Model, ModelRc, SharedString, Timer, TimerMode, VecModel};
use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::sync::{Arc, Mutex, RwLock};
use std::time::{Duration, Instant};
use stemplayer_domain::{
    BoundedText, CacheCommand, DeviceId, ErrorCategory, OutputPreference, PlayerCommand,
    PlayerController, PlayerError, PlayerSnapshot, Severity, SourceFrame, SourceLocator, StemRole,
    TransportState,
};
use stemplayer_ui::{CommandAdapter, Playhead};

mod diagnostics;
mod discovery;
mod file_actions;
mod now_playing;
mod playlist_view;
mod recovery;

use playlist_view::{
    activate_playlist_for_play, choose_sources, persist_playlist, playlist_error_snapshot,
    present_playlist, submit_playlist_source,
};

const CACHE_LIMITS_MB: [u32; 4] = [64, 256, 1_024, 4_096];

pub(crate) fn wire(
    app: &AppWindow,
    quit_on_end: bool,
    settings_store: SettingsStore,
    restore_playlist: bool,
) -> Arc<StudioController> {
    let settings = settings_store.snapshot();
    let cache = stemplayer_platform::AppPaths::discover("stemplayer-native")
        .ok()
        .and_then(|paths| {
            stemplayer_waveform::WaveformCache::new(
                paths.cache.join("waveforms-v1"),
                stemplayer_waveform::CacheConfig {
                    capacity_bytes: u64::from(settings.waveform_cache_limit_mb) * 1024 * 1024,
                    ..stemplayer_waveform::CacheConfig::default()
                },
            )
            .ok()
        })
        .map(Arc::new);
    let controller = StudioController::with_cache(cache, settings.waveform_cache_enabled);
    let commands = Arc::new(CommandAdapter::new(controller.clone()));
    let epoch = Instant::now();
    let playhead = Arc::new(Mutex::new(Playhead::from_snapshot(
        &controller.latest_snapshot(),
        Duration::ZERO,
    )));
    let gain_timer = Rc::new(Timer::default());
    let playlist = Arc::new(Mutex::new(Playlist::default()));
    let discovery_requests = discovery::Requests::default();
    let (labels, ids, selected) =
        output_device_options_from(Vec::new(), settings.selected_device.as_deref());
    if let Some(device) = ids
        .get(usize::try_from(selected).unwrap_or_default())
        .cloned()
        .flatten()
    {
        let _ = controller.submit(PlayerCommand::SelectDevice(Some(device)));
    }
    let device_ids = Arc::new(RwLock::new(ids));
    app.set_output_devices(ModelRc::new(VecModel::from(labels)));
    app.set_output_device_index(selected);
    app.set_recent_sources(recent_source_model(&settings.recent_sources));
    app.set_recent_sources_enabled(settings.recent_sources_enabled);
    app.set_waveform_cache_enabled(settings.waveform_cache_enabled);
    app.set_waveform_cache_limit_index(
        CACHE_LIMITS_MB
            .iter()
            .position(|value| *value == settings.waveform_cache_limit_mb)
            .and_then(|index| i32::try_from(index).ok())
            .unwrap_or(1),
    );
    app.set_playlist_index(-1);
    present(app, &controller.latest_snapshot());
    let weak = app.as_weak();
    let current_device_ids = Arc::clone(&device_ids);
    let selected_device = settings.selected_device.clone();
    std::thread::spawn(move || {
        let (labels, ids, selected) = output_device_options(selected_device.as_deref());
        let _ = weak.upgrade_in_event_loop(move |app| {
            let previous = usize::try_from(app.get_output_device_index())
                .ok()
                .and_then(|index| {
                    current_device_ids
                        .read()
                        .unwrap_or_else(std::sync::PoisonError::into_inner)
                        .get(index)
                        .cloned()
                });
            let selected = previous
                .and_then(|previous| ids.iter().position(|device| *device == previous))
                .and_then(|index| i32::try_from(index).ok())
                .unwrap_or(selected);
            *current_device_ids
                .write()
                .unwrap_or_else(std::sync::PoisonError::into_inner) = Arc::clone(&ids);
            app.set_output_devices(ModelRc::new(VecModel::from(labels)));
            app.set_output_device_index(selected);
        });
    });
    playlist_view::wire(
        app,
        Arc::clone(&controller),
        Arc::clone(&playlist),
        settings_store.clone(),
        discovery_requests.clone(),
    );
    let weak = app.as_weak();
    let current = Arc::clone(&controller);
    let current_settings = settings_store.clone();
    let current_discovery_requests = discovery_requests.clone();
    app.on_open_url(move |url| {
        current_discovery_requests.cancel();
        submit_url(&current, &weak, &current_settings, url.as_str());
    });

    let weak = app.as_weak();
    let current = Arc::clone(&controller);
    let current_settings = settings_store.clone();
    let current_discovery_requests = discovery_requests.clone();
    app.on_open_recent(move |index| {
        let Some(source) = usize::try_from(index).ok().and_then(|index| {
            current_settings
                .snapshot()
                .recent_sources
                .get(index)
                .cloned()
        }) else {
            return;
        };
        current_discovery_requests.cancel();
        if crate::recent_sources::is_url(&source) {
            submit_url(&current, &weak, &current_settings, &source);
        } else {
            submit_source(&current, &weak, &current_settings, source.into());
        }
    });

    let weak = app.as_weak();
    let current_settings = settings_store.clone();
    app.on_clear_recent(move || {
        if let Some(settings) = current_settings.update(|current| current.without_recent_sources())
            && let Some(app) = weak.upgrade()
        {
            app.set_recent_sources(recent_source_model(&settings.recent_sources));
        }
    });

    let weak = app.as_weak();
    let current_settings = settings_store.clone();
    app.on_set_recent_sources_enabled(move |enabled| {
        if let Some(settings) =
            current_settings.update(|current| current.with_recent_sources_enabled(enabled))
            && let Some(app) = weak.upgrade()
        {
            app.set_recent_sources(recent_source_model(&settings.recent_sources));
        }
    });

    let current = Arc::clone(&controller);
    let current_settings = settings_store.clone();
    app.on_set_waveform_cache_enabled(move |enabled| {
        let command = if enabled {
            CacheCommand::Enable
        } else {
            CacheCommand::Disable
        };
        let _ = current.submit(PlayerCommand::Cache(command));
        let _ = current_settings.update(|current| stemplayer_platform::LocalSettings {
            waveform_cache_enabled: enabled,
            ..current.clone()
        });
    });

    let current = Arc::clone(&controller);
    let current_settings = settings_store.clone();
    app.on_set_waveform_cache_limit(move |index| {
        let Some(limit_mb) = usize::try_from(index)
            .ok()
            .and_then(|index| CACHE_LIMITS_MB.get(index))
            .copied()
        else {
            return;
        };
        let _ = current.submit(PlayerCommand::Cache(CacheCommand::SetCapacityBytes(
            u64::from(limit_mb) * 1024 * 1024,
        )));
        let _ = current_settings.update(|current| stemplayer_platform::LocalSettings {
            waveform_cache_limit_mb: limit_mb,
            ..current.clone()
        });
    });

    let current = Arc::clone(&controller);
    app.on_clear_current_waveform_cache(move || {
        let _ = current.submit(PlayerCommand::Cache(CacheCommand::ClearCurrent));
    });

    let current = Arc::clone(&controller);
    app.on_clear_waveform_cache(move || {
        let _ = current.submit(PlayerCommand::Cache(CacheCommand::ClearAll));
    });

    let current = Arc::clone(&controller);
    app.on_clear_network_cache(move || {
        let _ = current.submit(PlayerCommand::Cache(CacheCommand::ClearNetworkSource));
    });

    diagnostics::wire(app, Arc::clone(&controller));

    let weak = app.as_weak();
    let current = Arc::clone(&controller);
    let current_playlist = Arc::clone(&playlist);
    let current_discovery_requests = discovery_requests.clone();
    app.on_play(move || {
        current_discovery_requests.cancel();
        let snapshot = current.latest_snapshot();
        let path = activate_playlist_for_play(&weak, &current_playlist, &snapshot);
        if let Some(path) = path {
            submit_playlist_source(current.as_ref(), path, true);
        } else {
            let _ = current.submit(PlayerCommand::Play);
        }
    });

    let current = Arc::clone(&controller);
    app.on_pause(move || {
        let _ = current.submit(PlayerCommand::Pause);
    });

    let current = Arc::clone(&controller);
    app.on_seek(move |fraction| {
        let snapshot = current.latest_snapshot();
        if let Some(source) = snapshot.source() {
            let duration = source
                .end_frame_exclusive
                .get()
                .saturating_sub(source.start_frame.get());
            let frame = source
                .start_frame
                .get()
                .saturating_add((fraction.clamp(0.0, 1.0) * duration as f32) as i64);
            let _ = current.submit(PlayerCommand::SeekFrame(SourceFrame::new(frame)));
        }
    });

    let commands_for_gain = Arc::clone(&commands);
    let gain_timer_for_preview = Rc::clone(&gain_timer);
    app.on_set_gain(move |index, value| {
        if let Ok(gain) = stemplayer_ui::gain_db_from_position(value) {
            if index == -1 {
                for role in StemRole::ALL {
                    commands_for_gain.preview_gain(role, gain);
                }
            } else if let Some(role) = role(index) {
                commands_for_gain.preview_gain(role, gain);
            } else {
                return;
            }
            schedule_gain_flush(&gain_timer_for_preview, Arc::clone(&commands_for_gain));
        }
    });

    let commands_for_commit = Arc::clone(&commands);
    let gain_timer_for_commit = Rc::clone(&gain_timer);
    app.on_commit_commands(move || {
        gain_timer_for_commit.stop();
        let _ = commands_for_commit.flush();
    });

    let current = Arc::clone(&controller);
    app.on_set_mute(move |index, muted| {
        if let Some(role) = role(index) {
            let _ = current.submit(PlayerCommand::SetMute { role, muted });
        }
    });

    let current = Arc::clone(&controller);
    let commands_for_reset = Arc::clone(&commands);
    let gain_timer_for_reset = Rc::clone(&gain_timer);
    app.on_reset_mix(move || {
        gain_timer_for_reset.stop();
        let _ = commands_for_reset.flush();
        let _ = current.submit(PlayerCommand::ResetMix);
    });

    let current = Arc::clone(&controller);
    app.on_set_output_preference(move |preference| {
        let preference = match preference {
            0 => OutputPreference::Automatic,
            1 => OutputPreference::MasterReference,
            _ => OutputPreference::StemMix,
        };
        let _ = current.submit(PlayerCommand::SetOutputPreference(preference));
    });

    let current = Arc::clone(&controller);
    let device_ids_for_selection = Arc::clone(&device_ids);
    let current_settings = settings_store.clone();
    app.on_select_output_device(move |index| {
        let Some(device) = usize::try_from(index).ok().and_then(|index| {
            device_ids_for_selection
                .read()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .get(index)
                .cloned()
        }) else {
            return;
        };
        let _ = current.submit(PlayerCommand::SelectDevice(device.clone()));
        let _ = current_settings.update(|current| stemplayer_platform::LocalSettings {
            selected_device: device.map(|value| value.as_str().to_owned()),
            ..current.clone()
        });
    });

    let current = Arc::clone(&controller);
    let device_ids_for_retry = Arc::clone(&device_ids);
    app.on_retry_device(move |index| {
        let Some(device) = usize::try_from(index).ok().and_then(|index| {
            device_ids_for_retry
                .read()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .get(index)
                .cloned()
        }) else {
            return;
        };
        let _ = current.submit(PlayerCommand::SelectDevice(device));
    });

    let current = Arc::clone(&controller);
    app.on_reset_player(move || {
        discovery_requests.cancel();
        let _ = current.submit(PlayerCommand::Unload);
    });

    now_playing::listen(
        app,
        quit_on_end,
        Arc::clone(&controller),
        Arc::clone(&playlist),
        playhead,
        settings_store,
        epoch,
    );
    // Subscribe before opening: even a very fast source can publish immediately.
    if restore_playlist {
        playlist_view::restore(app, &playlist, controller.as_ref(), &settings);
    }
    controller
}

fn source_notice(snapshot: &PlayerSnapshot) -> Option<String> {
    snapshot
        .details()
        .error
        .as_ref()
        .filter(|error| {
            error.severity != Severity::Fatal
                && (error.severity == Severity::Warning
                    || matches!(
                        error.category,
                        ErrorCategory::Source | ErrorCategory::Timeline | ErrorCategory::Network
                    ))
        })
        .map(|error| {
            if snapshot.transport_state() == TransportState::Error {
                format!("Track unavailable: {}", error.summary)
            } else {
                error.summary.to_string()
            }
        })
}

fn source_notice_snapshot(snapshot: &PlayerSnapshot) -> PlayerSnapshot {
    if source_notice(snapshot).is_none() {
        return snapshot.clone();
    }
    let mut details = snapshot.details().clone();
    details.error = None;
    snapshot.with_details(details)
}

fn show_source_notice(app: &AppWindow, notice: String) {
    let notice = SharedString::from(notice);
    app.set_skip_notice(notice.clone());
    let weak = app.as_weak();
    Timer::single_shot(Duration::from_secs(4), move || {
        if let Some(app) = weak.upgrade()
            && app.get_skip_notice() == notice
        {
            app.set_skip_notice("".into());
        }
    });
}

fn present(app: &AppWindow, snapshot: &stemplayer_domain::PlayerSnapshot) {
    crate::present(app, snapshot);
}

fn role(index: i32) -> Option<StemRole> {
    usize::try_from(index)
        .ok()
        .and_then(|value| StemRole::ALL.get(value).copied())
}

fn schedule_gain_flush(timer: &Timer, commands: Arc<CommandAdapter>) {
    if !timer.running() {
        timer.start(
            TimerMode::SingleShot,
            Duration::from_millis(16),
            move || {
                let _ = commands.flush();
            },
        );
    }
}

fn output_device_options(
    selected_device: Option<&str>,
) -> (Vec<SharedString>, Arc<[Option<DeviceId>]>, i32) {
    output_device_options_from(
        stemplayer_output::enumerate_devices().unwrap_or_default(),
        selected_device,
    )
}

fn output_device_options_from(
    devices: Vec<stemplayer_output::DeviceReport>,
    selected_device: Option<&str>,
) -> (Vec<SharedString>, Arc<[Option<DeviceId>]>, i32) {
    let devices = devices
        .into_iter()
        .filter(|device| device.stereo_supported)
        .filter_map(|device| {
            let id = DeviceId::new(device.id).ok()?;
            let name = device.name.chars().take(96).collect::<String>();
            let label = device.default_configuration.map_or(name.clone(), |config| {
                format!("{name} ({} Hz)", config.minimum_sample_rate)
            });
            Some((SharedString::from(label), id))
        })
        .collect::<Vec<_>>();
    let mut labels: Vec<_> = std::iter::once(SharedString::from("System default"))
        .chain(devices.iter().map(|(label, _)| label.clone()))
        .collect();
    let mut ids = std::iter::once(None)
        .chain(devices.into_iter().map(|(_, id)| Some(id)))
        .collect::<Vec<_>>();
    let selected = selected_device.map_or(0, |selected| {
        ids.iter()
            .position(|device| {
                device
                    .as_ref()
                    .is_some_and(|device| device.as_str() == selected)
            })
            .unwrap_or_else(|| {
                let device = DeviceId::new(selected)
                    .unwrap_or_else(|_| DeviceId::truncated("unavailable-saved-output"));
                labels.push("Saved output unavailable".into());
                ids.push(Some(device));
                ids.len() - 1
            })
    });
    let selected = i32::try_from(selected).unwrap_or(-1);
    (labels, ids.into(), selected)
}

fn submit_source(
    controller: &StudioController,
    window: &slint::Weak<AppWindow>,
    settings_store: &SettingsStore,
    path: std::path::PathBuf,
) {
    let Some(value) = path.to_str() else {
        return;
    };
    let Ok(locator) = BoundedText::new(value) else {
        return;
    };
    if controller
        .submit(PlayerCommand::Open(SourceLocator::LocalPath(locator)))
        .is_err()
    {
        return;
    }
    if let Some(settings) = settings_store.update(|current| current.with_recent_source(value))
        && let Some(app) = window.upgrade()
    {
        app.set_recent_source_index(0);
        app.set_recent_sources(recent_source_model(&settings.recent_sources));
    }
}

fn submit_url(
    controller: &StudioController,
    window: &slint::Weak<AppWindow>,
    settings_store: &SettingsStore,
    value: &str,
) {
    let value = match crate::recent_sources::validated_url(value) {
        Ok(value) => value,
        Err(error) => {
            if let Some(app) = window.upgrade() {
                show_source_notice(&app, error.summary.to_string());
            }
            return;
        }
    };
    let Ok(locator) = BoundedText::new(&value) else {
        return;
    };
    if controller
        .submit(PlayerCommand::Open(SourceLocator::HlsUrl(locator)))
        .is_err()
    {
        return;
    }
    if let Some(settings) = settings_store.update(|current| current.with_recent_source(&value))
        && let Some(app) = window.upgrade()
    {
        app.set_recent_source_index(0);
        app.set_recent_sources(recent_source_model(&settings.recent_sources));
    }
}

fn recent_source_model(sources: &[String]) -> ModelRc<SharedString> {
    ModelRc::new(VecModel::from(
        sources
            .iter()
            .map(|value| recent_source_label(value))
            .collect::<Vec<_>>(),
    ))
}

fn recent_source_label(value: &str) -> SharedString {
    crate::recent_sources::label(value).into()
}

#[cfg(test)]
mod regression_tests;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn missing_and_legacy_saved_outputs_never_select_system_default() {
        for saved in ["endpoint-v1-missing", "device-1", &"x".repeat(129)] {
            let (_, ids, selected) = output_device_options_from(Vec::new(), Some(saved));
            assert_eq!(selected, 1);
            assert!(ids[1].is_some());
            assert_eq!(ids[0], None);
        }
        let (_, ids, selected) = output_device_options_from(Vec::new(), None);
        assert_eq!(selected, 0);
        assert_eq!(ids.as_ref(), &[None]);
    }

    #[test]
    fn saved_output_identity_survives_reordering() {
        let report = |id: &str| stemplayer_output::DeviceReport {
            id: id.into(),
            name: "Synthetic output".into(),
            is_default: false,
            default_configuration: None,
            supported_configurations: vec![],
            stereo_supported: true,
        };
        for devices in [
            vec![report("endpoint-v1-first"), report("endpoint-v1-second")],
            vec![report("endpoint-v1-second"), report("endpoint-v1-first")],
        ] {
            let (_, ids, selected) = output_device_options_from(devices, Some("endpoint-v1-first"));
            assert_eq!(
                ids[usize::try_from(selected).unwrap()]
                    .as_ref()
                    .unwrap()
                    .as_str(),
                "endpoint-v1-first"
            );
        }
    }

    #[test]
    fn playlist_discovery_error_uses_a_notice_and_preserves_transport() {
        let error = stemplayer_domain::PlayerError::new(
            stemplayer_domain::ErrorCode::ManifestInvalid,
            "Dropped source is unavailable",
        )
        .with_user_action("Choose supported stem files");
        let snapshot = playlist_error_snapshot(
            stemplayer_domain::PlayerSnapshot::empty(TransportState::Empty),
            error,
        );
        let model =
            stemplayer_ui::PresentationModel::from_snapshot(&source_notice_snapshot(&snapshot));

        assert_eq!(
            source_notice(&snapshot).as_deref(),
            Some("Dropped source is unavailable")
        );
        assert!(model.error_banner.is_none());
        assert_eq!(snapshot.transport_state(), TransportState::Empty);
        assert_eq!(
            snapshot.details().error.as_ref().unwrap().code,
            stemplayer_domain::ErrorCode::ManifestInvalid
        );
    }

    #[test]
    fn source_and_timeline_failures_use_notices_without_a_blocking_banner() {
        for code in [
            stemplayer_domain::ErrorCode::CodecUnsupported,
            stemplayer_domain::ErrorCode::TimelineInvalid,
            stemplayer_domain::ErrorCode::HlsHttpFailed,
        ] {
            let snapshot = playlist_error_snapshot(
                PlayerSnapshot::empty(TransportState::Error),
                PlayerError::new(code, "Audio is unavailable"),
            );

            assert_eq!(
                source_notice(&snapshot).as_deref(),
                Some("Track unavailable: Audio is unavailable")
            );
            let presented = source_notice_snapshot(&snapshot);
            assert!(
                stemplayer_ui::PresentationModel::from_snapshot(&presented)
                    .error_banner
                    .is_none()
            );
            assert_eq!(presented.transport_state(), TransportState::Error);
            assert_eq!(snapshot.details().error.as_ref().unwrap().code, code);
        }
    }

    #[test]
    fn internal_device_and_fatal_errors_keep_their_blocking_banner() {
        for code in [
            stemplayer_domain::ErrorCode::Internal,
            stemplayer_domain::ErrorCode::FeatureUnsupported,
        ] {
            let snapshot = playlist_error_snapshot(
                PlayerSnapshot::empty(TransportState::Error),
                PlayerError::new(code, "Output failed"),
            );
            assert!(source_notice(&snapshot).is_none());
            assert!(
                stemplayer_ui::PresentationModel::from_snapshot(&source_notice_snapshot(&snapshot))
                    .error_banner
                    .is_some()
            );
        }
        let mut error =
            PlayerError::new(stemplayer_domain::ErrorCode::DecodeFailed, "Fatal failure");
        error.severity = Severity::Fatal;
        let snapshot = playlist_error_snapshot(PlayerSnapshot::empty(TransportState::Error), error);
        assert!(source_notice(&snapshot).is_none());
    }

    #[test]
    fn waveform_warnings_use_a_notice_without_disabling_playback() {
        let mut error = PlayerError::new(
            stemplayer_domain::ErrorCode::AudioDataInvalid,
            "Waveform unavailable",
        );
        error.severity = Severity::Warning;
        let snapshot = playlist_error_snapshot(PlayerSnapshot::empty(TransportState::Ready), error);

        assert_eq!(
            source_notice(&snapshot).as_deref(),
            Some("Waveform unavailable")
        );
        let model =
            stemplayer_ui::PresentationModel::from_snapshot(&source_notice_snapshot(&snapshot));
        assert!(model.error_banner.is_none());
        assert!(model.transport.play);
    }

    #[test]
    fn recent_labels_are_bounded_and_identify_the_parent() {
        let path = std::path::Path::new("music")
            .join("set")
            .join("track.stem.m4a");
        assert_eq!(
            recent_source_label(path.to_str().unwrap()),
            "track.stem.m4a (set)"
        );
        assert!(recent_source_label(&format!("C:\\{}", "a".repeat(200))).len() <= 96);
    }
}
