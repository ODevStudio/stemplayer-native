use super::{MAX_PATH_BYTES, MAX_PLAYLIST_ITEMS, PlaylistItem, discover_local, error};
use crate::local_media::{classify, wav_role};
use std::collections::BTreeMap;
use std::fs;
use std::io::{Read, Write};
use std::path::{Component, Path, PathBuf};
use stemplayer_domain::PlayerError;
use stemplayer_format::{FileIdentity, safe_basename};

const MAX_BYTES: usize = 1024 * 1024;
const MAX_DEPTH: usize = 32;

pub(crate) fn is_playlist(path: &Path) -> bool {
    path.extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case("m3u8") || ext.eq_ignore_ascii_case("m3u"))
}

fn playlist_folder(path: &Path) -> Option<&Path> {
    if !is_playlist(path) || !path.is_absolute() {
        return None;
    }
    #[cfg(windows)]
    if !matches!(path.components().next()?, Component::Prefix(prefix)
        if matches!(prefix.kind(), std::path::Prefix::Disk(_)))
    {
        return None;
    }
    safe_basename(path.file_name()?.to_str()?).ok()?;
    path.parent()
}

fn relative_entry(parent: &Path, path: &Path) -> Result<PathBuf, PlayerError> {
    let invalid = || error("Playlist tracks must be local files inside the playlist folder");
    let relative = if path.is_absolute() {
        path.strip_prefix(parent).map_err(|_| invalid())?
    } else {
        path
    };
    if relative.as_os_str().len() > MAX_PATH_BYTES || classify(relative).is_none() {
        return Err(invalid());
    }
    let mut entry = PathBuf::new();
    let mut parts = relative
        .components()
        .filter(|part| *part != Component::CurDir)
        .enumerate()
        .peekable();
    while let Some((depth, part)) = parts.next() {
        match part {
            Component::Normal(name) if depth < MAX_DEPTH => {
                let text = name.to_str().ok_or_else(invalid)?;
                safe_basename(text).map_err(|_| invalid())?;
                entry.push(name);
            }
            _ => return Err(invalid()),
        }
        let full = parent.join(&entry);
        if full.to_str().is_none_or(|text| text.len() > MAX_PATH_BYTES) {
            return Err(invalid());
        }
        let meta =
            fs::symlink_metadata(full).map_err(|_| error("A playlist track is unavailable"))?;
        let valid_type = if parts.peek().is_some() {
            meta.is_dir()
        } else {
            meta.is_file()
        };
        if !valid_type {
            return Err(invalid());
        }
        #[cfg(windows)]
        {
            use std::os::windows::fs::MetadataExt;
            if meta.file_attributes() & 0x400 != 0 {
                return Err(invalid());
            }
        }
    }
    Ok(entry)
}

// Role-suffixed WAVs resolve to a single row represented by the drums file.
fn key(path: &Path) -> PathBuf {
    match wav_role(path) {
        Some((prefix, _)) => path.with_file_name(format!("{prefix}.drums.wav")),
        None => path.to_owned(),
    }
}

