use super::{AppWindow, Playlist, show_source_notice};
use crate::PlaylistAction;
use crate::playlist::{is_local_track, m3u, properties};
use slint::ComponentHandle;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex};

enum Request {
    Reveal(PathBuf),
    Properties(PathBuf),
    Save(Vec<PathBuf>),
}

enum Feedback {
    None,
    Notice(&'static str),
    Properties(String, String),
}

pub(super) fn start(app: &AppWindow, playlist: &Arc<Mutex<Playlist>>, action: PlaylistAction) {
    if app.get_playlist_busy() {
        return;
    }
    let request = {
        let list = playlist
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        match action {
            PlaylistAction::Reveal => list.focused_path().map(|p| Request::Reveal(p.to_owned())),
            PlaylistAction::Properties => list
                .focused_path()
                .map(|p| Request::Properties(p.to_owned())),
            PlaylistAction::Save => Some(Request::Save(list.paths())),
            _ => None,
        }
    };
    let Some(request) = request else { return };
    app.set_playlist_busy(true);
    let weak = app.as_weak();
    let result = std::thread::Builder::new()
        .name("playlist-file-action".into())
        .spawn(move || {
            let feedback = execute(request).unwrap_or_else(Feedback::Notice);
            let _ = weak.upgrade_in_event_loop(move |app| {
                app.set_playlist_busy(false);
                match feedback {
                    Feedback::None => {}
                    Feedback::Notice(text) => show_source_notice(&app, text.to_owned()),
                    Feedback::Properties(title, details) => {
                        app.invoke_show_properties(title.into(), details.into())
                    }
                }
            });
        });
    if result.is_err() {
        app.set_playlist_busy(false);
        show_source_notice(app, "File action unavailable".into());
    }
}

fn execute(request: Request) -> Result<Feedback, &'static str> {
    match request {
        Request::Reveal(path) => {
            let mut command =
                reveal_command(&path).ok_or("Cannot show this track in its folder")?;
            if !path
                .symlink_metadata()
                .is_ok_and(|metadata| metadata.is_file())
            {
                return Err("The selected file is unavailable");
            }
            command
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null());
            // Explorer may keep the new process alive as the file manager.
            #[cfg(windows)]
            command
                .spawn()
                .map_err(|_| "Cannot open the track folder")?;
            #[cfg(not(windows))]
            if !command.status().is_ok_and(|status| status.success()) {
                return Err("Cannot open the track folder");
            }
            Ok(Feedback::None)
        }
        Request::Properties(path) => {
            let details =
                properties::describe(&path).map_err(|_| "Track properties are unavailable")?;
            let title = path
                .file_name()
                .and_then(|name| name.to_str())
                .filter(|name| !name.chars().any(char::is_control))
                .unwrap_or("Track properties");
            Ok(Feedback::Properties(title.to_owned(), details))
        }
        Request::Save(paths) => {
            let folder = paths
                .first()
                .and_then(|path| path.parent())
                .and_then(|parent| {
                    parent.ancestors().find(|folder| {
                        folder.is_absolute() && paths.iter().all(|path| path.starts_with(folder))
                    })
                })
                .ok_or("All tracks must share a local folder to save the playlist")?;
            let Some(mut target) = save_destination(folder) else {
                return Ok(Feedback::None);
            };
            if target.extension().is_none() {
                target.set_extension("m3u8");
            }
            m3u::save(&target, &paths)?;
            Ok(Feedback::Notice("Playlist saved"))
        }
    }
}

#[cfg(any(windows, target_os = "linux", target_os = "macos"))]
fn save_destination(folder: &Path) -> Option<PathBuf> {
    rfd::FileDialog::new()
        .set_title("Save playlist as a new file")
        .add_filter("UTF-8 playlist", &["m3u8", "m3u"])
        .set_file_name("Playlist.m3u8")
        .set_directory(folder)
        .save_file()
}

#[cfg(not(any(windows, target_os = "linux", target_os = "macos")))]
fn save_destination(_: &Path) -> Option<PathBuf> {
    None
}

// Only pass a local absolute path as a separate argument to the file manager.
// Never hand the track itself to a shell, a URI handler or its file association.
fn reveal_command(path: &Path) -> Option<Command> {
    if !is_local_track(path) {
        return None;
    }
    #[cfg(windows)]
    {
        let windows = PathBuf::from(std::env::var_os("SystemRoot")?);
        if !windows.is_absolute() {
            return None;
        }
        let mut command = Command::new(windows.join("explorer.exe"));
        command.arg("/select,").arg(path);
        Some(command)
    }
    #[cfg(target_os = "macos")]
    {
        let mut command = Command::new("/usr/bin/open");
        command.arg("-R").arg(path);
        Some(command)
    }
    #[cfg(target_os = "linux")]
    {
        let mut command = Command::new("/usr/bin/xdg-open");
        command.arg(path.parent()?);
        Some(command)
    }
    #[cfg(not(any(windows, target_os = "linux", target_os = "macos")))]
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reveal_does_not_dispatch_urls_commands_or_relative_paths() {
        for invalid in [
            "track.mp3",
            "https://example.invalid/s.mp3",
            "../file.wav",
            "file:///track.aiff",
        ] {
            assert!(reveal_command(Path::new(invalid)).is_none());
        }
        let path = std::env::temp_dir().join("A, B & C (mix).opus");
        let command = reveal_command(&path).unwrap();
        assert!(
            command
                .get_program()
                .to_string_lossy()
                .contains(std::path::MAIN_SEPARATOR)
        );
        #[cfg(not(target_os = "linux"))]
        assert_eq!(command.get_args().last(), Some(path.as_os_str()));
        #[cfg(target_os = "linux")]
        assert_eq!(
            command.get_args().last(),
            Some(path.parent().unwrap().as_os_str())
        );
    }

    #[cfg(windows)]
    #[test]
    fn explorer_only_receives_regular_drive_paths() {
        let track = Path::new(r"C:\music\A, B & C (mix).opus");
        let reveal = reveal_command(track).unwrap();
        assert!(Path::new(reveal.get_program()).ends_with("explorer.exe"));
        assert_eq!(
            reveal.get_args().collect::<Vec<_>>(),
            [std::ffi::OsStr::new("/select,"), track.as_os_str()]
        );
        for path in [
            r"\\host\share\x.mp3",
            r"\\?\C:\music\x.mp3",
            r"C:\music\a:stream.wav",
            r"C:\music\..\x.mp3",
            r"C:\music\x.lnk",
        ] {
            assert!(reveal_command(Path::new(path)).is_none());
        }
        assert!(
            execute(Request::Save(vec![
                r"C:\music\a.mp3".into(),
                r"D:\music\b.wav".into()
            ]))
            .is_err()
        );
    }
}
