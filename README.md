<p align="center"><img src="assets/logo.png" width="96" alt=""></p>

# Bassed

**Media Player**

A small, fast media player for Windows, for videos and big music libraries. It is a rebuild in Rust of
[Nora](https://github.com/Sandakan/Nora) by Sandakan Nipunajith, without the parts I don't use. Until
version 4.1.0 it was called Aron.

- Cone, a video player: library, playlists, resume, bookmarks, subtitle files, equalizer, picture
  controls and network streams. It plays what Windows has decoders for, and Dolby Digital sound
- Songs, artists, albums, folders and playlists, with sorting, filters and a typo-tolerant search
- Plays mp3, flac, opus, ogg, wav, aac and m4a, at 0.25 to 4 times the speed
- Edits tags and covers, and looks them up on iTunes and Deezer when asked
- Omega, a downloader for YouTube, SoundCloud, Bandcamp and Spotify links (Spotify songs are looked up on
  YouTube Music). It uses yt-dlp, ffmpeg and Deno, which Bassed gets from their official releases when the page
  is first opened, and keeps up to date by itself
- Mini player and full screen for music and video, media keys, taskbar buttons and tray icon
- 14 background noises to mix, from rain to crickets
- MilkDrop 3 visuals on their own page, behind the full-screen player or in a separate window
- Imports a Nora library, including playlists and listening counts, in Settings

Artist pictures come from Deezer. Network streams come from the address you open, and
downloads from the sites whose links you add. The programs for downloading come from GitHub. Nothing else is sent anywhere.

## Build

Needs [Rust](https://rustup.rs) and the Visual Studio C++ build tools.

```
cargo build --release      # makes target\release\bassed.exe
cargo test
cargo test --release -- --ignored big_library --nocapture     # speed with 20,000 songs
```

MilkDrop's presets and textures are not included, because they are for personal use only. Put a folder
`MilkDrop 3.28` holding MilkDrop 3's `Milkdrop3` folder next to `bassed.exe`, or in any folder above it.
Without it, everything but the visuals works.

The library lives in `%APPDATA%\bassed`, and one from Aron is moved there at the first start. Set
`BASSED_DATA_DIR` to another folder to try things without touching it.

## Licence

MIT, see [LICENSE.txt](LICENSE.txt), except for two parts. The video player in `src/cone` comes from
[Cone](https://github.com/naram0n/Cone) and is [GPL 2 or later](src/cone/COPYING), with its own
[credits](src/cone/CREDITS.md); a built program contains it, so the GPL covers the program as a whole.
The visuals in `src/milkdrop` are BSD 3-Clause, see
[their licence](src/milkdrop/LICENSE). The design, icon and default covers are from Nora. The fonts are
Poppins (SIL Open Font License) and Material Symbols (Apache License 2.0). Text is shown in Futura Std
when it is installed for the current Windows user; it is not included.
