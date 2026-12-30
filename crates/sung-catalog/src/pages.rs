//! Pages that take one question to the site or a few, one after the other.

use std::sync::Arc;

use serde_json::json;
use sung_model::{
    Album, Artist, Collection, CollectionId, CollectionKind, LyricLine, Playlist, Shelf, Track,
};
use sung_net::Cancel;

use crate::answers::{self, Kind, Songs, Watch, more};
use crate::site::{Site, Trouble};
use crate::{Part, Video};

/// Home is asked for until it has this many shelves.
const SHELVES: usize = 8;
/// The longest playlist that is fetched.
const MOST_TRACKS: usize = 5000;
/// The most songs under an artist, and the least of a radio.
const POPULAR: usize = 30;
const RADIO: usize = 30;

/// An answer whose parts came one after the other.
type Answer<T> = Result<Part<T>, Trouble>;

fn browse(site: &Site, id: &str, cancel: &Cancel) -> Result<serde_json::Value, Trouble> {
    site.ask("browse", json!({"browseId": id}), cancel)
}

/// Home.
pub(crate) fn home(site: &Site, cancel: &Cancel) -> Result<Vec<Shelf>, Trouble> {
    let answer = browse(site, "FEmusic_home", cancel)?;
    let (mut shelves, mut next) = answers::home(&answer)?;
    let mut count = answers::home_count(&answer);
    while let Some(token) = next.take().filter(|_| count < SHELVES) {
        let answer = site.ask("browse", json!({"continuation": token}), cancel)?;
        let there = answers::home_count(&answer);
        if there == 0 {
            break;
        }
        count += there;
        let (more, after) = answers::home(&answer)?;
        shelves.extend(more);
        next = after;
    }
    Ok(shelves)
}

/// An album.
pub(crate) fn album(site: &Site, id: &str, cancel: &Cancel) -> Result<Album, Trouble> {
    let answer = browse(site, id, cancel)?;
    let mut album = answers::album(id, &answer)?;
    // A music video has scenes without the song, so it is longer than its row says and the words
    // come at the wrong times. Without that list the videos are better than nothing.
    if let Some(list) = answers::recorded(&answer)
        && let Ok(list) = browse(site, &format!("VL{list}"), cancel)
        && let Ok(songs) = answers::recordings(&list)
    {
        put_recordings(&mut album, songs);
    }
    Ok(album)
}

/// Puts the recordings of an album in the place of what its page has for them. One that is not
/// there under the same name and with the same length stays as it is.
fn put_recordings(album: &mut Album, mut songs: Vec<Arc<Track>>) {
    let length = |track: &Track| track.duration.map(|length| length.as_secs());
    let mut plays = (*album.extra.plays).clone();
    let tracks = album.tracks.iter().map(|track| {
        let same = |song: &Arc<Track>| {
            let apart = length(song).zip(length(track)).map(|(a, b)| a.abs_diff(b));
            song.title == track.title && apart.is_some_and(|apart| apart <= 1)
        };
        let Some(at) = songs.iter().position(same) else {
            return Arc::clone(track);
        };
        let song = songs.remove(at);
        if let Some(count) = plays.remove(&track.id) {
            plays.insert(song.id.clone(), count);
        }
        Arc::new(Track {
            id: song.id.clone(),
            remote: Arc::clone(&song.remote),
            ..(**track).clone()
        })
    });
    album.tracks = tracks.collect();
    Arc::make_mut(&mut album.extra).plays = Arc::new(plays);
}

/// The id of a playlist as players name it.
fn name_of(id: &str) -> &str {
    id.strip_prefix("VL").unwrap_or(id)
}

/// A mix is made up as it plays and has no page.
fn is_mix(id: &str) -> bool {
    id.starts_with("RD") && !id.starts_with("RDCLAK")
}

/// The beginning of a playlist, or with `after` all the rest of it. That is how many rows there
/// were before and what the site said to say for more.
pub(crate) fn playlist(
    site: &Site,
    id: &str,
    after: Option<(usize, &str)>,
    cancel: &Cancel,
) -> Answer<Playlist> {
    let id = name_of(id);
    if let Some((rows, token)) = after {
        let songs = rest(site, rows, token, cancel)?;
        return Ok(listed(id, Head::default(), songs, None));
    }
    if is_mix(id) {
        let songs = watch(site, None, Some(id), None, cancel)?.songs;
        let head = Head {
            title: "Mix".into(),
            ..Head::default()
        };
        let songs = Songs {
            tracks: songs,
            ..Songs::default()
        };
        return Ok(listed(id, head, songs, None));
    }
    let found = answers::playlist(&browse(site, &format!("VL{id}"), cancel)?)?;
    let mut songs = found.songs;
    let rows = songs.rows;
    let next = songs.next.take().filter(|_| rows < MOST_TRACKS);
    let head = Head {
        title: found.title,
        author: found.author,
        // It says how long it is before all of it is there.
        count: next.as_ref().map(|_| found.count),
        art: found.art,
    };
    let next = next.map(|token| format!("{rows}:{token}").into());
    Ok(listed(id, head, songs, next))
}

/// What stands over a list.
#[derive(Default)]
struct Head {
    title: Arc<str>,
    author: Option<Arc<str>>,
    count: Option<usize>,
    art: Option<sung_model::Art>,
}

