//! Files that a person brings and takes along: pictures, playlists, their whole library.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command as Program;
use std::sync::Arc;
use std::time::Duration;

use sung_model::{
    Art, CollectionId, CollectionKind, Command, Crop, Edit, Fact, Loadable, PageBody, PageRequest,
    Problem, Question, Secret, Setting, Snapshot, Source, Status, Track,
};

use crate::rig::{Rig, texts, track};

pub(crate) fn ffmpeg(args: &[&str], to: &Path) {
    let done = Program::new("ffmpeg")
        .args(["-v", "error", "-nostdin", "-y"])
        .args(args)
        .arg(to)
        .status()
        .unwrap();
    assert!(done.success());
}

/// A picture with a red left and a blue right half.
fn picture(rig: &Rig) -> PathBuf {
    let path = rig.home.join("picture.png");
    let halves = "color=red:s=300x200[a];color=blue:s=300x200[b];[a][b]hstack";
    let args = ["-f", "lavfi", "-i", halves, "-frames:v", "1"];
    ffmpeg(&args, &path);
    path
}

fn plain(rig: &Rig, colour: &str) -> PathBuf {
    let path = rig.home.join(format!("{colour}.png"));
    let source = format!("color={colour}:s=64x64");
    ffmpeg(&["-f", "lavfi", "-i", &source, "-frames:v", "1"], &path);
    path
}

/// A picture as pixels, and its side.
pub(crate) fn pixels(path: &Path) -> (Vec<[u8; 3]>, usize) {
    let done = Program::new("ffmpeg")
        .args(["-v", "error", "-nostdin", "-i"])
        .arg(path)
        .args(["-f", "rawvideo", "-pix_fmt", "rgb24", "-"])
        .output()
        .unwrap();
    let (pixels, _) = done.stdout.as_chunks::<3>();
    (pixels.to_vec(), pixels.len().isqrt())
}

pub(crate) fn is_near(pixel: [u8; 3], wanted: [u8; 3]) -> bool {
    let far = |(a, b): (u8, u8)| a.abs_diff(b) > 12;
    !pixel.into_iter().zip(wanted).any(far)
}

fn song(rig: &Rig, name: &str, title: &str) -> PathBuf {
    let path = rig.home.join(name);
    let tags = [
        format!("title={title}"),
        "artist=Ann".to_owned(),
        "album=Files".to_owned(),
        "date=1998-05-01".to_owned(),
        "track=2/9".to_owned(),
        "genre=Folk".to_owned(),
    ];
    let mut args = vec!["-f", "lavfi", "-i", "sine=440:d=2"];
    for tag in &tags {
        args.extend(["-metadata", tag]);
    }
    ffmpeg(&args, &path);
    path
}

pub(crate) fn make(rig: &mut Rig, title: &str, tracks: Vec<Arc<Track>>) -> CollectionId {
    rig.send(Command::Edit(Edit::CreatePlaylist {
        title: title.into(),
        tracks,
    }));
    let is_it = |now: &Snapshot| {
        let mut all = now.library.playlists.iter();
        all.find(|list| *list.title == *title)
            .map(|list| list.id.clone())
    };
    let now = rig.until(|now| is_it(now).is_some());
    is_it(&now).unwrap()
}

fn cover(now: &Snapshot) -> Option<PathBuf> {
    let art = now.library.playlists[0].art.as_ref()?;
    let path = Path::new(&*art.0);
    path.is_absolute().then(|| path.to_owned())
}

