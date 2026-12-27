use super::*;
use crate::PlaylistAction;
use std::path::PathBuf;
use std::sync::MutexGuard;

const COLLAPSED_WINDOW_HEIGHT: f32 = 298.0;

pub(super) fn restore(
    app: &AppWindow,
    playlist: &Arc<Mutex<Playlist>>,
    controller: &dyn PlayerController,
    settings: &stemplayer_platform::LocalSettings,
) {
    let mut restored = Playlist::restore(
        &settings.playlist_sources,
        settings.playlist_selected_source.as_deref(),
    );
    let Some(source) = restored.activate_selected() else {
        return;
    };
    *playlist
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner) = restored;
    present_playlist(&app.as_weak(), playlist);
    submit_playlist_source(controller, source, false);
}

pub(super) fn wire(
    app: &AppWindow,
    controller: Arc<StudioController>,
    playlist: Arc<Mutex<Playlist>>,
    settings_store: SettingsStore,
    discovery_requests: discovery::Requests,
) {
    let drop_timer = Rc::new(Timer::default());
    let dropped_paths = Rc::new(RefCell::new(Vec::new()));
    let collapsed_window_height = Rc::new(Cell::new(COLLAPSED_WINDOW_HEIGHT));

    let weak = app.as_weak();
    let current_playlist = Arc::clone(&playlist);
    let current_controller = Arc::clone(&controller);
    let current_drop_timer = Rc::clone(&drop_timer);
    let current_dropped_paths = Rc::clone(&dropped_paths);
    let current_discovery_requests = discovery_requests.clone();
    let current_collapsed_window_height = Rc::clone(&collapsed_window_height);
    let current_settings = settings_store.clone();
    app.window().on_winit_window_event(move |window, event| {
        match event {
            WindowEvent::DroppedFile(path) => {
                current_dropped_paths.borrow_mut().push(path.clone());
                current_drop_timer.stop();
                let paths = Rc::clone(&current_dropped_paths);
                let playlist = Arc::clone(&current_playlist);
                let weak = weak.clone();
                let controller = Arc::clone(&current_controller);
                let settings_store = current_settings.clone();
                let request = current_discovery_requests.begin();
                current_drop_timer.start(
                    TimerMode::SingleShot,
                    Duration::from_millis(75),
                    move || {
                        discovery::start(
                            std::mem::take(&mut *paths.borrow_mut()),
                            Arc::clone(&playlist),
                            weak.clone(),
                            controller.clone(),
                            settings_store.clone(),
                            Arc::clone(&request),
                        );
                    },
                );
            }
            WindowEvent::Focused(true) | WindowEvent::Occluded(false) => {
                if let Some(app) = weak.upgrade() {
                    let _ = app.window().take_snapshot();
                }
                window.request_redraw();
            }
            WindowEvent::Resized(size) if size.width > 0 && size.height > 0 => {
                if !window.is_maximized() {
                    let size = size.to_logical::<f32>(window.scale_factor().into());
                    if let Some(app) = weak.upgrade() {
                        if app.get_playlist_expanded() {
                            app.set_playlist_expanded_window_height(size.height);
                        } else {
                            current_collapsed_window_height.set(size.height);
                        }
                    }
                }
                window.request_redraw();
            }
            _ => {}
        }
        EventResult::Propagate
    });

    let weak = app.as_weak();
    let current_collapsed_window_height = Rc::clone(&collapsed_window_height);
    app.on_playlist_expansion_changed(move |expanded| {
        let Some(app) = weak.upgrade() else {
            return;
        };
        if app.window().is_maximized() {
            return;
        }
        let current = app.window().size().to_logical(app.window().scale_factor());
        let (expanded_height, collapsed_height, target_height) = playlist_height_transition(
            expanded,
            current.height,
            app.get_playlist_expanded_window_height(),
            current_collapsed_window_height.get(),
        );
        app.set_playlist_expanded_window_height(expanded_height);
        current_collapsed_window_height.set(collapsed_height);
        let weak = app.as_weak();
        Timer::single_shot(Duration::ZERO, move || {
            if let Some(app) = weak.upgrade()
                && !app.window().is_maximized()
            {
                app.window()
                    .set_size(slint::LogicalSize::new(current.width, target_height));
            }
        });
    });

    let weak = app.as_weak();
    let current_playlist = Arc::clone(&playlist);
    let current = Arc::clone(&controller);
    let current_settings = settings_store.clone();
    let current_discovery_requests = discovery_requests.clone();
    app.on_open_folder(move || {
        discovery::spawn_picker(
            Arc::clone(&current_playlist),
            weak.clone(),
            Arc::clone(&current),
            current_settings.clone(),
            &current_discovery_requests,
        );
    });

    let current_playlist = Arc::clone(&playlist);
    app.on_shuffle_changed(move |enabled| {
        current_playlist
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .set_shuffle(enabled);
    });

    let current_playlist = Arc::clone(&playlist);
    app.on_repeat_changed(move |enabled| {
        current_playlist
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .set_repeat(enabled);
    });

    let view = Rc::new(PlaylistView {
        window: app.as_weak(),
        playlist,
        settings: settings_store,
        requests: discovery_requests,
        controller,
    });
    let ui = view.clone();
    app.on_select_playlist_item(move |index, control, shift| {
        ui.edit(|list| list.select(index as usize, control, shift));
    });
    let ui = view.clone();
    app.on_navigate_playlist_item(move |index, control, shift| {
        ui.edit(|list| list.navigate(index as usize, control, shift));
    });
    let ui = view.clone();
    app.on_context_select_playlist_item(move |index| {
        ui.edit(|list| list.select_context(index as usize));
    });
    let ui = view.clone();
    app.on_select_all_playlist_items(move || {
        ui.edit(|list| {
            list.select_all();
            true
        });
    });
    let ui = view.clone();
    app.on_remove_playlist_items(move || ui.edit(Playlist::remove_selected));
    let ui = view.clone();
    app.on_reorder_playlist_item(move |from, to| {
        ui.edit(|list| list.move_item(from as usize, to as usize));
    });
    let ui = view.clone();
    app.on_activate_playlist_item(move |index| ui.play(|list| list.activate(index as usize)));
    let ui = view.clone();
    app.on_previous_track(move || ui.play(|list| list.previous().map(|(_, path)| path)));
    let ui = view.clone();
    app.on_next_track(move || ui.play(|list| list.next().map(|(_, path)| path)));
    let ui = view.clone();
    app.on_find_track(move |query, step| {
        let found = ui.list().find(&query, step);
        if let Some(index) = found {
            ui.edit(|list| list.select(index, false, false));
        }
        found.is_some()
    });
    let ui = view.clone();
    app.on_selected_paths(move || {
        let list = ui.list();
        let paths = list
            .selected_paths()
            .map(|path| {
                path.to_str()
                    .filter(|text| !text.chars().any(char::is_control))
            })
            .collect::<Option<Vec<_>>>();
        paths
            .map(|values| values.join("\n").into())
            .unwrap_or_default()
    });
    app.on_playlist_command(move |command| view.command(command));
}

