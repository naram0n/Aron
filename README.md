<p align="center"><img src="assets/logo.png" width="96" alt=""></p>

# Aron

A small, fast music player for Windows, made for big libraries. It is Nora spelled backwards: a
rebuild in Rust of [Nora](https://github.com/Sandakan/Nora) by Sandakan Nipunajith, without the
parts I don't use.

- Songs, artists, albums, folders and playlists, with sorting, filters and a typo-tolerant search
- Plays mp3, flac, opus, ogg, wav, aac and m4a, at 0.25 to 4 times the speed
- Edits tags and covers, and looks them up on iTunes and Deezer when asked
- Mini player, full screen, media keys, taskbar buttons and tray icon
- Imports a Nora library, including playlists and listening counts, in Settings

Artist pictures come from Deezer. Nothing else is sent anywhere.

## Build

Needs [Rust](https://rustup.rs) and the Visual Studio C++ build tools.

```
cargo build --release      # makes target\release\aron.exe
cargo test
cargo test --release -- --ignored big_library --nocapture     # speed with 20,000 songs
```

The library lives in `%APPDATA%\aron`. Set `ARON_DATA_DIR` to another folder to try things without
touching it.

## Licence

MIT, see [LICENSE.txt](LICENSE.txt). The design, icon and default covers are from Nora. The fonts are
Poppins (SIL Open Font License) and Material Symbols (Apache License 2.0). Text is shown in Futura Std
when it is installed for the current Windows user; it is not included.
