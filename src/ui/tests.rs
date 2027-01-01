//! Uses the real interface without a window.

use std::path::{Path, PathBuf};

use eframe::egui::{self, Key, Modifiers, accesskit::Role, vec2};
use egui_kittest::{Harness, kittest::Queryable};

use crate::{
    app::{App, Mode, Page},
    model::*,
    store::{SONGS, Store},
};

fn harness(dir: &Path, size: egui::Vec2) -> Harness<'static, Option<App>> {
    let dir = dir.to_path_buf();
    let mut harness = Harness::builder()
        .with_size(size)
        .with_max_steps(20)
        .allow_missing_glyphs()
        .build_ui_state(
            move |ui, app: &mut Option<App>| {
                let app = app.get_or_insert_with(|| {
                    super::theme::install(ui.ctx());
                    let system = egui_system_font_provider::SystemFontProvider::new();
                    ui.ctx().add_font_provider(std::sync::Arc::new(system));
                    // The one that filled it may take a moment to let go.
                    let store = (0..100)
                        .find_map(|_| {
                            let wait = std::time::Duration::from_millis(20);
                            Store::open(&dir).inspect_err(|_| std::thread::sleep(wait)).ok()
                        })
                        .unwrap();
                    App::new(ui.ctx().clone(), dir.clone(), store, 0).unwrap()
                });
                app.tick();
                app.draw(ui);
            },
            None,
        );
    harness.run_steps(3);
    harness
}

fn library(name: &str, songs: usize) -> PathBuf {
    let dir = crate::test_dir(name);
    let store = Store::open(&dir).unwrap();
    for i in 1..=songs {
        let song = Song {
            id: i as SongId,
            title: format!("Song {i:05}"),
            artists: vec![format!("Artist {}", i % 700)],
            album: format!("Album {}", i % 1500),
            path: format!("Z:\\nowhere\\{i}.mp3").into(),
            duration: 100.0,
            year: 2000,
            ..Default::default()
        };
        store.put(SONGS, song.id, &song);
    }
    store.put_meta("started", &true);
    store.flush();
    dir
}

fn app<'a>(h: &'a mut Harness<'static, Option<App>>) -> &'a mut App {
    h.state_mut().as_mut().unwrap()
}

#[test]
fn playlists_queue_and_search_work_together() {
    let dir = library("ui", 30);
    let mut h = harness(&dir, vec2(1280.0, 760.0));

    // Select three songs with the mouse and make a playlist of them.
    let row = |i: usize| format!("Song {i:05} by Artist {i}");
    h.get_by_label(&row(2)).click();
    h.run_steps(2);
    h.get_by_label(&row(4)).click_modifiers(Modifiers::SHIFT);
    h.run_steps(2);
    assert_eq!(app(&mut h).view.selected.len(), 3);
    let chosen = [2, 3, 4];
    app(&mut h).create_playlist("Mine", chosen.to_vec(), None);

    h.get_by_role_and_label(Role::Tab, "Playlists").click();
    h.run_steps(3);
    assert!(app(&mut h).view.selected.is_empty(), "leaving a page clears the selection");
    h.get_by_label("Mine").click();
    h.run_steps(3);
    assert!(matches!(app(&mut h).page(), Page::Playlist(1)));

    // The files don't exist, so nothing really plays, but the queue must be right.
    app(&mut h).settings.shuffle = false;
    let ids = chosen.to_vec();
    app(&mut h).play_list(&ids, Some(3), false);
    assert_eq!((app(&mut h).queue.ids.clone(), app(&mut h).queue.at), (ids, 1));

    // Search by keyboard.
    h.key_press_modifiers(Modifiers::COMMAND, Key::F);
    h.run_steps(3);
    assert_eq!(*app(&mut h).page(), Page::Search);
    h.get_by_role(Role::TextInput).type_text("song 00017");
    h.run_steps(4);
    h.get_by_label(&row(17));
    assert!(h.query_by_label(&row(18)).is_none());

    // Typing a space must not start or stop the music.
    let playing = app(&mut h).playing;
    h.key_press(Key::Space);
    h.run_steps(2);
    assert_eq!(app(&mut h).playing, playing);

    // Forgetting a song also takes it out of playlists and the queue.
    app(&mut h).forget(&[3]);
    assert_eq!(app(&mut h).lib.playlists[&1].songs, [2, 4]);
    assert!(!app(&mut h).queue.ids.contains(&3));

    // Everything is still there after a restart.
    app(&mut h).shut_down();
    drop(h);
    std::thread::sleep(std::time::Duration::from_millis(200));
    let mut h = harness(&dir, vec2(1280.0, 760.0));
    assert_eq!(app(&mut h).lib.songs.len(), 29);
    assert_eq!(app(&mut h).lib.playlists[&1].songs, [2, 4]);
    assert_eq!(app(&mut h).queue.ids, [2, 4]);
}

