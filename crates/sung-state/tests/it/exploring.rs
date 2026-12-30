//! What there is to discover opens from what was kept, and is not asked for more than needed.

use std::fs;
use std::sync::Arc;
use std::time::{Duration, SystemTime};

use sung_model::{
    Charts, Command, Explore, Explored, Front, Loadable, Mood, PageBody, PageRequest, Snapshot,
};
use sung_store::{Dirs, SavedExplored, Store};

use crate::rig::{Rig, album};

const FRONT: PageRequest = PageRequest::Explore(Explore::Front);

fn charts(country: &str) -> PageRequest {
    PageRequest::Explore(Explore::Charts(country.into()))
}

fn page(now: &Snapshot, request: &PageRequest) -> Option<Explored> {
    match now.page(request) {
        Some(Loadable::Ready(PageBody::Explored(page))) => Some(page.clone()),
        _ => None,
    }
}

/// The first mood there is, which says how often the page was asked for.
fn mood(now: &Snapshot) -> Option<String> {
    match page(now, &FRONT)? {
        Explored::Front(front) => Some(front.moods.first()?.name.to_string()),
        _ => None,
    }
}

fn ago(hours: u64) -> u64 {
    let now = SystemTime::now().duration_since(SystemTime::UNIX_EPOCH);
    now.unwrap().as_secs() - hours * 60 * 60
}

/// Closes the engine and opens it on a page that was fetched so many hours ago.
fn with_kept(rig: &mut Rig, hours: u64) {
    rig.close();
    let dirs = Dirs {
        config: rig.paths().config,
        data: rig.paths().data,
        old: None,
    };
    let mood = Mood {
        name: "Kept".into(),
        colour: 0xa4_c5ff,
        id: "kept".into(),
    };
    let front = Front {
        moods: Arc::new([mood]),
        ..Front::default()
    };
    let (store, _) = Store::open(&dirs, |_| {}).unwrap();
    store.save_explored(&SavedExplored {
        front: Some((ago(hours), Arc::new(front))),
        charts: Some((ago(hours), "SE".into(), Arc::new(Charts::default()))),
    });
    drop(store);
    rig.open();
}

fn asked(rig: &Rig) -> usize {
    fs::read(rig.home.join("modules/explored")).map_or(0, |calls| calls.len())
}

#[test]
fn it_is_fetched_once_and_there_at_the_next_start() {
    let mut rig = Rig::new();
    rig.send(Command::Open(FRONT));
    rig.until(|now| mood(now).as_deref() == Some("Mood 1"));
    // Looking away and back asks nobody.
    rig.send(Command::Close(FRONT));
    rig.send(Command::Open(FRONT));
    rig.until(|now| mood(now).is_some());
    rig.send(Command::Open(charts("SE")));
    rig.until(|now| page(now, &charts("SE")).is_some());
    rig.close();
    rig.open();
    assert!(rig.now().pages.is_empty());
    rig.send(Command::Open(FRONT));
    rig.send(Command::Open(charts("SE")));
    // Both are in the first snapshot that has any page of these.
    let now = rig.until(|now| now.pages.len() == 2);
    assert_eq!(mood(&now).as_deref(), Some("Mood 1"));
    assert!(page(&now, &charts("SE")).is_some());
    rig.pass(Duration::from_millis(100));
    assert_eq!(asked(&rig), 1);
}

#[test]
fn an_older_one_is_shown_until_there_is_a_newer_one() {
    let mut rig = Rig::new();
    with_kept(&mut rig, 5);
    rig.send(Command::Open(FRONT));
    rig.until(|now| mood(now).as_deref() == Some("Kept"));
    rig.pass(Duration::from_millis(100));
    assert_eq!(asked(&rig), 0);
    with_kept(&mut rig, 7);
    let hold = rig.home.join("modules/hold-explore");
    fs::write(&hold, "").unwrap();
    rig.send(Command::Open(FRONT));
    rig.until(|now| mood(now).as_deref() == Some("Kept"));
    fs::remove_file(&hold).unwrap();
    rig.until(|now| mood(now).as_deref() == Some("Mood 1"));
}

