//! Reading and writing song tags.

use std::{
    fs,
    path::{Path, PathBuf},
    time::UNIX_EPOCH,
};

use anyhow::{Context, Result, bail};
use lofty::{
    config::WriteOptions,
    file::TaggedFile,
    picture::{MimeType, Picture, PictureType},
    prelude::*,
    tag::Tag,
};

use crate::model::Song;

/// Cover images are stored this many pixels wide and high at most.
pub const COVER_SIZE: u32 = 320;

fn open(path: &Path) -> Result<TaggedFile> {
    // A damaged tag can make the reader panic; one odd file mustn't end the whole scan.
    std::panic::catch_unwind(|| lofty::read_from_path(path))
        .map_err(|_| anyhow::anyhow!("The tags in {} are damaged", path.display()))?
        .with_context(|| format!("Couldn't read {}", path.display()))
}

/// The main tag first, then any others the file has.
fn tags(file: &TaggedFile) -> impl Iterator<Item = &Tag> {
    let main = file.primary_tag();
    main.into_iter().chain(
        file.tags().iter().filter(move |t| main.is_none_or(|m| m.tag_type() != t.tag_type())),
    )
}

fn text(file: &TaggedFile, keys: &[ItemKey]) -> Option<String> {
    tags(file).find_map(|tag| {
        keys.iter().find_map(|key| {
            tag.get_string(*key)
                .map(|s| s.trim_matches(['\0', ' ']).to_owned())
                .filter(|s| !s.is_empty())
        })
    })
}

fn names(file: &TaggedFile, key: ItemKey) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    if let Some(tag) = tags(file).find(|t| t.get_string(key).is_some()) {
        for name in tag.get_strings(key).flat_map(|s| s.split([',', '\0'])).map(str::trim) {
            if !name.is_empty() && !out.iter().any(|n| n == name) {
                out.push(name.to_owned());
            }
        }
    }
    out
}

fn picture(file: &TaggedFile) -> Option<&Picture> {
    tags(file).find_map(|tag| {
        tag.get_picture_type(PictureType::CoverFront).or_else(|| tag.pictures().first())
    })
}

fn number(file: &TaggedFile, key: ItemKey) -> u32 {
    // "3/12" means track 3 of 12.
    text(file, &[key])
        .and_then(|s| s.split('/').next().and_then(|n| n.trim().parse().ok()))
        .unwrap_or(0)
}

fn year(file: &TaggedFile) -> u16 {
    let keys =
        [ItemKey::RecordingDate, ItemKey::Year, ItemKey::ReleaseDate, ItemKey::OriginalReleaseDate];
    text(file, &keys).and_then(|s| s.get(..4)?.parse().ok()).unwrap_or(0)
}

pub fn millis(time: std::io::Result<std::time::SystemTime>) -> i64 {
    time.ok().and_then(|t| t.duration_since(UNIX_EPOCH).ok()).map_or(0, |d| d.as_millis() as i64)
}

/// Reads a song and its cover. `id` and `added` are left for the caller.
pub fn read(path: &Path) -> Result<(Song, Option<Vec<u8>>)> {
    let meta = fs::metadata(path)?;
    let file = open(path)?;
    let info = file.properties();
    let song = Song {
        id: 0,
        title: text(&file, &[ItemKey::TrackTitle]).unwrap_or_else(|| {
            path.file_stem().map_or("Unknown Title".into(), |s| s.to_string_lossy().into_owned())
        }),
        artists: names(&file, ItemKey::TrackArtist),
        album: text(&file, &[ItemKey::AlbumTitle]).unwrap_or_default(),
        album_artists: names(&file, ItemKey::AlbumArtist),
        duration: info.duration().as_secs_f32(),
        year: year(&file),
        track: number(&file, ItemKey::TrackNumber),
        disc: number(&file, ItemKey::DiscNumber),
        bitrate: info.audio_bitrate().or(info.overall_bitrate()).unwrap_or(0),
        sample_rate: info.sample_rate().unwrap_or(0),
        channels: info.channels().unwrap_or(0),
        created: millis(meta.created()),
        modified: millis(meta.modified()),
        added: 0,
        cover: 0,
        path: path.to_path_buf(),
    };
    Ok((song, picture(&file).map(|p| p.data().to_vec())))
}

pub fn read_cover(path: &Path) -> Option<Vec<u8>> {
    picture(&open(path).ok()?).map(|p| p.data().to_vec())
}

/// Names a cover by its content, so the songs of an album share one copy (FNV-1a).
pub fn cover_key(bytes: &[u8]) -> u64 {
    let hash = bytes
        .iter()
        .fold(0xcbf2_9ce4_8422_2325u64, |h, b| (h ^ u64::from(*b)).wrapping_mul(0x0100_0000_01b3));
    hash.max(1)
}