#[test]
fn unorganized_holds_the_songs_in_no_playlist() {
    let dir = library("unorganized", 4);
    let mut h = harness(&dir, vec2(1280.0, 760.0));
    let left =
        |h: &mut Harness<'static, Option<App>>| app(h).lib.playlists[&UNORGANIZED].songs.clone();
    assert_eq!(left(&mut h), [1, 2, 3, 4]);
    let a = app(&mut h).create_playlist("A", vec![1, 2], None);
    let b = app(&mut h).create_playlist("B", vec![], None);
    app(&mut h).add_to_playlist(b, &[2, 3]);
    assert_eq!(left(&mut h), [4]);
    // Song 2 is still in B.
    app(&mut h).change_playlist(a, |p| p.songs.clear());
    assert_eq!(left(&mut h), [1, 4]);
    app(&mut h).run(crate::app::Action::DeletePlaylists(vec![b]));
    assert_eq!(left(&mut h), [1, 2, 3, 4]);
    app(&mut h).forget(&[4]);
    assert_eq!(left(&mut h), [1, 2, 3]);

    app(&mut h).go(Page::Playlist(UNORGANIZED));
    h.run_steps(2);
    h.get_by_label("Song 00001 by Artist 1").click_secondary();
    h.run_steps(3);
    h.get_by_label_contains("Song details");
    assert!(h.query_by_label_contains("Remove from this playlist").is_none());
    app(&mut h).view.selected.insert(1);
    h.get_by_label_contains("Add to playlist").click();
    h.run_steps(3);
    h.get_by_label("A").click();
    h.run_steps(3);
    assert_eq!(left(&mut h), [2, 3]);
    assert!(app(&mut h).view.selected.is_empty(), "a song that left can't stay selected");

    // It is worked out, not saved.
    app(&mut h).store.flush();
    let saved = app(&mut h).store.load::<Playlist>(crate::store::PLAYLISTS).unwrap();
    assert_eq!(saved.iter().map(|p| p.0).collect::<Vec<_>>(), [a]);
}

#[test]
fn search_results_go_into_a_playlist_together() {
    let dir = library("select", 12);
    let mut h = harness(&dir, vec2(1280.0, 760.0));
    let list = app(&mut h).create_playlist("Mix", vec![], None);
    app(&mut h).go(Page::Search);
    app(&mut h).settings.fuzzy_search = false;
    app(&mut h).view.search = "song 0000".into();
    app(&mut h).view.search_filter = 1;
    h.run_steps(3);

    // Plain clicks add up, also on the cover, and a click on the artist doesn't leave the page.
    h.get_by_label("Select").click();
    h.run_steps(2);
    h.get_by_label("Song 00002 by Artist 2").click();
    h.run_steps(2);
    h.get_by_label("Select Song 00004").click();
    h.run_steps(2);
    h.get_by_label("Artist 6").click();
    h.run_steps(2);
    assert_eq!(*app(&mut h).page(), Page::Search);
    assert_eq!(app(&mut h).view.selected, [2, 4, 6].into());
    h.get_by_label("Song 00002 by Artist 2").click();
    h.run_steps(2);
    assert_eq!(app(&mut h).view.selected, [4, 6].into());

    // Everything found, and only that.
    h.get_by_label("Select all").click();
    h.run_steps(2);
    h.get_by_label_contains("Add to playlist").click();
    h.run_steps(3);
    h.get_by_label("Mix").click();
    h.run_steps(3);
    assert_eq!(app(&mut h).lib.playlists[&list].songs, [1, 2, 3, 4, 5, 6, 7, 8, 9]);

    h.get_by_label("Unselect all").click();
    h.run_steps(2);
    assert!(app(&mut h).view.selected.is_empty() && !app(&mut h).view.selecting);
}

