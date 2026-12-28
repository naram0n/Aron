<p align="center"><img src="assets/logo.png" width="96" alt=""></p>

# Aron

A small, fast music player for Windows, made for big libraries. It is Nora spelled backwards: a
rebuild in Rust of [Nora](https://github.com/Sandakan/Nora) by Sandakan Nipunajith, without the
parts I don't use.

- Songs, artists, albums, folders and playlists, with sorting, filters and a typo-tolerant search
- Plays mp3, flac, opus, ogg, wav, aac and m4a, at 0.25 to 4 times the speed
- Edits tags and covers, and looks them up on iTunes and Deezer when asked
- Mini player, full screen, media keys, taskbar buttons and tray icon
- 16 background noises to mix, from rain to a café, made up on the spot instead of recorded
- MilkDrop 3 visuals on their own page, behind the full-screen player or in a separate window
- Imports a Nora library, including playlists and listening counts, in Settings

Artist pictures come from Deezer. Nothing else is sent anywhere.

## Build

Needs [Rust](https://rustup.rs) and the Visual Studio C++ build tools.

```
cargo build --release      # makes target\release\aron.exe
cargo test
cargo test --release -- --ignored big_library --nocapture     # speed with 20,000 songs
```

MilkDrop's presets and textures are not included, because they are for personal use only. Put a folder
`MilkDrop 3.28` holding MilkDrop 3's `Milkdrop3` folder next to `aron.exe`, or in any folder above it.
Without it, everything but the visuals works.

The library lives in `%APPDATA%\aron`. Set `ARON_DATA_DIR` to another folder to try things without
touching it.

## Licence

MIT, see [LICENSE.txt](LICENSE.txt). The visuals in `src/milkdrop` are BSD 3-Clause, see
[their licence](src/milkdrop/LICENSE). The design, icon and default covers are from Nora. The fonts are
Poppins (SIL Open Font License) and Material Symbols (Apache License 2.0). Text is shown in Futura Std
when it is installed for the current Windows user; it is not included.