struct PlaylistView {
    window: slint::Weak<AppWindow>,
    playlist: Arc<Mutex<Playlist>>,
    settings: SettingsStore,
    requests: discovery::Requests,
    controller: Arc<StudioController>,
}

impl PlaylistView {
    fn list(&self) -> MutexGuard<'_, Playlist> {
        self.playlist
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    fn edit(&self, change: impl FnOnce(&mut Playlist) -> bool) {
        self.requests.cancel();
        let changed = change(&mut self.list());
        if changed {
            present_playlist(&self.window, &self.playlist);
            persist_playlist(&self.settings, &self.playlist);
        }
    }

    fn play(&self, activate: impl FnOnce(&mut Playlist) -> Option<PathBuf>) {
        let path = activate(&mut self.list());
        if let Some(path) = path {
            self.requests.cancel();
            present_playlist(&self.window, &self.playlist);
            persist_playlist(&self.settings, &self.playlist);
            submit_playlist_source(self.controller.as_ref(), path, true);
        }
    }

    fn command(&self, command: PlaylistAction) {
        match command {
            PlaylistAction::PlayNext => self.list().queue_selected(true),
            PlaylistAction::Enqueue => self.list().queue_selected(false),
            PlaylistAction::Unqueue => self.list().unqueue_selected(),
            PlaylistAction::Reveal | PlaylistAction::Properties | PlaylistAction::Save => {
                if let Some(app) = self.window.upgrade() {
                    file_actions::start(&app, &self.playlist, command);
                }
                return;
            }
        }
        present_playlist(&self.window, &self.playlist);
    }
}