#[test]
fn playlists_and_their_songs_can_be_searched() {
    let dir = library("filter", 12);
    let mut h = harness(&dir, vec2(1280.0, 760.0));
    let gym = app(&mut h).create_playlist("Gym", (1..=12).collect(), None);
    let calm = app(&mut h).create_playlist("Calm evening", vec![], None);

    // The page of all playlists.
    app(&mut h).go(Page::Playlists);
    h.run_steps(3);
    h.get_by_role(Role::TextInput).click();
    h.run_steps(2);
    h.get_by_role(Role::TextInput).type_text("EVE calm");
    h.run_steps(3);
    assert!(h.query_by_label("Gym").is_none());
    h.get_by_label("Calm evening").click();
    h.run_steps(3);

    // Inside a playlist; the last search is gone.
    app(&mut h).go(Page::Playlist(gym));
    h.run_steps(3);
    assert!(app(&mut h).view.filter.is_empty());
    h.get_by_role(Role::TextInput).click();
    h.run_steps(2);
    h.get_by_role(Role::TextInput).type_text("artist 7");
    h.run_steps(3);
    h.get_by_label("Song 00007 by Artist 7");
    assert!(h.query_by_label("Song 00001 by Artist 1").is_none());

    // The menu, opened from a song: clicking and typing in the box keeps it open.
    h.get_by_label("Song 00007 by Artist 7").click_secondary();
    h.run_steps(3);
    h.get_by_label_contains("Add to playlist").click();
    h.run_steps(3);
    let menu_box = |h: &Harness<'static, Option<App>>| {
        let all: Vec<_> = h.get_all_by_role(Role::TextInput).collect();
        assert_eq!(all.len(), 2, "the page's box and the menu's");
        all.iter().position(|n| n.is_focused()).expect("the menu's box has the keyboard")
    };
    let at = menu_box(&h);
    h.get_all_by_role(Role::TextInput).nth(at).unwrap().click();
    h.run_steps(3);
    assert_eq!(menu_box(&h), at);
    h.get_all_by_role(Role::TextInput).nth(at).unwrap().type_text("calm");
    h.run_steps(3);
    assert_eq!(app(&mut h).view.filter, "artist 7");
    assert!(h.query_by_role_and_label(Role::Button, "Gym").is_none());
    assert!(
        h.get_by_label("Calm evening").rect().width() < 300.0,
        "menus are as wide as their text"
    );
    h.get_by_label("Calm evening").click();
    h.run_steps(3);
    assert_eq!(app(&mut h).lib.playlists[&calm].songs, [7]);
    assert_eq!(h.get_all_by_role(Role::TextInput).count(), 1, "the menu closed");
}

#[test]
fn every_song_page_can_select() {
    let dir = library("select_pages", 12);
    let mut h = harness(&dir, vec2(1280.0, 760.0));
    app(&mut h).create_playlist("Mix", vec![1, 2, 3], None);
    app(&mut h).view.search = "song".into();
    for (page, songs) in [
        (Page::Songs, 12),
        (Page::Search, 12),
        (Page::Playlist(UNORGANIZED), 9),
        (Page::Playlist(1), 3),
        (Page::Artist("Artist 5".into()), 1),
        (Page::Album("Album 5".into()), 1),
        (Page::Folder("Z:\\nowhere".into()), 12),
    ] {
        if page == Page::Folder("Z:\\nowhere".into()) {
            app(&mut h).settings.folders.push("Z:\\nowhere".into());
        }
        app(&mut h).go(page.clone());
        h.run_steps(3);
        h.get_by_label("Select").click();
        h.run_steps(2);
        assert!(app(&mut h).view.selecting && app(&mut h).view.selected.is_empty(), "{page:?}");
        // The click also takes the keyboard away from the search box.
        h.key_press_modifiers(Modifiers::COMMAND, Key::A);
        h.run_steps(2);
        assert_eq!(app(&mut h).view.selected.len(), songs, "{page:?}");
        h.get_by_label("Unselect all").click();
        h.run_steps(2);
        assert!(app(&mut h).view.selected.is_empty() && !app(&mut h).view.selecting, "{page:?}");
        // Ctrl+A alone also shows the check boxes, and Escape leaves.
        h.key_press_modifiers(Modifiers::COMMAND, Key::A);
        h.run_steps(2);
        assert!(app(&mut h).view.selecting, "{page:?}");
        h.key_press(Key::Escape);
        h.run_steps(2);
        assert!(app(&mut h).view.selected.is_empty() && !app(&mut h).view.selecting, "{page:?}");
    }
}