#[test]
fn what_was_new_long_ago_is_not_shown_and_a_country_is_not_another() {
    let mut rig = Rig::new();
    with_kept(&mut rig, 24 * 31);
    let hold = rig.home.join("modules/hold-explore");
    fs::write(&hold, "").unwrap();
    rig.send(Command::Open(FRONT));
    let now = rig.until(|now| now.page(&FRONT).is_some());
    assert_eq!(now.page(&FRONT), Some(&Loadable::Loading));
    with_kept(&mut rig, 1);
    rig.send(Command::Open(charts("NO")));
    let now = rig.until(|now| now.page(&charts("NO")).is_some());
    assert_eq!(now.page(&charts("NO")), Some(&Loadable::Loading));
    fs::remove_file(&hold).unwrap();
    rig.until(|now| page(now, &charts("NO")).is_some());
}

/// Nothing of it goes to the disk while nothing is remembered.
#[test]
fn a_private_look_leaves_nothing() {
    let mut rig = Rig::new();
    rig.send(Command::Private(true));
    rig.send(Command::Open(FRONT));
    rig.until(|now| mood(now).as_deref() == Some("Mood 1"));
    rig.close();
    let dirs = Dirs {
        config: rig.paths().config,
        data: rig.paths().data,
        old: None,
    };
    let (store, _) = Store::open(&dirs, |_| {}).unwrap();
    assert_eq!(store.explored().unwrap(), SavedExplored::default());
}

/// What is new was chosen for whom it was fetched for, and nothing of it stays for the next one.
#[test]
fn what_was_new_for_somebody_else_is_not_shown() {
    let mut rig = Rig::new();
    with_kept(&mut rig, 1);
    let file = rig.home.join("cookies.txt");
    let line = ".youtube.com\tTRUE\t/\tTRUE\t1900000000\tSID\tgood\n";
    fs::write(&file, line).unwrap();
    rig.send(Command::Open(FRONT));
    rig.until(|now| mood(now).as_deref() == Some("Kept"));
    rig.send(Command::UseCookies(file));
    rig.until(|now| now.sources.cookies.is_some());
    let now = rig.until(|now| now.page(&FRONT).is_some());
    assert_ne!(mood(&now).as_deref(), Some("Kept"));
    rig.close();
    rig.open();
    rig.send(Command::Open(FRONT));
    let now = rig.until(|now| now.page(&FRONT).is_some());
    assert_ne!(mood(&now).as_deref(), Some("Kept"));
}

/// What is new for a person stands under an album. Its songs are there and play before that comes.
#[test]
fn an_album_does_not_wait_for_what_is_new_for_somebody() {
    let mut rig = Rig::new();
    let hold = rig.home.join("modules/hold-releases");
    fs::write(&hold, "").unwrap();
    let file = rig.home.join("cookies.txt");
    let line = ".youtube.com\tTRUE\t/\tTRUE\t1900000000\tSID\tgood\n";
    fs::write(&file, line).unwrap();
    rig.send(Command::UseCookies(file));
    rig.until(|now| now.sources.cookies.is_some());
    let id = album("MPREb_x");
    let request = PageRequest::Collection(id);
    let releases = |now: &Snapshot| match now.page(&request) {
        Some(Loadable::Ready(PageBody::Album(album))) => {
            assert_eq!(album.tracks.len(), 8);
            Some(album.extra.releases.len())
        }
        _ => None,
    };
    rig.send(Command::Open(request.clone()));
    rig.until(|now| releases(now) == Some(0));
    rig.send(Command::PlayCollection {
        id: album("MPREb_y"),
        shuffle: false,
    });
    let now = rig.until_playing("y-0");
    assert_eq!(now.queue.items.len(), 8);
    assert_eq!(releases(&now), Some(0));
    fs::remove_file(&hold).unwrap();
    rig.until(|now| releases(now) == Some(1));
}