#[test]
fn a_picture_of_ones_own_becomes_a_cover() {
    let mut rig = Rig::new();
    let from = picture(&rig);
    let id = make(&mut rig, "Mine", vec![track("tone-1")]);
    let set = |file: &Path, x: f32, zoom: f32| {
        Command::Edit(Edit::SetCover {
            id: id.clone(),
            file: file.to_owned(),
            crop: Crop { x, y: 0.5, zoom },
        })
    };
    rig.send(set(&from, 0.0, 2.0));
    let now = rig.until(|now| cover(now).is_some());
    let left = cover(&now).unwrap();
    let (seen, side) = pixels(&left);
    assert_eq!(side, 100);
    assert!(seen.iter().all(|pixel| is_near(*pixel, [254, 0, 0])));
    rig.send(set(&from, 1.0, 1.0));
    let now = rig.until(|now| cover(now).is_some_and(|cover| cover != left));
    let (seen, side) = pixels(&cover(&now).unwrap());
    assert_eq!(side, 200);
    assert!(seen.iter().all(|pixel| is_near(*pixel, [0, 0, 254])));
    // The file it came from may go, and what is no picture says so.
    fs::remove_file(&from).unwrap();
    let text = rig.home.join("text.png");
    fs::write(&text, "not a picture").unwrap();
    rig.send(set(&text, 0.5, 1.0));
    let now = rig.until(|now| !now.notices.is_empty());
    assert_eq!(
        texts(&now),
        ["Only PNG, JPEG and WebP pictures can be used."]
    );
    // The one from before is there as long as it can be had back.
    rig.close();
    rig.open();
    rig.send(Command::Undo);
    rig.send(Command::Set(Setting::ReduceMotion(true)));
    rig.until(|now| now.settings.reduce_motion);
    assert!(left.is_file());
    rig.send(Command::Edit(Edit::DeletePlaylist(id.clone())));
    rig.until(|now| now.library.playlists.is_empty());
    rig.close();
    rig.open();
    rig.close();
    assert_eq!(fs::read_dir(left.parent().unwrap()).unwrap().count(), 0);
}

#[test]
fn a_list_without_a_cover_shows_four() {
    let rig = Rig::new();
    let colours = ["red", "lime", "blue", "white"];
    let arts = colours.map(|colour| {
        let path = plain(&rig, colour);
        Art(path.to_str().unwrap().into())
    });
    let four = Art::of_list(arts.iter()).unwrap();
    let art = rig.engine().art();
    let bytes = art.bytes(&four, 100, 1 << 20).unwrap();
    let made = rig.home.join("made.jpg");
    fs::write(&made, &*bytes).unwrap();
    let (seen, side) = pixels(&made);
    assert_eq!(side, 120);
    let at = |x: usize, y: usize| seen[y * side + x];
    assert!(is_near(at(30, 30), [254, 0, 0]));
    assert!(is_near(at(90, 30), [0, 254, 0]));
    assert!(is_near(at(30, 90), [0, 0, 254]));
    assert!(is_near(at(90, 90), [254, 254, 254]));
    // It is kept: the four may go.
    for colour in &colours[1..] {
        fs::remove_file(rig.home.join(format!("{colour}.png"))).unwrap();
    }
    assert_eq!(art.bytes(&four, 100, 1 << 20).unwrap(), bytes);
    // In another size it cannot be made any more, so the first stands for all.
    let alone = art.bytes(&four, 500, 1 << 20).unwrap();
    assert_eq!(&*alone, &*fs::read(rig.home.join("red.png")).unwrap());
}