#[test]
fn every_page_draws_at_every_size() {
    let dir = library("pages", 30);
    let mut h = harness(&dir, vec2(1280.0, 760.0));
    app(&mut h).create_playlist("List", vec![1, 2], None);
    app(&mut h).create_playlist("Empty", vec![], None);
    let pages = [
        Page::Search,
        Page::Songs,
        Page::Playlists,
        Page::Playlist(UNORGANIZED),
        Page::Playlist(1),
        Page::Playlist(2),
        Page::Playlist(99),
        Page::Folders,
        Page::Folder("Z:\\nowhere".into()),
        Page::Artists,
        Page::Artist("Artist 5".into()),
        Page::Artist("Nobody".into()),
        Page::Albums,
        Page::Album("Album 5".into()),
        Page::Cone(crate::cone::Page::Home),
        Page::Cone(crate::cone::Page::Videos),
        Page::Cone(crate::cone::Page::Network),
        Page::Cone(crate::cone::Page::Playlists),
        Page::Omega,
        Page::MilkDrop,
        Page::Noises,
        Page::Queue,
        Page::SongInfo(1),
        Page::SongInfo(999),
        Page::Editor(1),
        Page::Settings,
    ];
    for size in [vec2(1280.0, 760.0), vec2(720.0, 500.0)] {
        h.set_size(size);
        for theme in [ThemeChoice::Dark, ThemeChoice::Light] {
            app(&mut h).settings.theme = theme;
            for page in pages.clone() {
                app(&mut h).go(page);
                h.run_steps(2);
            }
        }
    }
    for mode in [Mode::Full, Mode::Mini] {
        app(&mut h).mode = mode;
        h.set_size(vec2(300.0, 220.0));
        h.run_steps(3);
    }
}

#[test]
fn cone_uses_bassed_history() {
    use crate::cone::Page as Video;
    let dir = library("cone", 3);
    let mut h = harness(&dir, vec2(1280.0, 760.0));
    h.get_by_role_and_label(Role::Tab, "Cone").click();
    h.run_steps(3);
    h.get_by_role_and_label(Role::Tab, "Videos").click();
    h.run_steps(3);
    app(&mut h).cone().new_playlist("Movies", Vec::new());
    app(&mut h).go_video(Video::Playlist(0));
    app(&mut h).go_video(Video::Playlists);
    app(&mut h).cone().asks.push(crate::cone::Ask::ForgetPlaylists);
    h.run_steps(3);
    assert_eq!(*app(&mut h).page(), Page::Cone(Video::Playlists));
    assert!(!app(&mut h).history.contains(&Page::Cone(Video::Playlist(0))));
    h.key_press_modifiers(Modifiers::ALT, Key::ArrowLeft);
    h.run_steps(3);
    // Space is for the music while there is no video.
    h.key_press(Key::Space);
    h.run_steps(3);
    assert!(app(&mut h).playing && !app(&mut h).shows_video());
}

/// Nothing answers at these addresses: only the way to the player counts.
#[test]
fn network_page_opens_addresses() {
    let dir = library("network", 3);
    let mut h = harness(&dir, vec2(1280.0, 760.0));
    // The other one belongs to the music.
    let play = |h: &Harness<Option<App>>| {
        h.get_all_by_role_and_label(Role::Button, "Play")
            .min_by(|a, b| a.rect().top().total_cmp(&b.rect().top()))
            .unwrap()
            .click();
    };
    h.get_by_role_and_label(Role::Tab, "Network").click();
    h.run_steps(3);
    // The field has the keyboard already.
    h.event(egui::Event::Paste("no address".into()));
    h.run_steps(2);
    play(&h);
    h.run_steps(3);
    assert!(!app(&mut h).shows_video() && app(&mut h).cone().address == "no address");
    app(&mut h).cone().address.clear();
    app(&mut h).cone().focus_address = true;
    h.run_steps(2);
    h.event(egui::Event::Paste("127.0.0.1:9/a.mp3".into()));
    h.run_steps(2);
    play(&h);
    h.run_steps(3);
    assert!(app(&mut h).shows_video());
    assert_eq!(app(&mut h).cone().title(), "http://127.0.0.1:9/a.mp3");
    // Back on the page it can be played again from the list.
    h.get_by_role_and_label(Role::Tab, "Network").click();
    h.run_steps(3);
    assert!(!app(&mut h).shows_video());
    h.get_by_role_and_label(Role::Button, "http://127.0.0.1:9/a.mp3").click();
    h.run_steps(3);
    assert!(app(&mut h).shows_video());
}

