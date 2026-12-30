//! What the library says becomes what the model means.

use std::sync::Arc;
use std::time::{Duration, SystemTime};

use sung_catalog::{Error, Want};
use sung_model::{CollectionKind, More, SearchFilter, View};

use crate::site::{Reply, Site, real};
use crate::{all, modules, open, open_at, wait};

#[test]
fn a_search_brings_a_bit_of_everything() {
    let dir = tempfile::tempdir().unwrap();
    let catalog = open(dir.path(), modules());
    let part = wait(|done| catalog.search("miles", SearchFilter::All, None, done)).unwrap();
    assert_eq!(part.next, None);
    let found = part.what;
    // One can be played, one is not available here and one has no sound.
    let [song] = &*found.tracks else {
        unreachable!("{:?}", found.tracks)
    };
    assert_eq!(&*song.id.0, "song0000001");
    assert_eq!(song.duration, Some(Duration::from_secs(563)));
    assert_eq!(song.artist_line(), "Miles");
    assert_eq!(
        song.album.as_ref().unwrap().id.as_deref(),
        Some("MPREb_blue")
    );
    assert_eq!(
        &*song.art.as_ref().unwrap().0,
        "https://pictures.test/song-544"
    );
    let top = found.top.unwrap();
    assert_eq!(
        (top.id.kind, &*top.id.id),
        (CollectionKind::Artist, "UCmiles")
    );
    assert_eq!(
        &*found.albums.first().unwrap().detail,
        "Album · Miles · 1959"
    );
    assert_eq!(found.artists.len(), 1);
    // The podcast among them is nothing this build can open.
    let [playlist] = &*found.playlists else {
        unreachable!("{:?}", found.playlists)
    };
    assert_eq!(playlist.id.kind, CollectionKind::OnlinePlaylist);
    assert_eq!(&*playlist.id.id, "PLbest");
}

#[test]
fn a_filter_brings_only_its_kind() {
    let dir = tempfile::tempdir().unwrap();
    let catalog = open(dir.path(), modules());
    let part = wait(|done| catalog.search("miles", SearchFilter::Albums, None, done)).unwrap();
    let found = part.what;
    assert_eq!((found.tracks.len(), found.albums.len()), (0, 1));
    assert_eq!(found.top, None);
    // A video is a song like any other.
    let part = wait(|done| catalog.search("miles", SearchFilter::Videos, None, done)).unwrap();
    let ids: Vec<_> = part.what.tracks.iter().map(|track| &*track.id.0).collect();
    assert_eq!(ids, ["video000001"]);
}

#[test]
fn home_shows_groups_only() {
    let dir = tempfile::tempdir().unwrap();
    let catalog = open(dir.path(), modules());
    let shelves = wait(|done| catalog.home(done)).unwrap();
    let [shelf] = &*shelves else {
        unreachable!("{shelves:?}")
    };
    let kinds: Vec<_> = shelf.items.iter().map(|item| item.id.kind).collect();
    assert_eq!(
        kinds,
        [CollectionKind::Album, CollectionKind::OnlinePlaylist]
    );
}

#[test]
fn songs_of_an_album_carry_its_picture_and_id() {
    let dir = tempfile::tempdir().unwrap();
    let catalog = open(dir.path(), modules());
    let album = wait(|done| catalog.album("MPREb_blue", done)).unwrap().what;
    assert_eq!(album.year.as_deref(), Some("1959"));
    let song = album.tracks.first().unwrap();
    assert_eq!(song.art, album.summary.art);
    assert_eq!(
        song.album.as_ref().unwrap().id.as_deref(),
        Some("MPREb_blue")
    );
    let nothing = wait(|done| catalog.album("MPREb_none", done));
    assert_eq!(nothing.unwrap_err(), Error::Unavailable);
}

