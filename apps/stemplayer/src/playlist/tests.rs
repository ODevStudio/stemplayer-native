use super::*;
use std::time::{SystemTime, UNIX_EPOCH};

#[test]
fn discovers_containers_manifests_and_role_suffixed_wav_bundles() {
    let root = std::env::temp_dir().join(format!(
        "stemplayer-playlist-{}-{}",
        std::process::id(),
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    fs::create_dir(&root).unwrap();
    fs::write(root.join("first.stem.mp4"), []).unwrap();
    for role in ["drums", "bass", "other", "vocals"] {
        fs::write(root.join(format!("second.{role}.wav")), []).unwrap();
    }
    let items = discover(std::slice::from_ref(&root)).unwrap();
    assert_eq!(
        items
            .iter()
            .map(|item| item.label.as_str())
            .collect::<Vec<_>>(),
        ["first.stem", "second"]
    );
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn playlist_scan_limit_counts_unsupported_entries() {
    let root = std::env::temp_dir().join(format!(
        "stemplayer-playlist-limit-{}-{}",
        std::process::id(),
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    fs::create_dir(&root).unwrap();
    for index in 0..=MAX_SCANNED_FILES {
        fs::create_dir(root.join(index.to_string())).unwrap();
    }

    let result = discover(std::slice::from_ref(&root));

    fs::remove_dir_all(root).unwrap();
    assert!(result.is_err());
}

#[test]
fn active_selection_is_not_reopened() {
    let mut playlist = Playlist::default();
    playlist.append(vec![PlaylistItem {
        label: "Track".to_owned(),
        source: PathBuf::from("track.stem.m4a"),
    }]);

    assert_eq!(
        playlist.activate_selected(),
        Some(PathBuf::from("track.stem.m4a"))
    );
    assert_eq!(playlist.activate_for_play(true), None);
    assert_eq!(
        playlist.activate_for_play(false),
        Some(PathBuf::from("track.stem.m4a"))
    );
}

#[test]
fn playlist_navigation_supports_previous_repeat_and_shuffle() {
    let mut playlist = Playlist::default();
    playlist.append((0..4).map(item).collect());
    playlist.activate(1);

    assert_eq!(playlist.previous(), Some((0, item(0).source)));
    assert_eq!(playlist.previous(), None);
    playlist.set_repeat(true);
    assert_eq!(playlist.previous(), Some((3, item(3).source)));
    assert_eq!(playlist.next(), Some((0, item(0).source)));
    playlist.activate(3);
    assert_eq!(playlist.next_after_error(), None);
    playlist.activate(0);

    playlist.set_repeat(false);
    playlist.set_shuffle(true);
    let shuffled = (0..3)
        .map(|_| playlist.next().unwrap().0)
        .collect::<BTreeSet<_>>();
    assert_eq!(shuffled, BTreeSet::from([1, 2, 3]));
    assert_eq!(playlist.next(), None);
}

#[test]
fn upcoming_source_matches_the_next_track_without_activating_it() {
    let mut playlist = Playlist::default();
    playlist.append((0..4).map(item).collect());
    playlist.activate(0);

    assert_eq!(playlist.upcoming_source(), Some(item(1).source));
    assert_eq!(playlist.active, Some(0));
    assert_eq!(playlist.next(), Some((1, item(1).source)));

    playlist.set_shuffle(true);
    let upcoming = playlist.upcoming_source().unwrap();
    assert_eq!(playlist.upcoming_source().unwrap(), upcoming);
    assert_eq!(playlist.active, Some(1));
    assert_eq!(playlist.next().unwrap().1, upcoming);
}

#[test]
fn failed_tracks_exhaust_the_playlist_even_with_repeat_and_shuffle() {
    for shuffle in [false, true] {
        let mut playlist = Playlist::default();
        playlist.append((0..4).map(item).collect());
        playlist.activate(0);
        playlist.set_repeat(true);
        playlist.set_shuffle(shuffle);

        let skipped = (0..3)
            .map(|_| playlist.next_after_error().unwrap().0)
            .collect::<BTreeSet<_>>();

        assert_eq!(skipped, BTreeSet::from([1, 2, 3]));
        assert_eq!(playlist.next_after_error(), None);
        assert_eq!(playlist.next_after_error(), None);
    }
}

fn item(index: usize) -> PlaylistItem {
    PlaylistItem {
        label: format!("Track {index}"),
        source: PathBuf::from(format!("track-{index}.mp3")),
    }
}

#[test]
fn append_selects_the_first_new_track_without_changing_the_active_track() {
    let mut playlist = Playlist::default();
    assert_eq!(
        playlist.append(vec![item(0), item(1)]),
        Some(item(0).source)
    );
    assert_eq!(playlist.activate(1), Some(item(1).source));
    let added = (1..600).map(item).collect();

    assert_eq!(playlist.append(added), None);
    assert_eq!(playlist.items.len(), MAX_PLAYLIST_ITEMS);
    assert_eq!(playlist.items[0], item(0));
    assert_eq!(playlist.items[1], item(1));
    assert_eq!(playlist.active, Some(1));
    assert_eq!(playlist.selected(), Some(2));
    assert_eq!(playlist.selected, BTreeSet::from([2]));
    assert_eq!(playlist.active_source(), Some(item(1).source));
    assert_eq!(playlist.append(vec![item(0), item(600)]), None);
    assert_eq!(playlist.selected(), Some(2));
    assert_eq!(playlist.active, Some(1));
}

#[test]
fn selection_supports_click_control_shift_and_select_all() {
    let mut playlist = Playlist::default();
    playlist.append((0..6).map(item).collect());

    playlist.select(1, false, false);
    assert_eq!(playlist.selected, BTreeSet::from([1]));
    playlist.select(3, true, false);
    assert_eq!(playlist.selected, BTreeSet::from([1, 3]));
    playlist.select(5, false, true);
    assert_eq!(playlist.selected, BTreeSet::from([3, 4, 5]));
    playlist.select(1, true, true);
    assert_eq!(playlist.selected, BTreeSet::from([1, 2, 3, 4, 5]));
    playlist.select(3, true, false);
    assert_eq!(playlist.selected, BTreeSet::from([1, 2, 4, 5]));
    playlist.select_all();
    assert_eq!(playlist.selected, BTreeSet::from([0, 1, 2, 3, 4, 5]));
}

#[test]
fn keyboard_navigation_preserves_selection_and_range_anchor() {
    let mut playlist = Playlist::default();
    playlist.append((0..6).map(item).collect());
    playlist.select(1, false, false);

    assert!(playlist.navigate(3, true, false));
    assert_eq!(playlist.selected(), Some(3));
    assert_eq!(playlist.selected, BTreeSet::from([1]));
    assert!(playlist.navigate(4, false, true));
    assert_eq!(playlist.selected, BTreeSet::from([1, 2, 3, 4]));
    assert!(playlist.navigate(0, true, true));
    assert_eq!(playlist.selected, BTreeSet::from([0, 1, 2, 3, 4]));
    assert!(!playlist.navigate(6, false, false));
    assert_eq!(playlist.selected(), Some(0));
    assert!(playlist.navigate(5, false, false));
    assert_eq!(playlist.selected, BTreeSet::from([5]));
    assert!(playlist.remove_selected());
    assert_eq!(playlist.items.len(), 5);
}

#[test]
fn repeating_navigation_has_bounded_shuffle_history_only() {
    for shuffle in [false, true] {
        let mut playlist = Playlist::default();
        playlist.append((0..3).map(item).collect());
        playlist.set_repeat(true);
        playlist.set_shuffle(shuffle);
        for _ in 0..MAX_PLAYLIST_ITEMS * 3 {
            assert!(playlist.next().is_some());
            assert!(playlist.history.len() <= MAX_PLAYLIST_ITEMS);
        }
        if shuffle {
            assert!(playlist.previous().is_some());
        } else {
            assert!(playlist.history.is_empty());
        }
    }
}

#[test]
fn context_selection_preserves_selected_rows() {
    let mut playlist = Playlist::default();
    playlist.append((0..4).map(item).collect());
    playlist.select(1, false, false);
    playlist.select(2, true, false);

    assert!(playlist.select_context(1));
    assert!(!playlist.select_context(1));
    assert_eq!(playlist.focused_path(), Some(item(1).source.as_path()));
    assert_eq!(playlist.selected, BTreeSet::from([1, 2]));
    playlist.select_context(3);
    assert_eq!(playlist.selected, BTreeSet::from([3]));
}

#[test]
fn queue_is_bounded_preserves_order_and_consumes_only_on_advance() {
    let mut list = Playlist::default();
    list.append((0..6).map(item).collect());
    list.select(4, false, false);
    list.select(2, true, false);
    list.queue_selected(false);
    list.queue_selected(false);
    list.select(3, false, false);
    list.queue_selected(true);
    assert_eq!(list.queued, [3, 2, 4]);
    assert_eq!(list.active_source(), Some(item(0).source));
    assert_eq!(list.upcoming_source(), Some(item(3).source));
    assert_eq!(list.upcoming_source(), Some(item(3).source));
    assert_eq!(list.next(), Some((3, item(3).source)));
    assert_eq!(list.next_after_error(), Some((2, item(2).source)));
    assert_eq!(list.next(), Some((4, item(4).source)));
    assert_eq!(list.next(), Some((5, item(5).source)));
    assert_eq!(list.previous(), Some((4, item(4).source)));
    assert_eq!(list.previous(), Some((2, item(2).source)));
    assert_eq!(
        list.sources(),
        (0..6).map(|i| format!("track-{i}.mp3")).collect::<Vec<_>>()
    );
    list.select_all();
    for _ in 0..10 {
        list.queue_selected(true);
    }
    assert_eq!(list.queued.len(), list.items.len());
    list.unqueue_selected();
    assert!(list.queued.is_empty());
}

#[test]
fn manual_activation_removal_and_moves_do_not_retarget_the_queue() {
    let mut list = Playlist::default();
    list.append((0..6).map(item).collect());
    list.select(1, false, false);
    list.select(4, false, true);
    list.queue_selected(false);
    list.move_item(1, 5);
    list.select(1, false, false);
    list.remove_selected();
    assert_eq!(list.upcoming_source(), Some(item(1).source));
    list.activate(4);
    assert_eq!(list.upcoming_source(), Some(item(3).source));
    assert_eq!(list.next().unwrap().1, item(3).source);
    assert_eq!(list.next().unwrap().1, item(4).source);
}

#[test]
fn queue_overrides_shuffle_without_playing_queued_tracks_twice() {
    let mut list = Playlist::default();
    list.append((0..6).map(item).collect());
    list.set_shuffle(true);
    list.select(4, false, false);
    list.queue_selected(true);
    assert_eq!(list.next().unwrap().0, 4);
    let remainder = (0..4)
        .map(|_| list.next().unwrap().0)
        .collect::<BTreeSet<_>>();
    assert_eq!(remainder, BTreeSet::from([1, 2, 3, 5]));
    assert_eq!(list.next(), None);
}

#[test]
fn find_wraps_in_both_directions_without_activating_a_match() {
    let mut list = Playlist::default();
    assert_eq!(list.find("anything", 1), None);
    list.append((0..4).map(item).collect());
    list.items[1].label = "\u{dc}ber".to_string();
    list.items[3].label = "Noch dar\u{fc}ber".to_string();
    assert_eq!(list.find("\u{dc}BER", 0), Some(1));
    list.select(1, false, false);
    assert_eq!(list.find("\u{fc}ber", -1), Some(3));
    assert_eq!(list.find("\u{fc}ber", 1), Some(3));
    assert_eq!(list.find("missing", 0), None);
    assert_eq!(list.active(), Some(0));
}

#[test]
fn removal_reselects_the_next_or_previous_last_item() {
    let mut playlist = Playlist::default();
    playlist.append((0..5).map(item).collect());
    playlist.activate(4);
    playlist.select(0, false, false);
    assert!(playlist.remove_selected());
    assert_eq!(playlist.selected(), Some(0));
    assert_eq!(playlist.active, Some(3));

    playlist.select(1, false, false);
    assert!(playlist.remove_selected());
    assert_eq!(playlist.selected(), Some(1));
    assert_eq!(playlist.active, Some(2));

    playlist.activate(0);
    playlist.select(2, false, false);
    assert!(playlist.remove_selected());
    assert_eq!(playlist.selected(), Some(1));
    assert_eq!(playlist.active, Some(0));
}

#[test]
fn removing_all_items_clears_playlist() {
    let mut playlist = Playlist::default();
    playlist.append((0..3).map(item).collect());
    playlist.active = None;
    playlist.select_all();

    assert!(playlist.remove_selected());
    assert!(playlist.items.is_empty());
    assert_eq!(playlist.selected(), None);
    assert_eq!(playlist.next(), None);
}

#[test]
fn removing_active_item_disables_automatic_advance() {
    let mut playlist = Playlist::default();
    playlist.append((0..4).map(item).collect());
    playlist.activate(1);
    playlist.select(1, false, false);
    playlist.select(2, true, false);

    assert!(playlist.remove_selected());
    assert_eq!(playlist.sources(), vec!["track-0.mp3", "track-3.mp3"]);
    assert_eq!(playlist.active, None);
    assert_eq!(playlist.selected(), None);
    assert_eq!(playlist.next(), None);
}

#[test]
fn moving_items_preserves_selection_focus_and_active_source() {
    let mut playlist = Playlist::default();
    playlist.append((0..5).map(item).collect());
    playlist.activate(1);
    playlist.select(3, true, false);

    assert!(playlist.move_item(1, 4));
    assert_eq!(
        playlist.sources(),
        vec![
            "track-0.mp3",
            "track-2.mp3",
            "track-3.mp3",
            "track-4.mp3",
            "track-1.mp3",
        ]
    );
    assert_eq!(playlist.selected, BTreeSet::from([2, 4]));
    assert_eq!(playlist.focus, Some(2));
    assert_eq!(playlist.anchor, Some(2));
    assert_eq!(playlist.active, Some(4));
    assert!(!playlist.move_item(4, 4));
    assert!(!playlist.move_item(8, 0));
}
#[test]
fn discovers_ordinary_formats_without_promoting_incomplete_wav_stems() {
    let root = std::env::temp_dir().join(format!(
        "stemplayer-audio-playlist-{}-{}",
        std::process::id(),
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    fs::create_dir(&root).unwrap();
    for name in [
        "one.mp3",
        "two.flac",
        "three.ogg",
        "four.oga",
        "five.wav",
        "six.AIFF",
        "seven.aif",
        "eight.OpUs",
        "incomplete.drums.wav",
    ] {
        fs::write(root.join(name), []).unwrap();
    }
    let items = discover(std::slice::from_ref(&root)).unwrap();
    assert_eq!(
        items
            .iter()
            .map(|item| item.label.as_str())
            .collect::<Vec<_>>(),
        [
            "eight", "five", "four", "one", "seven", "six", "three", "two"
        ]
    );
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn new_audio_extensions_survive_restore_without_autoplay() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let sources = ["stereo.opus", "mono.oga", "mono.aiff"]
        .map(|name| root.join(name).to_str().unwrap().to_string());
    let list = Playlist::restore(&sources, None);
    assert_eq!(list.sources(), sources);
    assert_eq!(list.active_source(), None);
}

#[test]
fn restore_preserves_offline_rows_order_focus_and_wav_bundle_labels() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("offline");
    let sources = [
        "second.flac",
        "set/drums.wav",
        "song.drums.WAV",
        "first.mp3",
        "second.flac",
    ]
    .map(|name| root.join(name).to_str().unwrap().to_owned());
    let restored = Playlist::restore(&sources, Some(&sources[3]));
    assert_eq!(restored.sources(), sources[..4]);
    assert_eq!(restored.selected(), Some(3));
    assert_eq!(restored.items[1].label, "set");
    assert_eq!(restored.items[2].label, "song");

    let fallback = Playlist::restore(&sources, Some("missing"));
    assert_eq!(fallback.selected(), Some(0));
}

#[test]
fn restore_only_accepts_bounded_local_tracks_and_never_expands_a_playlist() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let invalid = [
        "https://example.invalid/a.mp3".to_owned(),
        "file:///track.aiff".to_owned(),
        "relative.mp3".to_owned(),
        root.join("../song.mp3").display().to_string(),
        root.join("song\n.ogg").display().to_string(),
        root.join("list.m3u8").display().to_string(),
        root.join("file.txt").display().to_string(),
        root.join(format!("{}.mp3", "x".repeat(MAX_PATH_BYTES)))
            .display()
            .to_string(),
    ];
    let rejected = Playlist::restore(&invalid, Some(&invalid[0]));
    assert!(rejected.sources().is_empty());
    assert_eq!(rejected.selected(), None);

    let tracks = (0..=MAX_PLAYLIST_ITEMS)
        .map(|index| root.join(format!("{index}.mp3")).display().to_string())
        .collect::<Vec<_>>();
    let list = Playlist::restore(&tracks, Some(&tracks[MAX_PLAYLIST_ITEMS]));
    assert_eq!(list.sources(), tracks[..MAX_PLAYLIST_ITEMS]);
    assert_eq!(list.selected(), Some(0));
}