/// `CONE_MEDIA` is a folder with "Show 1.mp4", "Show 2 4K.mp4" and "tone.mp3", each over 10 seconds.
#[test]
#[ignore = "needs media files and a sound device"]
fn music_and_video_take_turns() {
    let media = PathBuf::from(std::env::var("CONE_MEDIA").unwrap());
    let dir = library("turns", 3);
    let mut h = harness(&dir, vec2(1280.0, 760.0));
    app(&mut h).set_volume(0.0);
    app(&mut h).cone().set().muted = true;
    let wait = |h: &mut Harness<'static, Option<App>>, what: &str, test: fn(&mut App) -> bool| {
        for _ in 0..300 {
            h.run_steps(1);
            if test(app(h)) {
                return;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        panic!("never happened: {what}");
    };
    app(&mut h).open_files(vec![media.join("tone.mp3")]);
    wait(&mut h, "music plays", |a| a.playing && a.position() > 0.2);
    app(&mut h).open_files(vec![media.join("Show 1.mp4")]);
    wait(&mut h, "video stops the music", |a| a.cone().position() > 0.2 && !a.playing);
    assert!(app(&mut h).shows_video());
    h.key_press(Key::F);
    wait(&mut h, "full screen", |a| a.mode == Mode::Full);
    h.key_press(Key::Escape);
    wait(&mut h, "back from full screen", |a| a.mode == Mode::Normal && a.shows_video());
    h.key_press(Key::Space);
    wait(&mut h, "space pauses the video", |a| !a.cone().playing() && !a.playing);
    h.key_press(Key::Space);
    wait(&mut h, "space plays the video", |a| a.cone().playing() && !a.playing);
    // The end leads to the next one in the folder.
    app(&mut h).cone().seek_to(1e9);
    wait(&mut h, "next video", |a| a.cone().title() == "Show 2 4K.mp4" && a.cone().playing());
    app(&mut h).toggle_play();
    wait(&mut h, "music stops the video", |a| a.playing && !a.cone().playing());
    app(&mut h).toggle_play();
    app(&mut h).cone().toggle_play();
    wait(&mut h, "video again", |a| a.cone().playing() && a.shows_video());
    app(&mut h).go(Page::Songs);
    wait(&mut h, "leaving the page pauses", |a| !a.cone().playing() && !a.shows_video());
}

/// Spotify has no such kind of link, so this is refused without the internet.
#[test]
fn omega_goes_on_behind_other_pages() {
    let dir = library("omega", 3);
    let mut h = harness(&dir, vec2(1280.0, 760.0));
    h.get_by_role_and_label(Role::Tab, "Omega").click();
    h.run_steps(3);
    h.get_by_label("Spotify").click();
    h.run_steps(2);
    h.get_by_role(Role::TextInput).focus();
    h.run_steps(2);
    h.event(egui::Event::Paste("https://open.spotify.com/nothing".into()));
    h.run_steps(2);
    h.key_press(Key::Enter);
    h.run_steps(2);
    app(&mut h).go(Page::Songs);
    std::thread::sleep(std::time::Duration::from_millis(300));
    h.run_steps(3);
    app(&mut h).go(Page::Omega);
    h.run_steps(3);
    h.get_by_label("Only Spotify track, album and playlist links work");
}

/// Downloads one short video from the page, with pictures into BASSED_SHOTS.
#[test]
#[ignore = "needs the internet"]
fn omega_downloads() {
    crate::omega::tools::for_tests();
    let out = PathBuf::from(std::env::var_os("BASSED_SHOTS").expect("BASSED_SHOTS"));
    let dir = library("omega-live", 3);
    let mut h = harness(&dir, vec2(1280.0, 760.0));
    app(&mut h).settings.theme = ThemeChoice::Dark;
    app(&mut h).go(Page::Omega);
    app(&mut h).omega().folder = dir.join("saved");
    let shot = |h: &mut Harness<'static, Option<App>>, name: &str| {
        h.run_steps(5);
        h.render().unwrap().save(out.join(format!("{name}.png"))).unwrap();
    };
    let wait = |h: &mut Harness<'static, Option<App>>, label: &str| {
        for _ in 0..450 {
            h.run_steps(1);
            if h.query_by_label_contains(label).is_some() {
                return;
            }
            std::thread::sleep(std::time::Duration::from_millis(100));
        }
        panic!("never shown: {label}");
    };
    shot(&mut h, "omega-empty");
    h.get_by_role(Role::TextInput).focus();
    h.run_steps(2);
    h.event(egui::Event::Paste("https://www.youtube.com/watch?v=jNQXAC9IVRw".into()));
    h.run_steps(2);
    h.key_press(Key::Enter);
    wait(&mut h, "jawed");
    std::thread::sleep(std::time::Duration::from_secs(3));
    shot(&mut h, "omega-ready");
    h.set_size(vec2(720.0, 500.0));
    shot(&mut h, "omega-small");
    h.set_size(vec2(1280.0, 760.0));
    app(&mut h).settings.theme = ThemeChoice::Light;
    shot(&mut h, "omega-light");
    app(&mut h).settings.theme = ThemeChoice::Dark;
    h.run_steps(2);
    h.get_by_role_and_label(Role::Button, "Download").click();
    h.run_steps(2);
    app(&mut h).go(Page::Songs);
    std::thread::sleep(std::time::Duration::from_secs(1));
    h.run_steps(2);
    app(&mut h).go(Page::Omega);
    wait(&mut h, "1 file saved");
    shot(&mut h, "omega-done");
    // Opens in Bassed's own video player.
    h.get_by_label("Open file").click();
    h.run_steps(5);
    assert!(app(&mut h).shows_video());
}