#[test]
fn a_playlist_goes_to_another_player_and_comes_back() {
    let mut rig = Rig::new();
    let first = song(&rig, "first.flac", "First");
    song(&rig, "sec ond.mp3", "Second");
    fs::write(rig.home.join("noise.mp3"), "this is no music").unwrap();
    let list = rig.home.join("list.m3u8");
    let text = "#EXTM3U\n#PLAYLIST:From elsewhere\nsec%20ond.mp3\nsec ond.mp3\nfirst.flac\n\
        noise.mp3\nhttps://radio.example/live\n";
    fs::write(&list, text).unwrap();
    rig.send(Command::ImportPlaylist(list));
    let now = rig.until(|now| !now.library.playlists.is_empty() && !now.notices.is_empty());
    assert_eq!(
        texts(&now),
        ["Added “From elsewhere” with 2 songs. 3 songs could not be found"]
    );
    let id = now.library.playlists[0].id.clone();
    rig.send(Command::Open(PageRequest::Collection(id.clone())));
    let now = rig.until(|now| matches!(now.collection(&id), Some(Loadable::Ready(_))));
    let Some(Loadable::Ready(PageBody::Playlist(page))) = now.collection(&id) else {
        panic!("no playlist");
    };
    let songs = page.tracks.clone();
    let titles: Vec<_> = songs.iter().map(|song| &*song.title).collect();
    assert_eq!(titles, ["Second", "First"]);
    assert_eq!(songs[1].source, Source::Local);
    // Its tags are known without its file.
    let question = Question::Details(songs[1].id.clone());
    rig.send(Command::Ask(question.clone()));
    let details = |now: &Snapshot| match now.fact(&question) {
        Some(Loadable::Ready(Fact::Details(about))) => Some((**about).clone()),
        _ => None,
    };
    let now = rig.until(|now| details(now).is_some());
    let about = details(&now).unwrap();
    assert_eq!((about.tags.year, about.tags.number), (Some(1998), Some(2)));
    assert_eq!(about.tags.genre.as_deref(), Some("Folk"));
    assert_eq!(about.sound.codec.as_deref(), Some("FLAC"));
    assert_eq!(about.size, Some(fs::metadata(&first).unwrap().len()));
    assert_eq!(about.file.as_deref(), Some(&*first));
    // What is not a file here is left out on the way back, and said.
    rig.send(Command::Edit(Edit::AddToPlaylist {
        id: id.clone(),
        tracks: vec![track("tone-1")],
    }));
    rig.until(|now| {
        matches!(now.collection(&id), Some(Loadable::Ready(PageBody::Playlist(page)))
            if page.tracks.len() == 3)
    });
    let out = rig.home.join("out.m3u8");
    rig.send(Command::ExportPlaylist {
        id,
        file: out.clone(),
    });
    let wanted = "Playlist saved as “out.m3u8”. 1 song is not a file on this computer";
    rig.until(|now| texts(now).last() == Some(&wanted));
    let written = fs::read_to_string(&out).unwrap();
    assert!(written.contains("#PLAYLIST:From elsewhere\n"));
    assert!(written.ends_with(&format!("#EXTINF:2,Ann - First\n{}\n", first.display())));
    // It plays.
    rig.play_tracks(songs.to_vec());
    let second = songs[0].id.0.to_string();
    rig.until_playing(&second);
}

#[test]
fn the_library_moves_to_another_computer() {
    let mut old = Rig::new();
    old.send(Command::Edit(Edit::Like(track("tone-1"), true)));
    make(&mut old, "Mine", vec![track("tone-2")]);
    old.send(Command::Set(Setting::Crossfade(7)));
    let file = old.home.join("library.json");
    old.send(Command::Export(file.clone()));
    old.until(|now| texts(now) == ["Library saved as “library.json”"]);
    let mut new = Rig::new();
    new.send(Command::Import(file.clone()));
    let now = new.until(|now| !now.notices.is_empty());
    assert_eq!(texts(&now), ["Added 1 liked song and 1 playlist"]);
    assert_eq!(
        (now.library.liked.len(), now.library.playlists.len()),
        (1, 1)
    );
    // The settings that nobody had touched there came along, and count at once.
    assert_eq!(now.settings.crossfade, 7);
    assert!(!now.settings.autoplay);
    new.send(Command::Import(file));
    new.until(|now| texts(now).last() == Some(&"Everything in it was here already"));
    new.close();
    new.open();
    assert_eq!(new.now().settings.crossfade, 7);
}

