use std::path::Path;

pub(crate) const MEDIA_EXTENSIONS: &[&str] = &[
    "m4a", "mp4", "mp3", "flac", "ogg", "oga", "opus", "aiff", "aif", "json", "wav",
];

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum LocalMedia {
    Audio,
    M4a,
    StemMp4,
    Manifest,
    StemWav,
}

// These are routing hints only. Inspection still validates the file contents.
pub(crate) fn classify(path: &Path) -> Option<LocalMedia> {
    let ext = path.extension()?.to_str()?;
    let ext = MEDIA_EXTENSIONS
        .iter()
        .find(|name| ext.eq_ignore_ascii_case(name))?;
    Some(match *ext {
        "m4a" => LocalMedia::M4a,
        "mp4" => LocalMedia::StemMp4,
        "json" => LocalMedia::Manifest,
        "wav" if wav_role(path).is_some() => LocalMedia::StemWav,
        _ => LocalMedia::Audio,
    })
}

pub(crate) fn wav_role(path: &Path) -> Option<(&str, usize)> {
    if !path.extension()?.eq_ignore_ascii_case("wav") {
        return None;
    }
    let stem = path.file_stem()?.to_str()?;
    let (prefix, role) = stem.rsplit_once('.').unwrap_or(("", stem));
    let index = ["drums", "bass", "other", "vocals", "master"]
        .iter()
        .position(|candidate| candidate.eq_ignore_ascii_case(role))?;
    Some((prefix, index))
}