fn listed(id: &str, head: Head, songs: Songs, next: Option<Arc<str>>) -> Part<Playlist> {
    let Songs { tracks, plays, .. } = songs;
    let count = match head
        .count
        .filter(|count| *count > 0)
        .unwrap_or(tracks.len())
    {
        1 => "1 song".to_owned(),
        count => format!("{count} songs"),
    };
    let detail = match head.author {
        Some(author) => format!("{author} · {count}"),
        None => count,
    };
    let summary = Collection {
        by: Arc::default(),
        id: CollectionId {
            kind: CollectionKind::OnlinePlaylist,
            id: id.into(),
        },
        title: head.title,
        detail: detail.into(),
        art: head.art.or_else(|| tracks.first()?.art.clone()),
    };
    Part {
        what: Playlist {
            summary,
            editable: false,
            more: more(next.as_ref()),
            tracks: tracks.into(),
            show: None,
            plays: Arc::new(plays),
        },
        next,
        is_last: true,
    }
}

/// Songs of a playlist from a place on.
fn rest(site: &Site, mut rows: usize, token: &str, cancel: &Cancel) -> Result<Songs, Trouble> {
    let mut songs = Songs::default();
    let mut next = Some(Arc::from(token));
    while let Some(token) = next.filter(|_| rows < MOST_TRACKS) {
        let body = json!({"continuation": token});
        let more = answers::more_songs(&site.ask("browse", body, cancel)?)?;
        if more.rows == 0 {
            break;
        }
        rows += more.rows;
        songs.tracks.extend(more.tracks);
        songs.plays.extend(more.plays);
        next = more.next;
    }
    Ok(songs)
}

/// An artist: first with the five songs of the page, whose lengths it does not say, then with
/// more songs of the playlist behind them. What is under them does not depend on those.
pub(crate) fn artist(
    site: &Site,
    id: &str,
    cancel: &Cancel,
    give: &mut dyn FnMut(Part<Artist>),
) -> Result<(), Trouble> {
    let page = id.strip_prefix("MPLA").unwrap_or(id);
    let (mut artist, longer) = answers::artist(id, &browse(site, page, cancel)?)?;
    let Some(longer) = longer else {
        give(Part::whole(artist));
        return Ok(());
    };
    give(Part {
        what: artist.clone(),
        next: None,
        is_last: false,
    });
    // The five are good enough if that does not work.
    let longer = browse(site, &longer, cancel).and_then(|answer| answers::playlist(&answer));
    if let Ok(longer) = longer {
        let songs: Vec<_> = longer.songs.tracks.into_iter().take(POPULAR).collect();
        artist.popular = in_place(&artist.popular, songs).into();
    }
    give(Part::whole(artist));
    Ok(())
}

/// The longer list, but with the songs that are on the page already in the places they have.
fn in_place(there: &[Arc<Track>], mut longer: Vec<Arc<Track>>) -> Vec<Arc<Track>> {
    let mut songs = Vec::with_capacity(there.len() + longer.len());
    for song in there {
        // The longer list knows more about it.
        let known = longer.iter().position(|other| other.id == song.id);
        songs.push(known.map_or_else(|| Arc::clone(song), |at| longer.remove(at)));
    }
    songs.extend(longer);
    songs
}

/// What the site plays with a song or a mix.
fn watch(
    site: &Site,
    video: Option<&str>,
    list: Option<&str>,
    params: Option<&str>,
    cancel: &Cancel,
) -> Result<Watch, Trouble> {
    let mut body = json!({
        "enablePersistentPlaylistPanel": true,
        "isAudioOnly": true,
        "tunerSettingValue": "AUTOMIX_SETTING_NORMAL",
    });
    if let Some(fields) = body.as_object_mut() {
        if let Some(video) = video {
            let mix = format!("RDAMVM{video}");
            fields.insert("videoId".to_owned(), video.into());
            fields.insert("playlistId".to_owned(), mix.into());
            if params.is_none() {
                let config = json!({"watchEndpointMusicConfig": {
                    "hasPersistentPlaylistPanel": true,
                    "musicVideoType": "MUSIC_VIDEO_TYPE_ATV",
                }});
                let name = "watchEndpointMusicSupportedConfigs";
                fields.insert(name.to_owned(), config);
            }
        }
        if let Some(list) = list {
            fields.insert("playlistId".to_owned(), list.into());
        }
        if let Some(params) = params {
            fields.insert("params".to_owned(), params.into());
        }
    }
    answers::watch(&site.ask("next", body, cancel)?)
}

/// A song by its id.
pub(crate) fn song(site: &Site, video: &str, cancel: &Cancel) -> Result<Arc<Track>, Trouble> {
    let found = watch(site, Some(video), None, None, cancel)?.songs;
    // A music video may be answered with the song it is of.
    let same = found.iter().find(|song| *song.id.0 == *video);
    same.or(found.first()).cloned().ok_or(Trouble::Unavailable)
}

/// Videos that some words find.
pub(crate) fn videos(site: &Site, words: &str, cancel: &Cancel) -> Result<Vec<Video>, Trouble> {
    let body = json!({"query": words, "params": Kind::Videos.params()});
    answers::videos(&site.ask("search", body, cancel)?)
}

/// Songs like this one, without it.
pub(crate) fn radio(site: &Site, video: &str, cancel: &Cancel) -> Result<Vec<Arc<Track>>, Trouble> {
    let mut songs = watch(site, Some(video), None, Some("wAEB"), cancel)?.songs;
    // The site gives fifty. The helper knows how to ask on if it ever gives a few.
    if songs.len() < RADIO {
        return Err(Trouble::Shape);
    }
    songs.retain(|song| *song.id.0 != *video);
    Ok(songs)
}

/// The words of a song, with times when the catalogue has them.
pub(crate) fn lyrics(
    site: &Site,
    video: &str,
    cancel: &Cancel,
) -> Result<Option<Vec<LyricLine>>, Trouble> {
    let Some(id) = watch(site, Some(video), None, None, cancel)?.lyrics else {
        return Ok(None);
    };
    let answer = site.ask_as_phone("browse", json!({"browseId": id}), cancel)?;
    Ok(answers::lyrics(&answer))
}
