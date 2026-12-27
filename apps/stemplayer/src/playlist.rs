use crate::local_media::{LocalMedia, classify, wav_role};
use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::fs;
use std::io::Read;
use std::path::{Component, Path, PathBuf};
use stemplayer_domain::{ErrorCode, PlayerError};
use stemplayer_format::FileIdentity;

pub(crate) mod m3u;
pub(crate) mod properties;

const MAX_PLAYLIST_ITEMS: usize = stemplayer_platform::MAX_PLAYLIST_SOURCES;
// Includes the folder for the SourceLocator::LocalPath sent to the controller.
const MAX_PATH_BYTES: usize = 1024;
const MAX_SCANNED_FILES: usize = 4_096;

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct PlaylistItem {
    pub label: String,
    pub source: PathBuf,
}

#[derive(Clone, Default)]
pub struct Playlist {
    items: Vec<PlaylistItem>,
    selected: BTreeSet<usize>,
    focus: Option<usize>,
    anchor: Option<usize>,
    active: Option<usize>,
    shuffle: bool,
    repeat: bool,
    remaining: Vec<usize>,
    history: Vec<usize>,
    queued: VecDeque<usize>,
}

impl Playlist {
    pub fn append(&mut self, items: Vec<PlaylistItem>) -> Option<PathBuf> {
        let first_new_index = self.items.len();
        let activate_initial = self.active.is_none() && self.focus.is_none();
        let first_requested = items
            .first()
            .filter(|_| activate_initial)
            .map(|item| item.source.clone());
        self.extend(items);
        let selected = (first_new_index < self.items.len())
            .then_some(first_new_index)
            .or_else(|| {
                first_requested
                    .and_then(|source| self.items.iter().position(|item| item.source == source))
            });
        if let Some(index) = selected {
            self.select(index, false, false);
            if activate_initial {
                return self.activate(index);
            }
        }
        self.rebuild_shuffle();
        None
    }

    pub fn append_preserving_selection(&mut self, items: Vec<PlaylistItem>) {
        self.extend(items);
        self.rebuild_shuffle();
    }

    fn extend(&mut self, items: Vec<PlaylistItem>) {
        let mut seen = self
            .items
            .iter()
            .map(|item| item.source.clone())
            .collect::<BTreeSet<_>>();
        let available = MAX_PLAYLIST_ITEMS.saturating_sub(self.items.len());
        self.items.extend(
            items
                .into_iter()
                .filter(|item| seen.insert(item.source.clone()))
                .take(available),
        );
    }

    pub fn restore(sources: &[String], selected_source: Option<&str>) -> Self {
        // A saved playlist is an ordered list of paths, not a rescan of the
        // library. The controller validates each source when it is opened.
        let mut seen = BTreeSet::new();
        let items = sources
            .iter()
            .take(MAX_PLAYLIST_ITEMS)
            .filter(|source| source.len() <= MAX_PATH_BYTES)
            .map(Path::new)
            .filter(|path| is_local_track(path) && seen.insert(*path))
            .map(|path| PlaylistItem {
                label: file_label(path),
                source: path.to_owned(),
            })
            .collect::<Vec<_>>();
        let focus = selected_source
            .and_then(|selected| {
                items
                    .iter()
                    .position(|item| item.source == Path::new(selected))
            })
            .or_else(|| (!items.is_empty()).then_some(0));
        Self {
            items,
            selected: focus.into_iter().collect(),
            focus,
            anchor: focus,
            active: None,
            ..Self::default()
        }
    }

    #[cfg(test)]
    pub fn rows(&self) -> Vec<(String, bool)> {
        self.items
            .iter()
            .enumerate()
            .map(|(index, item)| (item.label.clone(), self.selected.contains(&index)))
            .collect()
    }

    pub fn selected(&self) -> Option<usize> {
        self.focus
    }

    pub fn active(&self) -> Option<usize> {
        self.active
    }