/// Decodes any supported image, crops it square and shrinks it for the cover store.
pub fn shrink_cover(bytes: &[u8]) -> Result<Vec<u8>> {
    let image = decode_image(bytes)?;
    let side = image.width().min(image.height());
    let image = image.crop_imm((image.width() - side) / 2, (image.height() - side) / 2, side, side);
    let image = if side > COVER_SIZE {
        image.resize_exact(COVER_SIZE, COVER_SIZE, image::imageops::FilterType::CatmullRom)
    } else {
        image
    };
    let mut out = Vec::new();
    image::codecs::jpeg::JpegEncoder::new_with_quality(&mut out, 84)
        .encode_image(&image.into_rgb8())?;
    Ok(out)
}

pub fn decode_image(bytes: &[u8]) -> Result<image::DynamicImage> {
    let mut reader = image::ImageReader::new(std::io::Cursor::new(bytes)).with_guessed_format()?;
    // A hostile file could otherwise claim a gigantic size.
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(12_000);
    limits.max_image_height = Some(12_000);
    reader.limits(limits);
    Ok(reader.decode()?)
}

/// The fields the tag editor changes.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Fields {
    pub title: String,
    pub artists: Vec<String>,
    pub album_artists: Vec<String>,
    pub album: String,
    pub composer: String,
    pub year: u16,
    pub track: u32,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub enum CoverEdit {
    #[default]
    Keep,
    Remove,
    Set(Vec<u8>),
}

pub fn read_fields(path: &Path) -> Result<Fields> {
    let file = open(path)?;
    Ok(Fields {
        title: text(&file, &[ItemKey::TrackTitle]).unwrap_or_default(),
        artists: names(&file, ItemKey::TrackArtist),
        album_artists: names(&file, ItemKey::AlbumArtist),
        album: text(&file, &[ItemKey::AlbumTitle]).unwrap_or_default(),
        composer: text(&file, &[ItemKey::Composer]).unwrap_or_default(),
        year: year(&file),
        track: number(&file, ItemKey::TrackNumber),
    })
}

/// Saves the fields that differ from what the file has; every other tag stays as it is.
/// Works on a copy that replaces the song only once it has been checked, so a crash or a full
/// disk can't damage the music.
pub fn write(path: &Path, new: &Fields, cover: &CoverEdit) -> Result<()> {
    let old = read_fields(path)?;
    if *new == old && *cover == CoverEdit::Keep {
        return Ok(());
    }
    let mut file = open(path)?;
    let kind = file.primary_tag_type();
    if file.primary_tag().is_none() {
        // Carry over whatever an older kind of tag held.
        let mut tag = file.first_tag().cloned().unwrap_or_else(|| Tag::new(kind));
        tag.re_map(kind);
        file.insert_tag(tag);
    }
    let tag = file.primary_tag_mut().context("This kind of file can't hold tags")?;
    let mut set = |key: ItemKey, changed: bool, value: String| {
        if changed {
            tag.remove_key(key);
            if !value.is_empty() {
                tag.insert_text(key, value);
            }
        }
    };
    set(ItemKey::TrackTitle, new.title != old.title, new.title.clone());
    set(ItemKey::TrackArtist, new.artists != old.artists, new.artists.join(", "));
    // Some taggers store the same names a second time as a list; it would now be out of date.
    set(ItemKey::TrackArtists, new.artists != old.artists, String::new());
    set(ItemKey::AlbumArtist, new.album_artists != old.album_artists, new.album_artists.join(", "));
    set(ItemKey::AlbumArtists, new.album_artists != old.album_artists, String::new());
    set(ItemKey::AlbumTitle, new.album != old.album, new.album.clone());
    set(ItemKey::Composer, new.composer != old.composer, new.composer.clone());
    let or_empty = |n: u32| if n == 0 { String::new() } else { n.to_string() };
    set(ItemKey::Year, new.year != old.year, String::new());
    set(ItemKey::RecordingDate, new.year != old.year, or_empty(new.year.into()));
    set(ItemKey::TrackNumber, new.track != old.track, or_empty(new.track));

    if *cover != CoverEdit::Keep {
        while !tag.pictures().is_empty() {
            tag.remove_picture(0);
        }
    }
    if let CoverEdit::Set(bytes) = cover {
        let (bytes, mime) = match image::guess_format(bytes) {
            Ok(image::ImageFormat::Jpeg) => (bytes.clone(), MimeType::Jpeg),
            Ok(image::ImageFormat::Png) => (bytes.clone(), MimeType::Png),
            // Other formats aren't understood by every player.
            _ => {
                let mut out = std::io::Cursor::new(Vec::new());
                decode_image(bytes)?.into_rgb8().write_to(&mut out, image::ImageFormat::Jpeg)?;
                (out.into_inner(), MimeType::Jpeg)
            }
        };
        let picture =
            Picture::unchecked(bytes).pic_type(PictureType::CoverFront).mime_type(mime).build();
        tag.push_picture(picture);
    }

    let mut name = path.file_name().context("Bad path")?.to_owned();
    name.push(".bassed-tmp");
    let temp = path.with_file_name(name);
    let result = save_copy(path, &temp, tag, new);
    if result.is_err() {
        let _ = fs::remove_file(&temp);
    }
    result
}