pub(super) fn load(path: &Path) -> Result<Vec<PlaylistItem>, PlayerError> {
    let parent = playlist_folder(path).ok_or_else(|| error("Choose a local playlist file"))?;
    let (file, identity) = FileIdentity::open(path)?;
    if identity.len() > MAX_BYTES as u64 {
        return Err(error("Playlist exceeds 1 MiB"));
    }
    let mut text = String::new();
    (&file)
        .take(MAX_BYTES as u64 + 1)
        .read_to_string(&mut text)
        .map_err(|_| error("A UTF-8 playlist is required"))?;
    identity.ensure_file(&file)?;
    if text.len() != identity.len() as usize {
        return Err(error("Playlist changed during import"));
    }
    let mut sources = Vec::new();
    let mut order = BTreeMap::new();
    for line in text.trim_start_matches('\u{feff}').lines() {
        if line.starts_with("#EXT-X-") {
            return Err(error("Streaming playlists are not local track lists"));
        }
        if line.trim().is_empty() || line.starts_with('#') {
            continue;
        }
        if sources.len() == MAX_PLAYLIST_ITEMS || line.len() > MAX_PATH_BYTES {
            return Err(error("Playlist exceeds the track or path limit"));
        }
        let portable = line.replace('\\', "/");
        let relative = relative_entry(parent, Path::new(&portable))?;
        let source = parent.join(relative);
        order.entry(key(&source)).or_insert(sources.len());
        sources.push(source);
    }
    let mut items = discover_local(&sources)?;
    items.sort_by_cached_key(|item| order.get(&key(&item.source)).copied());
    if items.is_empty()
        || items.len() != order.len()
        || items
            .iter()
            .any(|item| !order.contains_key(&key(&item.source)))
    {
        return Err(error("The playlist contains missing or incomplete tracks"));
    }
    Ok(items)
}