    pub fn row_states(&self) -> impl ExactSizeIterator<Item = (&str, bool, i32)> {
        let mut positions = [0; MAX_PLAYLIST_ITEMS];
        for (position, &index) in self.queued.iter().enumerate() {
            positions[index] = (position + 1) as i32;
        }
        self.items.iter().enumerate().map(move |(index, item)| {
            (
                item.label.as_str(),
                self.selected.contains(&index),
                positions[index],
            )
        })
    }

    pub fn focused_path(&self) -> Option<&Path> {
        Some(&self.items.get(self.focus?)?.source)
    }

    pub fn selected_paths(&self) -> impl Iterator<Item = &Path> {
        self.selected
            .iter()
            .map(|&index| self.items[index].source.as_path())
    }

    pub fn sources(&self) -> Vec<String> {
        self.items
            .iter()
            .filter_map(|item| item.source.to_str().map(str::to_owned))
            .collect()
    }

    pub fn paths(&self) -> Vec<PathBuf> {
        self.items.iter().map(|item| item.source.clone()).collect()
    }

    pub fn selected_source(&self) -> Option<String> {
        self.focused_path()?.to_str().map(str::to_owned)
    }

    pub fn active_path(&self) -> Option<&Path> {
        Some(&self.items.get(self.active?)?.source)
    }

    #[cfg(test)]
    pub fn active_source(&self) -> Option<PathBuf> {
        self.active_path().map(Path::to_owned)
    }

    pub fn select(&mut self, index: usize, control: bool, shift: bool) -> bool {
        if index >= self.items.len() {
            return false;
        }
        if !control
            && !shift
            && self.focus == Some(index)
            && self.anchor == Some(index)
            && self.selected.len() == 1
            && self.selected.contains(&index)
        {
            return false;
        }
        if shift {
            let anchor = self.anchor.or(self.focus).unwrap_or(index);
            if !control {
                self.selected.clear();
            }
            self.selected.extend(anchor.min(index)..=anchor.max(index));
        } else if control {
            if !self.selected.remove(&index) {
                self.selected.insert(index);
            }
            self.anchor = Some(index);
        } else {
            self.selected.clear();
            self.selected.insert(index);
            self.anchor = Some(index);
        }
        self.focus = Some(index);
        true
    }

    pub fn select_context(&mut self, index: usize) -> bool {
        if self.selected.contains(&index) {
            self.focus.replace(index) != Some(index)
        } else {
            self.select(index, false, false)
        }
    }

    pub fn find(&self, query: &str, step: i32) -> Option<usize> {
        let count = self.items.len();
        if count == 0 || query.is_empty() || query.len() > 1024 {
            return None;
        }
        let query = query.to_lowercase();
        let focus = self.focus.unwrap_or(0);
        (0..count)
            .map(|distance| match step {
                0 => distance,
                1 => (focus + distance + 1) % count,
                _ => (focus + count - distance - 1) % count,
            })
            .find(|&index| self.items[index].label.to_lowercase().contains(&query))
    }

    pub fn queue_selected(&mut self, first: bool) {
        self.unqueue_selected();
        if first {
            for &index in self.selected.iter().rev() {
                self.queued.push_front(index);
            }
        } else {
            self.queued.extend(self.selected.iter().copied());
        }
    }

    pub fn unqueue_selected(&mut self) {
        self.queued.retain(|index| !self.selected.contains(index));
    }

    pub fn navigate(&mut self, index: usize, control: bool, shift: bool) -> bool {
        if index >= self.items.len() {
            return false;
        }
        if control && !shift {
            self.focus.replace(index) != Some(index)
        } else {
            self.select(index, control, shift)
        }
    }

    pub fn select_all(&mut self) {
        self.selected = (0..self.items.len()).collect();
        self.focus = self.focus.or_else(|| (!self.items.is_empty()).then_some(0));
        self.anchor = self.anchor.or(self.focus);
    }

    pub fn activate(&mut self, index: usize) -> Option<PathBuf> {
        let source = self.activate_index(index)?;
        self.queued.retain(|&queued| queued != index);
        self.history.clear();
        self.rebuild_shuffle();
        Some(source)
    }

    fn activate_index(&mut self, index: usize) -> Option<PathBuf> {
        let source = self.items.get(index)?.source.clone();
        self.selected.clear();
        self.selected.insert(index);
        self.focus = Some(index);
        self.anchor = Some(index);
        self.active = Some(index);
        Some(source)
    }