#[test]
fn noises_switch_and_remember_their_volume() {
    let dir = library("noises", 1);
    let mut h = harness(&dir, vec2(1280.0, 760.0));
    h.get_by_role_and_label(Role::Tab, "Noises").click();
    h.run_steps(2);
    h.get_by_label("Rain").click();
    h.run_steps(2);
    // A click on another one's bar turns that on too.
    h.get_by_label("Wind volume").click();
    h.run_steps(2);
    let on = |h: &mut Harness<'static, Option<App>>| {
        let on = app(h).noises_on;
        (0..on.len()).filter(|i| on[*i]).collect::<Vec<_>>()
    };
    assert_eq!(on(&mut h), [3, 7]);
    let volumes = &app(&mut h).settings.noise_volumes;
    assert!(volumes.len() == 1 && (volumes["Wind"] - 0.5).abs() < 0.02, "{volumes:?}");
    h.get_by_label("Turn all off").click();
    h.run_steps(2);
    assert!(on(&mut h).is_empty());
}

#[test]
fn the_mini_player_leads_back() {
    let dir = library("mini", 3);
    let mut h = harness(&dir, vec2(1280.0, 760.0));
    app(&mut h).queue.set(vec![1, 2], None, false);
    app(&mut h).now = Some(1);
    app(&mut h).mode = Mode::Mini;
    h.set_size(vec2(340.0, 252.0));
    h.run_steps(3);
    assert!(h.query_by_label("Back to the full window").is_none(), "only shown when needed");
    h.hover_at(egui::pos2(170.0, 100.0));
    h.run_steps(3);
    h.get_by_label("Back to the full window").click();
    h.run_steps(3);
    assert!(app(&mut h).mode == Mode::Normal);

    // And without a mouse.
    app(&mut h).mode = Mode::Mini;
    h.remove_cursor();
    h.run_steps(3);
    for _ in 0..12 {
        h.key_press(Key::Tab);
        h.run_steps(2);
        if h.query_by_label("Back to the full window").is_some_and(|b| b.is_focused()) {
            h.key_press(Key::Enter);
            h.run_steps(2);
            break;
        }
    }
    assert!(app(&mut h).mode == Mode::Normal);
}

#[test]
fn escape_always_leaves_full_screen() {
    let dir = library("full", 3);
    let mut h = harness(&dir, vec2(1280.0, 760.0));
    for now in [None, Some(1)] {
        app(&mut h).now = now;
        app(&mut h).mode = Mode::Full;
        h.run_steps(2);
        h.key_press(Key::Escape);
        h.run_steps(2);
        assert!(app(&mut h).mode == Mode::Normal, "{now:?}");
    }
}