/// Songs that are only for somebody who is signed in, with the cookies of a browser.
#[test]
fn cookies_open_songs_that_need_a_login_until_they_are_forgotten() {
    let mut rig = Rig::new();
    rig.play(&["adult-1"]);
    let refused = |now: &Snapshot| now.player.status == Status::Failed(Problem::SignIn);
    rig.until(refused);
    assert_eq!(rig.now().sources.cookies, None);
    let file = rig.home.join("cookies.txt");
    fs::write(&file, "nothing").unwrap();
    rig.send(Command::UseCookies(file.clone()));
    let why = "not in the format of Netscape";
    rig.until(|now| texts(now).iter().any(|text| text.contains(why)));
    let line = |site| format!("{site}\tTRUE\t/\tTRUE\t1900000000\tSID\tsecret-word\n");
    let text = line(".youtube.com") + &line(".bank.example");
    fs::write(&file, text).unwrap();
    rig.send(Command::UseCookies(file.clone()));
    let now = rig.until(|now| now.sources.cookies.is_some());
    assert!(!format!("{now:?}").contains("secret-word"));
    // It is a copy, and without what is nobody's business here.
    fs::remove_file(&file).unwrap();
    let kept = rig.paths().data.join("secrets/cookies.txt");
    let text = fs::read_to_string(&kept).unwrap();
    assert!(text.contains("youtube.com") && !text.contains("bank"));
    rig.send(Command::Toggle);
    rig.until_playing("adult-1");
    rig.close();
    rig.open();
    assert_eq!(rig.now().sources.cookies, now.sources.cookies);
    rig.play(&["adult-2"]);
    rig.until_playing("adult-2");
    assert_eq!(fs::read_to_string(&kept).unwrap(), text);
    // Others take their place at once.
    fs::write(&file, line(".youtube.com").replace("SID", "OTHER")).unwrap();
    rig.send(Command::UseCookies(file));
    rig.until(|other| other.sources.cookies != now.sources.cookies);
    rig.play(&["adult-3"]);
    rig.until(refused);
    rig.send(Command::ForgetCookies);
    rig.until(|now| now.sources.cookies.is_none());
    assert!(!kept.exists());
    rig.play(&["adult-4"]);
    rig.until(refused);
}

/// The page where one signs in hands over the same as a file, but nothing of it is on the disk
/// before it is among the secrets.
#[test]
fn signing_in_opens_them_as_well() {
    let mut rig = Rig::new();
    let line = |site: &str| format!("{site}\tTRUE\t/\tTRUE\t1900000000\tSID\tsecret-word\n");
    rig.send(Command::SignIn(Secret::new("<html>")));
    rig.until(|now| {
        texts(now)
            .iter()
            .any(|text| text.contains("did not sign you in"))
    });
    let visit = Command::SignIn(Secret::new(&line(".youtube.com")));
    assert!(!format!("{visit:?}").contains("secret-word"));
    rig.send(visit);
    let now = rig.until(|now| now.sources.cookies.is_some());
    assert!(!format!("{now:?}").contains("secret-word"));
    rig.until(|now| texts(now).last() == Some(&"Signed in to YouTube"));
    rig.play(&["adult-1"]);
    rig.until_playing("adult-1");
}