fn save_copy(path: &Path, temp: &PathBuf, tag: &Tag, wanted: &Fields) -> Result<()> {
    if fs::metadata(path)?.permissions().readonly() {
        bail!("{} is read-only", path.display());
    }
    let length = open(path)?.properties().duration();
    fs::copy(path, temp).context("Couldn't write next to the song")?;
    tag.save_to_path(temp, WriteOptions::default()).context("Couldn't write the tags")?;
    // The extension is gone from the temporary name, so detect the format from the content.
    let check = lofty::probe::Probe::open(temp)?
        .set_file_type(open(path)?.file_type())
        .read()
        .context("The new file didn't read back correctly")?;
    if check.properties().duration().abs_diff(length).as_millis() > 200 {
        bail!("The new file didn't read back correctly");
    }
    if text(&check, &[ItemKey::TrackTitle]).unwrap_or_default() != wanted.title.trim() {
        bail!("This file's tags can't hold these values");
    }
    fs::File::options().write(true).open(temp)?.sync_all()?;
    crate::system::replace_file(path, temp)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Makes a one-second song with ffmpeg; skips quietly where it isn't installed.
    fn sample(dir: &Path, ext: &str) -> Option<PathBuf> {
        let path = dir.join(format!("song.{ext}"));
        let ok = std::process::Command::new("ffmpeg")
            .args(["-v", "error", "-y", "-f", "lavfi", "-i", "sine=duration=1"])
            .args(["-metadata", "title=Old", "-metadata", "artist=One, Two"])
            .args(["-metadata", "genre=Jazz", "-metadata", "comment=Keep me"])
            .args(["-metadata", "lyrics=La la", "-metadata", "disc=2/3"])
            .args(["-metadata", "date=2010-05-06", "-metadata", "MYTAG=mine"])
            .arg(&path)
            .status()
            .is_ok_and(|s| s.success());
        ok.then_some(path)
    }

    fn png(color: u8) -> Vec<u8> {
        let mut out = std::io::Cursor::new(Vec::new());
        image::RgbImage::from_pixel(400, 500, image::Rgb([color, 0, 0]))
            .write_to(&mut out, image::ImageFormat::Png)
            .unwrap();
        out.into_inner()
    }

    #[test]
    fn edits_change_only_what_was_edited() {
        let dir = crate::test_dir("tags");
        for ext in ["mp3", "opus", "m4a", "flac", "ogg", "wav"] {
            let Some(path) = sample(&dir, ext) else { continue };
            let created = fs::metadata(&path).unwrap().created().unwrap();
            let probe = || {
                let out = std::process::Command::new("ffprobe")
                    .args([
                        "-v",
                        "error",
                        "-show_entries",
                        "format_tags:stream_tags",
                        "-of",
                        "json",
                    ])
                    .arg(&path)
                    .output()
                    .unwrap();
                String::from_utf8_lossy(&out.stdout).to_lowercase()
            };
            let before = probe();
            let (song, cover) = read(&path).unwrap();
            assert_eq!(song.title, "Old", "{ext}");
            assert_eq!(song.artists, ["One", "Two"], "{ext}");
            assert_eq!(song.year, 2010, "{ext}");
            assert!(cover.is_none());

            let mut fields = read_fields(&path).unwrap();
            fields.title = "Nëw 新".into();
            fields.album = "Album".into();
            fields.artists = vec!["One".into(), "Three".into()];
            fields.track = 4;
            write(&path, &fields, &CoverEdit::Set(png(200))).unwrap();

            assert_eq!(read_fields(&path).unwrap(), fields, "{ext}");
            let (song, cover) = read(&path).unwrap();
            assert_eq!((song.track, song.year), (4, 2010), "{ext}");
            assert!((song.duration - 1.0).abs() < 0.1, "{ext}: {}", song.duration);
            assert_eq!(cover.unwrap(), png(200), "{ext}");
            let after = probe();
            for kept in ["jazz", "keep me", "la la", "mine", "2/3", "2010-05-06"] {
                // Some formats store the disc and the number of discs separately.
                let split = kept == "2/3" && after.contains(r#""disctotal": "3""#);
                assert!(
                    !before.contains(kept) || after.contains(kept) || split,
                    "{ext} lost {kept}\nbefore {before}\nafter {after}"
                );
            }
            assert_eq!(fs::metadata(&path).unwrap().created().unwrap(), created, "{ext}");

            write(&path, &fields, &CoverEdit::Remove).unwrap();
            assert!(read_cover(&path).is_none(), "{ext}");
            // The sound itself still decodes to the end.
            let mut source = crate::audio::Source::open(&path).unwrap();
            let mut samples = Vec::new();
            while source.read(&mut samples).unwrap() {}
            let seconds = samples.len() as f32 / 2.0 / source.rate as f32;
            assert!((seconds - 1.0).abs() < 0.1, "{ext}: decoded {seconds}");
        }
        assert_eq!(fs::read_dir(&dir).unwrap().count(), 6, "temporary files were left behind");
    }

    #[test]
    fn covers_become_small_squares() {
        let small = decode_image(&shrink_cover(&png(90)).unwrap()).unwrap();
        assert_eq!((small.width(), small.height()), (COVER_SIZE, COVER_SIZE));
        assert!(shrink_cover(b"not an image").is_err());
    }
}