#[test]
fn a_length_that_is_only_text_is_read() {
    let dir = tempfile::tempdir().unwrap();
    let catalog = open(dir.path(), modules());
    let playlist = wait(|done| catalog.playlist("VLPLbest", None, done)).unwrap();
    assert_eq!(playlist.next, None);
    let playlist = playlist.what;
    assert_eq!(&*playlist.summary.id.id, "PLbest");
    assert_eq!(&*playlist.summary.detail, "Someone · 2 songs");
    let lengths: Vec<_> = playlist
        .tracks
        .iter()
        .map(|song| song.duration.unwrap())
        .collect();
    assert_eq!(
        lengths,
        [Duration::from_secs(563), Duration::from_secs(3723)]
    );
}

#[test]
fn a_long_playlist_comes_in_two_parts() {
    let dir = tempfile::tempdir().unwrap();
    let catalog = open(dir.path(), modules());
    let first = wait(|done| catalog.playlist("PLlong", None, done)).unwrap();
    assert_eq!(
        (first.what.tracks.len(), first.what.more),
        (100, More::There)
    );
    // It says how long it is before all of it is there.
    assert_eq!(&*first.what.summary.detail, "Someone · 5000 songs");
    let rest = wait(|done| catalog.playlist("PLlong", first.next.as_deref(), done)).unwrap();
    assert_eq!((rest.what.tracks.len(), rest.next), (4900, None));
    let all = first.what.tracks.iter().chain(&*rest.what.tracks);
    let right = all
        .zip(0..)
        .all(|(song, number)| *song.id.0 == format!("song{number:07}"));
    assert!(right);
}

#[test]
fn a_search_for_one_kind_goes_on_until_there_is_no_more() {
    let dir = tempfile::tempdir().unwrap();
    let catalog = open(dir.path(), modules());
    let (mut next, mut parts, mut names) = (None::<Arc<str>>, Vec::new(), Vec::new());
    loop {
        let after = next.as_deref();
        let part = wait(|done| catalog.search("many", SearchFilter::Songs, after, done)).unwrap();
        parts.push(part.what.tracks.len());
        names.extend(part.what.tracks.iter().map(|song| song.id.0.to_string()));
        next = part.next;
        if next.is_none() {
            break;
        }
    }
    assert_eq!(parts, [40, 40, 40, 10]);
    let wanted: Vec<_> = (0..130).map(|number| format!("song{number:07}")).collect();
    assert_eq!(names, wanted);
}

#[test]
fn a_song_is_found_by_its_id() {
    let dir = tempfile::tempdir().unwrap();
    let catalog = open(dir.path(), modules());
    let song = wait(|done| catalog.song("song0000009", done)).unwrap();
    assert_eq!((&*song.id.0, &*song.title), ("song0000009", "Next"));
    let gone = wait(|done| catalog.song("gone0000000", done));
    assert_eq!(gone.unwrap_err(), Error::Unavailable);
}

#[test]
fn an_artist_has_songs_with_lengths_and_shelves() {
    let dir = tempfile::tempdir().unwrap();
    let catalog = open(dir.path(), modules());
    let artist = wait(|done| catalog.artist("UCmiles", done)).unwrap().what;
    assert!(artist.popular.len() == 2 && artist.popular.iter().all(|song| song.duration.is_some()));
    let titles: Vec<_> = artist.shelves.iter().map(|shelf| &*shelf.title).collect();
    assert_eq!(titles, ["Albums", "Similar artists"]);
    let all = artist.extra.songs.as_ref().map(|id| (id.kind, &*id.id));
    assert_eq!(all, Some((CollectionKind::OnlinePlaylist, "OLAKall")));
}

#[test]
fn radio_leaves_out_the_song_it_started_from() {
    let dir = tempfile::tempdir().unwrap();
    let catalog = open(dir.path(), modules());
    let songs = wait(|done| catalog.radio("song0000001", done)).unwrap();
    let [song] = &*songs else {
        unreachable!("{songs:?}")
    };
    assert_eq!(&*song.id.0, "song0000003");
    assert_eq!(song.duration, Some(Duration::from_secs(185)));
    assert!(song.art.is_some());
}