/// cargo test --profile quick big_library -- --ignored --nocapture
#[test]
#[ignore]
fn big_library_stays_fast() {
    let dir = library("big", 20_000);
    let start = std::time::Instant::now();
    let mut h = harness(&dir, vec2(1600.0, 1000.0));
    println!("start with 20,000 songs: {:?}", start.elapsed());
    for page in [Page::Songs, Page::Artists, Page::Albums, Page::Search] {
        if page == Page::Search {
            app(&mut h).view.search = "song 7".into();
        }
        app(&mut h).go(page.clone());
        let first = std::time::Instant::now();
        h.step();
        let first = first.elapsed();
        h.hover_at(egui::pos2(900.0, 500.0));
        let start = std::time::Instant::now();
        for _ in 0..200 {
            h.event(egui::Event::MouseWheel {
                unit: egui::MouseWheelUnit::Point,
                delta: vec2(0.0, -900.0),
                phase: egui::TouchPhase::Move,
                modifiers: Modifiers::NONE,
                source: egui::MouseWheelSource::Wheel,
            });
            h.step();
        }
        let each = start.elapsed() / 200;
        println!("{page:?}: first frame {first:?}, scrolling {each:?} per frame");
        assert!(each.as_millis() < 8, "{page:?} is too slow to scroll smoothly");
    }
}

/// Pictures of every page, from the library in BASSED_DATA_DIR into BASSED_SHOTS.
#[test]
#[ignore]
fn pictures() {
    let dir = PathBuf::from(std::env::var_os("BASSED_DATA_DIR").expect("BASSED_DATA_DIR"));
    let out = PathBuf::from(std::env::var_os("BASSED_SHOTS").expect("BASSED_SHOTS"));
    let mut h = harness(&dir, vec2(1440.0, 860.0));
    app(&mut h).settings.muted = true;
    app(&mut h).toggle_mute();
    app(&mut h).toggle_mute();
    while app(&mut h).scan.running {
        h.step();
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    let songs: Vec<SongId> = {
        let mut ids: Vec<_> = app(&mut h).lib.songs.keys().copied().collect();
        app(&mut h).lib.sort(&mut ids, Sort::NewestAdded);
        ids
    };
    if app(&mut h).lib.playlists.len() == 1 {
        app(&mut h).create_playlist("Newest", songs[..40].to_vec(), None);
        app(&mut h).create_playlist("Nothing yet", vec![], None);
    }
    app(&mut h).queue.set(songs[..60].to_vec(), None, false);
    app(&mut h).now = Some(songs[0]);
    let song = app(&mut h).lib.songs[&songs[0]].clone();
    let shot = |h: &mut Harness<'static, Option<App>>, name: &str| {
        for _ in 0..12 {
            h.step();
            std::thread::sleep(std::time::Duration::from_millis(40));
        }
        h.render().unwrap().save(out.join(format!("{name}.png"))).unwrap();
    };
    app(&mut h).view.search = "love".into();
    app(&mut h).toasts.clear();
    let pages = [
        ("songs", Page::Songs),
        ("search", Page::Search),
        ("playlists", Page::Playlists),
        ("playlist", Page::Playlist(1)),
        ("folders", Page::Folders),
        ("artists", Page::Artists),
        ("artist", Page::Artist(song.artists.first().cloned().unwrap_or_default())),
        ("albums", Page::Albums),
        ("album", Page::Album(song.album.clone())),
        ("queue", Page::Queue),
        ("song", Page::SongInfo(song.id)),
        ("settings", Page::Settings),
    ];
    for (name, page) in pages {
        app(&mut h).go(page);
        shot(&mut h, name);
    }
    app(&mut h).open_editor(song.id);
    shot(&mut h, "editor");
    app(&mut h).settings.theme = ThemeChoice::Light;
    app(&mut h).go(Page::Songs);
    shot(&mut h, "songs-light");
    app(&mut h).ask(crate::app::Action::Reset);
    shot(&mut h, "dialog-light");
    app(&mut h).dialog = None;
    app(&mut h).settings.theme = ThemeChoice::Dark;
    app(&mut h).mode = Mode::Full;
    shot(&mut h, "full");
    app(&mut h).mode = Mode::Mini;
    h.set_size(vec2(340.0, 252.0));
    shot(&mut h, "mini");
    app(&mut h).mode = Mode::Normal;
    h.set_size(vec2(720.0, 500.0));
    shot(&mut h, "small");
}