    pub fn activate_selected(&mut self) -> Option<PathBuf> {
        self.activate(self.focus?)
    }

    pub fn activate_for_play(&mut self, source_loaded: bool) -> Option<PathBuf> {
        (!source_loaded || self.focus != self.active)
            .then(|| self.activate_selected())
            .flatten()
    }

    pub fn next(&mut self) -> Option<(usize, PathBuf)> {
        self.next_with_repeat(self.repeat)
    }

    pub fn next_after_error(&mut self) -> Option<(usize, PathBuf)> {
        self.next_with_repeat(false)
    }

    pub fn upcoming_source(&mut self) -> Option<PathBuf> {
        let index = self.next_index(self.repeat, false)?;
        self.items.get(index).map(|item| item.source.clone())
    }

    fn next_with_repeat(&mut self, repeat: bool) -> Option<(usize, PathBuf)> {
        let active = self.active?;
        let queued = !self.queued.is_empty();
        let index = self.next_index(repeat, true)?;
        if (self.shuffle || queued || !self.history.is_empty()) && index != active {
            if self.history.len() == MAX_PLAYLIST_ITEMS {
                self.history.remove(0);
            }
            self.history.push(active);
        }
        let source = self.activate_index(index)?;
        Some((index, source))
    }

    fn next_index(&mut self, repeat: bool, advance: bool) -> Option<usize> {
        let active = self.active?;
        if let Some(&next) = self.queued.front() {
            if advance {
                self.queued.pop_front();
                self.remaining.retain(|&index| index != next);
            }
            return Some(next);
        }
        let index = if self.shuffle {
            if self.remaining.is_empty() && repeat {
                self.rebuild_shuffle();
            }
            (if advance {
                self.remaining.pop()
            } else {
                self.remaining.last().copied()
            })
            .or_else(|| (repeat && self.items.len() == 1).then_some(active))?
        } else {
            active
                .checked_add(1)
                .filter(|index| *index < self.items.len())
                .or_else(|| repeat.then_some(0))?
        };
        Some(index)
    }

    pub fn previous(&mut self) -> Option<(usize, PathBuf)> {
        let active = self.active?;
        let index = if let Some(index) = self.history.pop() {
            if self.shuffle && !self.remaining.contains(&active) {
                self.remaining.push(active);
            }
            index
        } else if self.shuffle {
            return None;
        } else {
            active
                .checked_sub(1)
                .or_else(|| self.repeat.then(|| self.items.len() - 1))?
        };
        let source = self.activate_index(index)?;
        Some((index, source))
    }

    pub fn set_shuffle(&mut self, enabled: bool) {
        if self.shuffle != enabled {
            self.shuffle = enabled;
            self.history.clear();
            self.rebuild_shuffle();
        }
    }

    pub fn set_repeat(&mut self, enabled: bool) {
        self.repeat = enabled;
    }

    fn rebuild_shuffle(&mut self) {
        self.remaining = if self.shuffle {
            (0..self.items.len())
                .filter(|index| Some(*index) != self.active)
                .collect()
        } else {
            Vec::new()
        };
        fastrand::shuffle(&mut self.remaining);
    }

    pub fn remove_selected(&mut self) -> bool {
        if self.selected.is_empty() {
            return false;
        }
        let first = *self.selected.first().unwrap();
        let active_removed = self
            .active
            .is_some_and(|index| self.selected.contains(&index));
        let active = self
            .active
            .map(|index| index.saturating_sub(self.selected.range(..index).count()));
        self.unqueue_selected();
        for index in &mut self.queued {
            *index -= self.selected.range(..*index).count();
        }
        self.items = self
            .items
            .drain(..)
            .enumerate()
            .filter_map(|(index, item)| (!self.selected.contains(&index)).then_some(item))
            .collect();
        self.selected.clear();
        if active_removed {
            self.focus = None;
            self.anchor = None;
            self.active = None;
        } else {
            let next = (!self.items.is_empty()).then(|| first.min(self.items.len() - 1));
            self.focus = next;
            self.anchor = next;
            self.selected.extend(next);
            self.active = active;
        }
        self.history.clear();
        self.rebuild_shuffle();
        true
    }