/// What is in the account stands in the library with what is kept here, and is not left there for
/// who has signed out.
#[test]
fn what_is_in_an_account_is_in_the_library_until_one_signs_out() {
    let mut rig = Rig::new();
    let song = track("tone-l0");
    rig.send(Command::Edit(Edit::Like(Arc::clone(&song), true)));
    rig.send(Command::Edit(Edit::Like(track("tone-mine"), true)));
    let liked = |now: &Snapshot| now.library.liked.len();
    rig.until(|now| liked(now) == 2);
    let line = ".youtube.com\tTRUE\t/\tTRUE\t1900000000\tSID\tgood\n";
    rig.send(Command::SignIn(Secret::new(line)));
    // One of the 250 there is liked here as well.
    let now = rig.until(|now| liked(now) == 251 && now.library.online.len() == 1);
    assert_eq!(&*now.library.liked[0].id.0, "tone-mine");
    assert_eq!(&*now.library.liked[1].id.0, "tone-l0");
    assert!(now.library.playlists.is_empty());
    // It is one list to whoever opens or plays it.
    let id = CollectionId {
        kind: CollectionKind::Liked,
        id: "".into(),
    };
    let page = PageRequest::Collection(id.clone());
    rig.send(Command::Open(page.clone()));
    rig.until(|now| {
        matches!(now.page(&page), Some(Loadable::Ready(PageBody::Playlist(list)))
            if list.tracks.len() == 251 && &*list.summary.detail == "251 songs")
    });
    rig.send(Command::PlayCollection { id, shuffle: false });
    rig.until(|now| now.queue.items.len() == 251);
    // Whatever is liked here or no longer is so there as well, and stands here only once.
    rig.send(Command::Edit(Edit::Like(song, false)));
    let now = rig.until(|now| liked(now) == 250);
    assert_eq!(&*now.library.liked[1].id.0, "tone-l1");
    let new = vec![track("tone-l1"), track("tone-new")];
    rig.send(Command::Edit(Edit::LikeAll(new, true)));
    rig.until(|now| liked(now) == 251);
    let told = rig.home.join("modules/likes");
    let wanted = "tone-l0 INDIFFERENT\ntone-new LIKE\n";
    rig.until(|_| fs::read_to_string(&told).is_ok_and(|told| told == wanted));
    // What the account does not take is said, and the song stays liked here.
    rig.send(Command::Edit(Edit::Like(track("tone-refused"), true)));
    let now = rig.until(|now| {
        let words = "“Tone-refused” could not be liked on YouTube. Sign in again, in Settings";
        texts(now).contains(&words)
    });
    assert_eq!(&*now.library.liked[0].id.0, "tone-refused");
    rig.send(Command::ForgetCookies);
    // Those liked here stay.
    let now = rig.until(|now| liked(now) == 4);
    assert!(now.library.online.is_empty());
}

/// Home is the one of whoever is signed in, and nobody else sees it afterwards.
#[test]
fn home_is_chosen_for_who_is_signed_in() {
    let mut rig = Rig::new();
    let theirs = |now: &Snapshot| match now.page(&PageRequest::Home) {
        Some(Loadable::Ready(PageBody::Home(shelves))) => {
            Some(shelves.iter().any(|shelf| shelf.title.ends_with("for you")))
        }
        _ => None,
    };
    rig.send(Command::Open(PageRequest::Home));
    rig.until(|now| theirs(now) == Some(false));
    let line = ".youtube.com\tTRUE\t/\tTRUE\t1900000000\tSID\tgood\n";
    rig.send(Command::SignIn(Secret::new(line)));
    rig.until(|now| theirs(now) == Some(true));
    rig.send(Command::ForgetCookies);
    rig.until(|now| theirs(now) == Some(false));
}

/// What is listened to goes into the history of the account when that is wished, and nothing of a
/// private session does.
#[test]
fn what_is_played_is_told_to_the_account_only_when_wished() {
    let mut rig = Rig::new();
    let line = ".youtube.com\tTRUE\t/\tTRUE\t1900000000\tSID\tgood\n";
    let play = |rig: &mut Rig, song: &str| {
        rig.play(&[song]);
        rig.until_playing(song);
        // More than half of it, at the speed at which a person hears it.
        rig.pass(Duration::from_secs(2));
        rig.until(|now| now.player.status == Status::Paused);
    };
    let wish = |on| Command::Set(Setting::YoutubeHistory(on));
    rig.listener.set_speed(1);
    rig.send(Command::Set(Setting::Autoplay(false)));
    rig.send(wish(true));
    play(&mut rig, "tone-nobody");
    rig.send(wish(false));
    rig.send(Command::SignIn(Secret::new(line)));
    rig.until(|now| now.sources.cookies.is_some());
    play(&mut rig, "tone-unasked");
    rig.send(wish(true));
    rig.send(Command::Private(true));
    play(&mut rig, "tone-private");
    rig.send(Command::Private(false));
    play(&mut rig, "tone-heard");
    let history = rig.home.join("modules").join("history");
    rig.until(|_| fs::read_to_string(&history).is_ok_and(|text| !text.is_empty()));
    assert_eq!(fs::read_to_string(&history).unwrap(), "tone-heard\n");
}