#[test]
fn lyrics_with_and_without_times_and_none() {
    let dir = tempfile::tempdir().unwrap();
    let catalog = open(dir.path(), modules());
    let timed = wait(|done| catalog.lyrics("timed", done)).unwrap().unwrap();
    let [pause, line] = &*timed else {
        unreachable!("{timed:?}")
    };
    assert_eq!(&*pause.text, "");
    assert_eq!(line.start, Some(Duration::from_millis(900)));
    let plain = wait(|done| catalog.lyrics("plain", done)).unwrap().unwrap();
    assert!(plain.len() == 3 && plain.iter().all(|line| line.start.is_none()));
    assert_eq!(wait(|done| catalog.lyrics("instrumental", done)), Ok(None));
}

#[test]
fn a_sound_address_and_the_format_asked_for() {
    let dir = tempfile::tempdir().unwrap();
    let catalog = open(dir.path(), modules());
    let sound = wait(|done| catalog.resolve("song0000001", Want::default(), done)).unwrap();
    assert!(sound.url.ends_with("bestaudio[protocol^=http][ext=webm]"));
    assert_eq!(sound.duration, Some(Duration::from_secs(212)));
    assert_eq!(
        sound.headers,
        [("User-Agent".to_owned(), "player".to_owned())]
    );
    let want = Want {
        saver: true,
        second: true,
        anew: false,
        loudness: false,
        song: false,
    };
    let sound = wait(|done| catalog.resolve("song0000001", want, done)).unwrap();
    assert!(sound.url.ends_with("[abr<=80][ext=m4a]"), "{}", sound.url);
    // Here the quick way has nothing and the thorough one does.
    let sound = wait(|done| catalog.resolve("riddle", Want::default(), done)).unwrap();
    assert!(sound.url.ends_with("[ext=webm]"), "{}", sound.url);
}

#[test]
fn a_row_that_makes_no_sense_costs_only_itself() {
    let dir = tempfile::tempdir().unwrap();
    let catalog = open(dir.path(), modules());
    let find = |what: &str| wait(|done| catalog.search(what, SearchFilter::Songs, None, done));
    let found = find("odd rows").unwrap().what;
    let titles: Vec<_> = found.tracks.iter().map(|track| &*track.title).collect();
    assert_eq!(titles, ["So What"]);
    // When it is all of them, "nothing found" would be a lie.
    let all = find("odd all").unwrap_err();
    assert_eq!(all, Error::Old("ytmusicapi".to_owned()));
}

#[test]
fn failures_have_a_kind() {
    let dir = tempfile::tempdir().unwrap();
    let catalog = open(dir.path(), modules());
    let resolve = |name: &str| wait(|done| catalog.resolve(name, Want::default(), done));
    assert_eq!(resolve("private").unwrap_err(), Error::Unavailable);
    // What the quick way says does not hide what the thorough one does.
    assert_eq!(resolve("closed").unwrap_err(), Error::Unavailable);
    // Both are told to sign in, but to one it is only said for a while.
    assert_eq!(resolve("grown").unwrap_err(), Error::SignIn);
    assert_eq!(resolve("bot").unwrap_err(), Error::Busy);
    assert_eq!(resolve("cable").unwrap_err(), Error::Offline);
    assert_eq!(resolve("abroad").unwrap_err(), Error::Region);
    assert_eq!(resolve("often").unwrap_err(), Error::Busy);
    let old = Error::Old("yt-dlp".to_owned());
    assert_eq!(resolve("changed").unwrap_err(), old);
    assert_eq!(resolve("offers").unwrap_err(), old);
    let find = |what: &str| wait(|done| catalog.search(what, SearchFilter::Songs, None, done));
    assert_eq!(find("busy").unwrap_err(), Error::Busy);
    assert_eq!(
        find("other shape").unwrap_err(),
        Error::Old("ytmusicapi".to_owned())
    );
    let search = wait(|done| catalog.search("offline", SearchFilter::Songs, None, done));
    assert_eq!(search.unwrap_err(), Error::Offline);
    let radio = wait(|done| catalog.radio("gone0000000", done));
    assert_eq!(radio.unwrap_err(), Error::Unavailable);
}