pub(crate) fn save(path: &Path, sources: &[PathBuf]) -> Result<(), &'static str> {
    if sources.is_empty() || sources.len() > MAX_PLAYLIST_ITEMS {
        return Err("Choose a new .m3u8 or .m3u file");
    }
    let parent = playlist_folder(path).ok_or("Choose a new local .m3u8 or .m3u file")?;
    let mut output = String::from("#EXTM3U\n");
    for source in sources {
        let relative = relative_entry(parent, source)
            .map_err(|_| "Save the playlist in a folder containing all tracks")?;
        let entry = relative.to_str().ok_or("Track filename is not Unicode")?;
        if entry.len() + 2 > MAX_PATH_BYTES {
            return Err("Playlist path is too long");
        }
        output.push_str("./");
        output.push_str(&entry.replace(std::path::MAIN_SEPARATOR, "/"));
        output.push('\n');
        if output.len() > MAX_BYTES {
            return Err("Playlist exceeds 1 MiB");
        }
    }
    let mut file = fs::File::create_new(path).map_err(|err| match err.kind() {
        std::io::ErrorKind::AlreadyExists => "Playlist exists: choose a new filename",
        _ => "Cannot create playlist",
    })?;
    file.write_all(output.as_bytes())
        .and_then(|_| file.sync_all())
        .map_err(|_| "Could not finish saving the playlist")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::playlist::discover;

    struct Scratch(PathBuf);
    impl Scratch {
        fn new() -> Self {
            let path = std::env::temp_dir().join(format!(
                "stemplayer-m3u-{}-{}",
                std::process::id(),
                fastrand::u64(..)
            ));
            fs::create_dir(&path).unwrap();
            Self(path)
        }
    }

    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn playlist_round_trip_preserves_order_unicode_and_literal_hash_names() {
        let scratch = Scratch::new();
        let root = &scratch.0;
        fs::create_dir(root.join("DJ set")).unwrap();
        let first = root.join("DJ set").join("Z\u{fc}rich.opus");
        let second = root.join("#A.AIF");
        fs::write(&first, []).unwrap();
        fs::write(&second, []).unwrap();
        let file = root.join("mix.m3u8");
        let sources = [first, second];
        save(&file, &sources).unwrap();
        let saved = fs::read_to_string(&file).unwrap();
        assert_eq!(saved, "#EXTM3U\n./DJ set/Z\u{fc}rich.opus\n./#A.AIF\n");
        assert!(save(&file, &sources).is_err());
        assert_eq!(fs::read_to_string(&file).unwrap(), saved);
        let items = discover(&[file]).unwrap();
        assert_eq!(
            items
                .into_iter()
                .map(|item| item.source)
                .collect::<Vec<_>>(),
            sources
        );
    }

    #[test]
    fn absolute_paths_must_stay_inside_the_folder_and_depth_round_trips() {
        let scratch = Scratch::new();
        let root = &scratch.0;
        let file = root.join("mix.m3u");
        let outside = root.join("other.mp3");
        let mut folder = root.clone();
        for _ in 1..MAX_DEPTH {
            folder.push("s");
        }
        fs::create_dir_all(&folder).unwrap();
        let song = folder.join("song.ogg");
        fs::write(&song, []).unwrap();
        fs::write(&outside, []).unwrap();
        save(&file, std::slice::from_ref(&song)).unwrap();
        assert_eq!(load(&file).unwrap()[0].source, song);
        fs::write(&file, song.to_str().unwrap()).unwrap();
        assert_eq!(load(&file).unwrap()[0].source, song);
        fs::write(folder.join("inner.m3u8"), outside.to_str().unwrap()).unwrap();
        assert!(load(&folder.join("inner.m3u8")).is_err());
        fs::create_dir(folder.join("deep")).unwrap();
        let deep = folder.join("deep").join("song.opus");
        fs::write(&deep, []).unwrap();
        fs::write(&file, deep.to_str().unwrap()).unwrap();
        assert!(load(&file).is_err());
    }

    #[test]
    fn import_accepts_foobar_style_relative_entries_and_deduplicates_bundles() {
        let scratch = Scratch::new();
        let root = &scratch.0;
        fs::create_dir(root.join("set")).unwrap();
        fs::write(root.join("a.mp3"), []).unwrap();
        for role in ["drums", "bass", "vocals", "other"] {
            fs::write(root.join("set").join(format!("Z.{role}.wav")), []).unwrap();
        }
        let path = root.join("import.M3U");
        fs::write(
            &path,
            "\u{feff}#EXTM3U\r\n#EXTINF:5,Track\r\nset\\Z.bass.wav\r\na.mp3\r\nset/Z.drums.wav\r\n",
        )
        .unwrap();
        let items = load(&path).unwrap();
        assert_eq!(items.len(), 2);
        assert_eq!(items[0].label, "Z");
        assert_eq!(items[1].label, "a");
    }

    #[test]
    fn untrusted_references_and_excess_input_fail_without_partial_import() {
        let scratch = Scratch::new();
        let root = &scratch.0;
        let path = root.join("mix.m3u8");
        fs::write(root.join("a.mp3"), []).unwrap();
        fs::create_dir(root.join("fake.flac")).unwrap();
        for bad in [
            "../a.mp3",
            r"..\a.mp3",
            "https://example.invalid/a.mp3",
            "file:///a.mp3",
            r"\\server\share\a.mp3",
            r"\\?\C:\a.mp3",
            "a.mp3:bad.flac",
            "mix.m3u8",
            "X.m3u",
            "fake.flac",
            "a\0.mp3",
            "#EXT-X-TARGETDURATION:5",
            "missing.aif",
        ] {
            fs::write(&path, format!("a.mp3\n{bad}\n")).unwrap();
            assert!(load(&path).is_err(), "{bad}");
        }
        fs::write(&path, "a.mp3\n".repeat(MAX_PLAYLIST_ITEMS + 1)).unwrap();
        assert!(load(&path).is_err());
        fs::write(&path, vec![b'#'; MAX_BYTES + 1]).unwrap();
        assert!(load(&path).is_err());
        fs::write(&path, [0xff, 0xff]).unwrap();
        assert!(load(&path).is_err());
        assert!(discover(&[path.clone(), root.join("a.mp3")]).is_err());
        assert_eq!(discover(std::slice::from_ref(root)).unwrap().len(), 1);
    }

    #[cfg(unix)]
    #[test]
    fn import_does_not_follow_links_inside_the_playlist_folder() {
        let scratch = Scratch::new();
        let root = &scratch.0;
        let path = root.join("mix.m3u8");
        fs::write(root.join("a.mp3"), []).unwrap();
        std::os::unix::fs::symlink(root, root.join("link")).unwrap();
        fs::write(&path, "link/a.mp3").unwrap();
        assert!(load(&path).is_err());
    }
}
