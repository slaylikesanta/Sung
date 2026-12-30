//! Names of artists lead to their pages, wherever they stand.

use std::sync::Arc;

use rune::Mods;
use sung_model::{ArtistRef, CollectionId, CollectionKind, Command, Layout, PageRequest, Setting};
use sung_testkit::State;

use crate::choosing::count;
use crate::rig::{CTRL, FRAME, Rig, WIDE};

fn page(id: &str) -> Command {
    Command::Open(PageRequest::Collection(CollectionId {
        kind: CollectionKind::Artist,
        id: id.into(),
    }))
}

/// Presses a name and returns what was asked for.
fn press(rig: &mut Rig, id: &str, mods: Mods) -> Vec<Command> {
    rig.engine.forget();
    let (x, y) = rig.runtime().find(id).unwrap_or_else(|| panic!("no {id}"));
    rig.runtime()
        .physical_input(rune::PhysicalInput::Modifiers(mods));
    rig.runtime().pointer_move(x, y);
    rig.runtime().pointer_down(x, y);
    rig.runtime().pointer_up(x, y);
    rig.wait(FRAME);
    rig.runtime()
        .physical_input(rune::PhysicalInput::Modifiers(Mods::default()));
    rig.wait(0.5);
    rig.engine.asked().clone()
}

/// The song that is on has a guest.
fn with_guest(rig: &mut Rig) {
    rig.engine.change(|now| {
        let player = Arc::make_mut(&mut now.player);
        let track = Arc::make_mut(player.track.as_mut().unwrap());
        // Not the name that others on the page behind have.
        track.artists[0].id = Some("host".into());
        track.artists.push(ArtistRef {
            name: "Guest".into(),
            id: Some("guest".into()),
        });
    });
    rig.wait(0.5);
}

#[test]
fn every_artist_of_the_song_that_is_on_has_a_link() {
    for id in ["host", "guest"] {
        let mut rig = Rig::new(State::Playing, WIDE);
        with_guest(&mut rig);
        rig.click("player song");
        rig.wait(1.0);
        assert!(press(&mut rig, id, Mods::default()).contains(&page(id)));
    }
}

/// It opens, and the song does not play. With the key for choosing it chooses the row.
#[test]
fn a_name_in_a_row_opens_and_does_not_play() {
    let mut rig = Rig::named("songs", WIDE);
    let asked = press(&mut rig, "artist1", CTRL);
    assert!(!asked.contains(&page("artist1")), "{asked:?}");
    assert_eq!(count(&mut rig).as_deref(), Some("1 song"));
    let mut rig = Rig::named("songs", WIDE);
    let asked = press(&mut rig, "artist1", Mods::default());
    assert!(asked.contains(&page("artist1")), "{asked:?}");
    let plays = |command: &Command| matches!(command, Command::Play { .. });
    assert!(!asked.iter().any(plays), "{asked:?}");
}

#[test]
fn a_name_under_a_cover_opens_the_artist_and_not_the_album() {
    let mut rig = Rig::new(State::Playing, WIDE);
    rig.wait(0.5);
    let names = rig.elements().into_iter().filter(|one| one.role == "link");
    let one = names
        .filter_map(|one| one.key)
        .find(|key| key.starts_with("artist"));
    let one = one.expect("no name on Home");
    let asked = press(&mut rig, &one, Mods::default());
    assert!(asked.contains(&page(&one)), "{asked:?}");
}

/// The albums of the library as covers and as a list.
#[test]
fn a_name_in_the_albums_of_the_library_opens_the_artist() {
    for grid in [true, false] {
        let mut rig = Rig::named("library", WIDE);
        rig.engine.change(|now| {
            let mut settings = (*now.settings).clone();
            let layout = Layout {
                grid: Some(grid),
                ..Layout::default()
            };
            settings.apply(Setting::Layout("albums".into(), layout));
            now.settings = settings.into();
        });
        rig.click("library tabs/2");
        rig.wait(0.8);
        let asked = press(&mut rig, "artist1", Mods::default());
        assert!(asked.contains(&page("artist1")), "{grid} {asked:?}");
    }
}