#[test]
fn how_loud_a_song_is_when_the_catalogue_says_so() {
    let dir = tempfile::tempdir().unwrap();
    let catalog = open(dir.path(), modules());
    let want = Want {
        loudness: true,
        ..Want::default()
    };
    // It is said beside the address and never waited for, so the program has to be there.
    wait(|done| catalog.home(done)).unwrap();
    let said = |name: &str| {
        let sound = wait(|done| catalog.resolve(name, want, done)).unwrap();
        sound.loudness
    };
    let loud = said("song0000009").unwrap();
    assert!((loud - -15.99).abs() < 0.001, "{loud}");
    assert_eq!(said("silent0001"), None);
    let quiet = wait(|done| catalog.resolve("song0000001", Want::default(), done));
    assert_eq!(quiet.unwrap().loudness, None, "nobody asked");
}

/// Who is signed in is asked for as such, and hears the song all the same when that fails.
#[test]
fn an_account_gets_better_sound_where_there_is_some() {
    let dir = tempfile::tempdir().unwrap();
    let catalog = open(dir.path(), modules());
    let file = dir.path().join("cookies.txt");
    std::fs::write(&file, "").unwrap();
    let find = |name: &str, want| wait(|done| catalog.resolve(name, want, done)).unwrap().url;
    let is_rich = |url: &str| url.contains("[abr>=200]");
    assert!(!is_rich(&find("riddle", Want::default())));
    catalog.use_cookies(Some((file, SystemTime::now())));
    let best = find("riddle", Want::default());
    assert!(best.ends_with("[abr>=200][ext=webm]"), "{best}");
    let (saver, anew) = (true, true);
    let less = Want {
        saver,
        ..Want::default()
    };
    let again = Want {
        anew,
        ..Want::default()
    };
    for want in [less, again] {
        assert!(!is_rich(&find("riddle", want)), "{want:?}");
    }
    // The stand-in has nothing for an account here.
    assert!(!is_rich(&find("song0000001", Want::default())));
    catalog.use_cookies(None);
    assert!(!is_rich(&find("riddle", Want::default())));
}

/// What somebody has at the site is read with their cookies, and only with those of the site.
#[test]
fn what_is_in_an_account_is_there_for_whom_it_belongs_to() {
    let dir = tempfile::tempdir().unwrap();
    let catalog = open(dir.path(), modules());
    let mine = |view, after: Option<&str>| wait(|done| catalog.mine(view, after, done));
    assert_eq!(mine(View::Liked, None).unwrap_err(), Error::SignIn);
    let file = dir.path().join("cookies.txt");
    let sign = |site: &str, word: &str| {
        let line = format!("#HttpOnly_{site}\tTRUE\t/\tTRUE\t1900000000\tSID\t{word}\n");
        std::fs::write(&file, line).unwrap();
        let at = SystemTime::UNIX_EPOCH + Duration::from_secs(word.len() as u64);
        catalog.use_cookies(Some((file.clone(), at)));
    };
    let private = |done| catalog.playlist("PLprivate", None, done);
    // The visit is over, which the site does not say.
    sign(".youtube.com", "ended");
    assert_eq!(mine(View::Playlists, None).unwrap_err(), Error::SignIn);
    assert_eq!(mine(View::Liked, None).unwrap_err(), Error::SignIn);
    assert_eq!(wait(private).unwrap_err(), Error::SignIn);
    sign(".youtube.com", "good");
    let lists = mine(View::Playlists, None).unwrap().what.playlists;
    // The liked songs have a place of their own.
    let named: Vec<_> = lists
        .iter()
        .map(|list| (&*list.id.id, &*list.title))
        .collect();
    assert_eq!(named, [("PLprivate", "Mine")]);
    assert_eq!(wait(private).unwrap().what.tracks.len(), 2);
    let first = mine(View::Liked, None).unwrap();
    assert_eq!(first.what.tracks.len(), 100);
    let rest = mine(View::Liked, first.next.as_deref()).unwrap();
    assert_eq!((rest.what.tracks.len(), rest.next), (4900, None));
    assert_eq!(&*rest.what.tracks[0].id.0, "song0000100");
    assert_eq!(mine(View::Genres, None).unwrap_err(), Error::Unavailable);
}