    pub fn move_item(&mut self, from: usize, to: usize) -> bool {
        if from >= self.items.len() || to >= self.items.len() || from == to {
            return false;
        }
        let item = self.items.remove(from);
        self.items.insert(to, item);
        let remap = |index| {
            if index == from {
                to
            } else if from < to && index > from && index <= to {
                index - 1
            } else if to < from && index >= to && index < from {
                index + 1
            } else {
                index
            }
        };
        self.selected = self.selected.iter().copied().map(remap).collect();
        self.focus = self.focus.map(remap);
        self.anchor = self.anchor.map(remap);
        self.active = self.active.map(remap);
        for index in &mut self.queued {
            *index = remap(*index);
        }
        self.history.clear();
        self.rebuild_shuffle();
        true
    }
}

pub(crate) fn is_local_track(path: &Path) -> bool {
    if !path.is_absolute() || classify(path).is_none() {
        return false;
    }
    path.components().all(|part| match part {
        Component::Prefix(prefix) => matches!(prefix.kind(), std::path::Prefix::Disk(_)),
        Component::RootDir | Component::CurDir => true,
        Component::ParentDir => false,
        Component::Normal(name) => name.to_str().is_some_and(|text| {
            !text.chars().any(char::is_control) && (!cfg!(windows) || !text.contains([':', '"']))
        }),
    })
}

pub fn discover(inputs: &[PathBuf]) -> Result<Vec<PlaylistItem>, PlayerError> {
    if inputs.len() > MAX_PLAYLIST_ITEMS {
        return Err(error("Too many dropped playlist entries"));
    }
    if let [path] = inputs
        && m3u::is_playlist(path)
    {
        return m3u::load(path);
    }
    if inputs.iter().any(|path| m3u::is_playlist(path)) {
        return Err(error("Open one local playlist at a time"));
    }
    let items = discover_local(inputs)?;
    if items.is_empty() {
        return Err(error("No supported audio or complete stem sets found"));
    }
    Ok(items)
}

fn discover_local(inputs: &[PathBuf]) -> Result<Vec<PlaylistItem>, PlayerError> {
    let mut candidates = BTreeSet::new();
    // One directory pass per folder, even when a playlist lists every stem.
    // An explicitly dropped directory includes all sources (no prefix filter).
    let mut scans = BTreeMap::<&Path, Option<BTreeSet<String>>>::new();
    for input in inputs {
        let metadata = fs::symlink_metadata(input)
            .map_err(|source| error("Dropped source is unavailable").with_source(source))?;
        if metadata.file_type().is_symlink() {
            return Err(error("Dropped sources cannot be symbolic links"));
        }
        if metadata.is_dir() {
            scans.insert(input, None);
        } else if metadata.is_file() {
            candidates.insert(input.clone());
            if let Some((prefix, _)) = wav_role(input)
                && let Some(parent) = input.parent()
                && let Some(prefixes) = scans.entry(parent).or_insert_with(|| Some(BTreeSet::new()))
            {
                prefixes.insert(prefix.to_ascii_lowercase());
            }
        }
    }
    for (directory, prefixes) in scans {
        collect_directory(directory, prefixes.as_ref(), &mut candidates)?;
    }

    let mut items = Vec::new();
    let mut wav_groups = BTreeMap::<(PathBuf, String), WavGroup>::new();
    let mut manifest_files = BTreeSet::new();
    for path in candidates {
        let kind = classify(&path);
        if matches!(
            kind,
            Some(LocalMedia::Audio | LocalMedia::M4a | LocalMedia::StemMp4)
        ) {
            items.push(PlaylistItem {
                label: file_label(&path),
                source: path,
            });
        } else if kind == Some(LocalMedia::Manifest) {
            if let Some(manifest) = valid_manifest(&path) {
                let parent = path.parent().unwrap_or_else(|| Path::new("."));
                manifest_files.extend(
                    manifest
                        .tracks
                        .into_iter()
                        .map(|track| (parent.to_path_buf(), track.filename.to_ascii_lowercase())),
                );
                items.push(PlaylistItem {
                    label: file_label(&path),
                    source: path,
                });
            }
        } else if let Some((prefix, role)) = wav_role(&path) {
            let parent = path
                .parent()
                .unwrap_or_else(|| Path::new("."))
                .to_path_buf();
            let group = wav_groups.entry((parent, prefix.to_owned())).or_default();
            group.add(role, path);
        }
    }
    items.extend(wav_groups.into_iter().filter_map(|((parent, _), group)| {
        if !group.complete()
            || group.paths.iter().flatten().any(|path| {
                path.file_name()
                    .and_then(|name| name.to_str())
                    .is_some_and(|name| {
                        manifest_files.contains(&(parent.clone(), name.to_ascii_lowercase()))
                    })
            })
        {
            return None;
        }
        let source = group.paths.into_iter().flatten().next()?;
        Some(PlaylistItem {
            label: file_label(&source),
            source,
        })
    }));
    items.sort_by(|left, right| {
        left.label
            .to_ascii_lowercase()
            .cmp(&right.label.to_ascii_lowercase())
            .then_with(|| left.source.cmp(&right.source))
    });
    items.truncate(MAX_PLAYLIST_ITEMS);
    Ok(items)
}