pub(super) fn present_playlist(window: &slint::Weak<AppWindow>, playlist: &Arc<Mutex<Playlist>>) {
    let Some(app) = window.upgrade() else { return };
    let model = app.get_playlist_items();
    let list = playlist
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let focus = list.selected().map_or(-1, |i| i as i32);
    let active = list.active().map_or(-1, |i| i as i32);
    let rows = list.row_states();
    let replace = model.row_count() != rows.len();
    let mut changes = Vec::new();
    let mut any_queued = false;
    for (index, (label, selected, queue_position)) in rows.enumerate() {
        any_queued |= selected && queue_position > 0;
        if !replace
            && model.row_data(index).is_some_and(|row| {
                row.selected == selected
                    && row.queue_position == queue_position
                    && row.label == label
            })
        {
            continue;
        }
        changes.push((
            index,
            PlaylistRow {
                label: label.into(),
                selected,
                queue_position,
            },
        ));
    }
    drop(list);

    if replace {
        app.set_playlist_items(ModelRc::new(VecModel::from(
            changes.into_iter().map(|(_, row)| row).collect::<Vec<_>>(),
        )));
    } else {
        for (index, row) in changes {
            model.set_row_data(index, row);
        }
    }
    app.set_playlist_index(focus);
    app.set_playlist_queued_selection(any_queued);
    if app.get_playlist_active_index() >= 0 {
        app.set_playlist_active_index(active);
    }
    if app.get_playlist_items().row_count() == 0 {
        app.set_playlist_finding(false);
    }
}

fn playlist_height_transition(
    expanded: bool,
    current_height: f32,
    expanded_height: f32,
    collapsed_height: f32,
) -> (f32, f32, f32) {
    if expanded {
        (expanded_height, current_height, expanded_height)
    } else {
        (current_height, collapsed_height, collapsed_height)
    }
}

pub(super) fn playlist_error_snapshot(
    snapshot: stemplayer_domain::PlayerSnapshot,
    error: PlayerError,
) -> stemplayer_domain::PlayerSnapshot {
    let mut details = snapshot.details().clone();
    details.error = Some(error);
    snapshot.with_details(details)
}

pub(super) fn submit_playlist_source(
    controller: &dyn PlayerController,
    path: std::path::PathBuf,
    play: bool,
) {
    let Some(value) = path.to_str() else {
        return;
    };
    let Ok(locator) = BoundedText::new(value) else {
        return;
    };
    if controller
        .submit(PlayerCommand::Open(SourceLocator::LocalPath(locator)))
        .is_ok()
        && play
    {
        let _ = controller.submit(PlayerCommand::Play);
    }
}

pub(super) fn persist_playlist(settings: &SettingsStore, playlist: &Arc<Mutex<Playlist>>) {
    let playlist = playlist
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let _ = settings
        .update(|settings| settings.with_playlist(playlist.sources(), playlist.selected_source()));
}

pub(super) fn activate_playlist_for_play(
    window: &slint::Weak<AppWindow>,
    playlist: &Arc<Mutex<Playlist>>,
    snapshot: &PlayerSnapshot,
) -> Option<std::path::PathBuf> {
    let source_failed = snapshot.transport_state() == TransportState::Error
        && snapshot.details().error.as_ref().is_some_and(|error| {
            matches!(error.severity, Severity::Error | Severity::Fatal)
                && matches!(
                    error.category,
                    ErrorCategory::Source | ErrorCategory::Timeline | ErrorCategory::Network
                )
        });
    let source_loaded = !source_failed
        && (snapshot.source().is_some()
            || snapshot.transport_state() == TransportState::Inspecting);
    let source = playlist
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .activate_for_play(source_loaded);
    if source.is_some() {
        present_playlist(window, playlist);
    }
    source
}

#[cfg(any(target_os = "windows", target_os = "macos", target_os = "linux"))]
pub(super) fn choose_sources() -> Option<Vec<std::path::PathBuf>> {
    rfd::FileDialog::new()
        .set_title("Open audio files or a playlist")
        .add_filter(
            "Audio and stem sources",
            crate::local_media::MEDIA_EXTENSIONS,
        )
        .add_filter("Local playlists", &["m3u8", "m3u"])
        .pick_files()
}

#[cfg(not(any(target_os = "windows", target_os = "macos", target_os = "linux")))]
pub(super) fn choose_sources() -> Option<Vec<std::path::PathBuf>> {
    std::env::var_os("STEMPLAYER_SOURCE").map(|path| vec![path.into()])
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn playlist_height_transition_remembers_both_sizes() {
        assert_eq!(
            playlist_height_transition(false, 900.0, 620.0, 298.0),
            (900.0, 298.0, 298.0)
        );
        assert_eq!(
            playlist_height_transition(true, 310.0, 900.0, 298.0),
            (900.0, 310.0, 900.0)
        );
    }
}