/// Home and what plays after a song are chosen for who is signed in. Once their visit is over they
/// get what anybody gets, and no error.
#[test]
fn what_is_recommended_is_for_who_is_signed_in() {
    let dir = tempfile::tempdir().unwrap();
    let site = Site::new(|ask| match &*ask.name {
        "browse FEmusic_home" => Reply::Json(real("home")),
        "play aGCdLKXNF3w" if ask.is_radio => Reply::Json(real("radio")),
        _ => Reply::Json(r#"{"continuationContents":{}}"#.into()),
    });
    let catalog = open_at(&site, dir.path(), Some(modules()));
    let file = dir.path().join("cookies.txt");
    let sign = |word: &str| {
        let line = format!(".youtube.com\tTRUE\t/\tTRUE\t1900000000\tSID\t{word}\n");
        std::fs::write(&file, line).unwrap();
        let at = SystemTime::UNIX_EPOCH + Duration::from_secs(word.len() as u64);
        catalog.use_cookies(Some((file.clone(), at)));
    };
    let home = || wait(|done| catalog.home(done)).unwrap();
    let radio = || wait(|done| catalog.radio("aGCdLKXNF3w", done)).unwrap();
    let (anybody, songs) = (home(), radio());
    sign("good");
    let theirs = home();
    assert_eq!(theirs.len(), 1);
    assert_eq!(&*theirs[0].title, "For you");
    assert_eq!(&*radio()[0].title, "Next for you");
    sign("ended");
    assert_eq!((home(), radio()), (anybody.clone(), songs.clone()));
    catalog.use_cookies(None);
    assert_eq!((home(), radio()), (anybody, songs));
}

/// The new releases under an album are chosen for who is signed in. Its songs do not wait for them,
/// and there are those for anybody if there are none for this person.
#[test]
fn what_is_new_under_an_album_is_for_who_is_signed_in() {
    let dir = tempfile::tempdir().unwrap();
    let site = Site::new(|_| Reply::Json(real("album")));
    let catalog = open_at(&site, dir.path(), Some(modules()));
    let file = dir.path().join("cookies.txt");
    let releases = |album: &str| {
        let parts = all(|each| catalog.album(album, each));
        let last = parts.last().unwrap();
        for part in &parts {
            assert_eq!(part.what.tracks, last.what.tracks);
            assert!(part.is_last || part.what.extra.releases.is_empty());
        }
        let releases = last.what.extra.releases.iter();
        releases
            .map(|one| one.title.to_string())
            .collect::<Vec<_>>()
    };
    let anybody = releases("MPREb_blue");
    assert_eq!(anybody.len(), 4);
    let line = ".youtube.com\tTRUE\t/\tTRUE\t1900000000\tSID\tgood\n";
    std::fs::write(&file, line).unwrap();
    catalog.use_cookies(Some((file, SystemTime::now())));
    assert_eq!(releases("MPREb_blue"), ["New for you"]);
    assert_eq!(
        releases("MPREb_none"),
        anybody,
        "the helper has no such album"
    );
}

/// A like goes to the account of who is signed in, and it is said when their visit is over.
#[test]
fn likes_go_to_the_account() {
    let dir = tempfile::tempdir().unwrap();
    let catalog = open(dir.path(), modules());
    assert!(catalog.rate(&["song0000001"], true, |_| {}).is_none());
    let file = dir.path().join("cookies.txt");
    for (word, wanted) in [("good", Ok(())), ("ended", Err(Error::SignIn))] {
        let line = format!(".youtube.com\tTRUE\t/\tTRUE\t1900000000\tSID\t{word}\n");
        std::fs::write(&file, line).unwrap();
        let at = SystemTime::UNIX_EPOCH + Duration::from_secs(word.len() as u64);
        catalog.use_cookies(Some((file.clone(), at)));
        for liked in [true, false] {
            let songs = ["song0000001", "song0000002"];
            let said = wait(|done| catalog.rate(&songs, liked, done).unwrap());
            assert_eq!(said, wanted, "{word}");
        }
    }
}

/// Whoever has a home directory with such a name does not get in, but has music.
#[test]
fn cookies_in_a_place_without_a_proper_name_are_left_out() {
    let dir = tempfile::tempdir().unwrap();
    let catalog = open(dir.path(), modules());
    #[cfg(unix)]
    let odd = std::os::unix::ffi::OsStringExt::from_vec(b"/home/\xff/cookies".to_vec());
    #[cfg(windows)]
    let odd = std::os::windows::ffi::OsStringExt::from_wide(&[0xd800]);
    let odd: std::ffi::OsString = odd;
    catalog.use_cookies(Some((odd.into(), SystemTime::now())));
    wait(|done| catalog.resolve("song0000001", Want::default(), done)).unwrap();
}

/// Who pays is asked for as such with one question, and the riddle in the address is solved here.
#[test]
fn who_pays_hears_a_song_after_one_question() {
    let deno = std::process::Command::new("deno").arg("--version").output();
    if deno.is_err() {
        eprintln!("skipped: only deno can stay");
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let catalog = open(dir.path(), modules());
    let file = dir.path().join("cookies.txt");
    std::fs::write(&file, ".youtube.com\tTRUE\t/\tTRUE\t0\tSID\tgood\n").unwrap();
    catalog.use_cookies(Some((file, SystemTime::now())));
    catalog.expect_songs();
    let find = |second| {
        let want = Want {
            second,
            ..Want::default()
        };
        wait(|done| catalog.resolve("paid0000001", want, done)).unwrap()
    };
    let sound = find(false);
    assert_eq!(
        sound.url,
        "https://sound.test/webm256000?n=abc&id=1&sig=xyz"
    );
    assert_eq!(sound.loudness, Some(-10.0));
    assert_eq!(sound.duration, Some(Duration::from_secs(212)));
    assert!(find(true).url.starts_with("https://sound.test/mp4258000?"));
    let kept = std::fs::read_dir(dir.path()).unwrap();
    let mut kept = kept.map(|file| file.unwrap().file_name());
    assert!(kept.any(|name| name == "player.json"), "for the next time");
}

/// In place of a music video comes the song, if it is wanted and there is one.
#[test]
fn the_song_of_a_music_video_is_found_for_who_is_signed_in() {
    let dir = tempfile::tempdir().unwrap();
    let catalog = open(dir.path(), modules());
    let file = dir.path().join("cookies.txt");
    std::fs::write(&file, ".youtube.com\tTRUE\t/\tTRUE\t0\tSID\tgood\n").unwrap();
    let find = |name: &str, song| {
        let want = Want {
            song,
            ..Want::default()
        };
        let sound = wait(|done| catalog.resolve(name, want, done)).unwrap();
        sound
            .song
            .map(|song| (song.id.0.to_string(), song.art.is_some()))
    };
    assert_eq!(find("clip0000001", true), None, "nobody is signed in");
    catalog.use_cookies(Some((file, SystemTime::now())));
    let song = Some(("song0000007".to_owned(), true));
    assert_eq!(find("clip0000001", true), song);
    assert_eq!(find("clip0000001", false), None, "it is not wanted");
    assert_eq!(find("video000001", true), None, "there is none");
}