#[derive(Default)]
struct WavGroup {
    paths: [Option<PathBuf>; 5],
}

impl WavGroup {
    fn add(&mut self, role: usize, path: PathBuf) {
        if self.paths[role].is_none() {
            self.paths[role] = Some(path);
        }
    }

    fn complete(&self) -> bool {
        self.paths[..4].iter().all(Option::is_some)
    }
}

fn collect_directory(
    directory: &Path,
    wav_prefixes: Option<&BTreeSet<String>>,
    candidates: &mut BTreeSet<PathBuf>,
) -> Result<(), PlayerError> {
    for (index, entry) in fs::read_dir(directory)
        .map_err(|source| error("Playlist folder cannot be read").with_source(source))?
        .enumerate()
    {
        if index >= MAX_SCANNED_FILES || candidates.len() >= MAX_SCANNED_FILES {
            return Err(error("Playlist folder contains too many entries"));
        }
        let entry =
            entry.map_err(|source| error("Playlist entry cannot be read").with_source(source))?;
        let file_type = entry
            .file_type()
            .map_err(|source| error("Playlist entry cannot be inspected").with_source(source))?;
        if file_type.is_symlink() || !file_type.is_file() {
            continue;
        }
        let path = entry.path();
        if wav_prefixes.is_none_or(|prefixes| {
            wav_role(&path)
                .is_some_and(|(candidate, _)| prefixes.contains(&candidate.to_ascii_lowercase()))
        }) {
            candidates.insert(path);
        }
    }
    Ok(())
}

fn valid_manifest(path: &Path) -> Option<stemplayer_format::StudioManifest> {
    let (file, identity) = FileIdentity::open(path).ok()?;
    if identity.len() > stemplayer_format::MAX_MANIFEST_BYTES as u64 {
        return None;
    }
    let mut bytes = Vec::with_capacity(identity.len() as usize);
    (&file)
        .take(stemplayer_format::MAX_MANIFEST_BYTES as u64 + 1)
        .read_to_end(&mut bytes)
        .ok()?;
    identity.ensure_file(&file).ok()?;
    stemplayer_format::parse_manifest(&bytes).ok()
}

fn file_label(path: &Path) -> String {
    if let Some((prefix, _)) = wav_role(path) {
        return if prefix.is_empty() {
            path.parent()
                .and_then(Path::file_name)
                .and_then(|name| name.to_str())
                .unwrap_or("WAV bundle")
                .to_owned()
        } else {
            prefix.to_owned()
        };
    }
    path.file_stem()
        .and_then(|name| name.to_str())
        .unwrap_or("Track")
        .to_owned()
}

fn error(summary: &str) -> PlayerError {
    PlayerError::new(ErrorCode::ManifestInvalid, summary)
        .with_user_action("Choose supported audio, stems or a local playlist")
}

#[cfg(test)]
mod tests;
