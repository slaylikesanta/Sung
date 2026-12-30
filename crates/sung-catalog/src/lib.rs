//! The online catalogue: search, pages, radio, lyrics, and where a song's sound is.
//!
//! The site is asked directly, over connections that stay open: for pages (`site`) and for where
//! a song's sound is (`player`). It has no contract with anybody but its own page, so there is a
//! way back. What it answers in a shape that is not known here is asked again of two Python
//! programs, which others keep up to date: `browse` holds `ytmusicapi`, for pages, and `stream`
//! holds `yt-dlp`, for songs that are not simply handed out. Each starts with its first question or
//! shortly before, stays for the next ones, because importing the library and greeting the server
//! costs half a second, and ends after five idle minutes.
//!
//! Asking never blocks. The answer comes to a closure on a thread of this crate, which should
//! pass it on and return. The [`Ticket`] stands for the question: dropping it withdraws it.

mod answers;
mod crew;
mod error;
mod explore;
mod extra;
mod finder;
mod finding;
mod helper;
mod lean;
mod pages;
mod player;
mod podcasts;
mod rows;
mod shelf;
mod site;
mod threads;
mod ticket;
mod wire;

use std::io;
use std::ops::RangeInclusive;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, SystemTime};

use parking_lot::Mutex;
use serde_json::{Value, json};
use sung_model::{
    Album, Artist, Collection, CollectionId, Explore, Explored, LyricLine, Playlist, SearchFilter,
    SearchResults, Shelf, Track, View,
};
use sung_net::{Cancel, Client};

use crew::{Crew, Hand};
pub use error::Error;
use finder::Finder;
pub use finding::Finding;
use finding::{Helpers, Sounds};
use helper::Helper;
pub use player::SITE as SOUND_SITE;
pub use site::{PICTURES, SITE};
use site::{Site, Trouble};
use ticket::Slot;
pub use ticket::Ticket;

/// How long a page may take.
const PAGE: Duration = Duration::from_secs(40);
/// How long the new releases under an album may take, after which it has those for anybody.
const RELEASES: Duration = Duration::from_secs(10);
/// How long finding a sound address may take. It is several requests and a small program.
const RESOLVE: Duration = Duration::from_secs(60);

/// How long a helper program is worth keeping without a question. Together they hold 100 MB, and
/// starting one again costs half a second. The site is asked directly, so a question they get is
/// an exception, and what comes of it, a page and its next part, comes within a minute.
pub const IDLE: Duration = Duration::from_mins(1);

/// What the catalogue needs from its surroundings.
#[derive(Clone, Debug)]
pub struct Config {
    /// Opens the connections for sound.
    pub client: Client,
    /// The Python to run, by path or by name.
    pub python: PathBuf,
    /// A directory for the helper program, which is written there from this binary.
    pub directory: PathBuf,
    /// Where Python looks for modules first. For tests, which bring their own catalogue.
    pub modules: Option<PathBuf>,
    /// Newer libraries than the installed ones, if there are any; see [`Catalog::renewed`].
    pub renewed: Option<PathBuf>,
    /// How long a helper program without questions is kept, usually [`IDLE`].
    pub idle: Duration,
    /// Where the site is asked for pages, usually [`SITE`]. Without it only `ytmusicapi` is.
    pub site: Option<String>,
    /// Where it is asked for sound, usually [`SOUND_SITE`]. Without it only `yt-dlp` is.
    pub sound_site: Option<String>,
}

/// Where a song's sound is.
#[derive(Clone, Debug, PartialEq)]
pub struct Sound {
    /// The address. It stops working after some hours.
    pub url: String,
    /// Headers to send with it.
    pub headers: Vec<(String, String)>,
    /// How long the song is, when known.
    pub duration: Option<Duration>,
    /// How loud it is as a whole, in LUFS, when the catalogue says so.
    pub loudness: Option<f32>,
    /// The song that this is the sound of, if a music video was asked for and [`Want::song`].
    pub song: Option<Track>,
    /// How it was found and how long each step took, for people who look for lost time.
    pub how: String,
}

/// A video that was found.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Video {
    /// It as a song: its id, its title, whose it is and how long.
    pub track: Track,
    /// It was made for the song, as the catalogue has it.
    pub is_official: bool,
}

/// Where the pictures of a video are, without its sound: an MP4 in pieces, with an index.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Pictures {
    /// The address. It stops working after some hours.
    pub url: String,
    /// Headers to send with it.
    pub headers: Vec<(String, String)>,
    /// How long the video is, when known.
    pub duration: Option<Duration>,
    /// The bytes that say how it is made.
    pub head: RangeInclusive<u64>,
    /// Those of the index.
    pub index: RangeInclusive<u64>,
    /// In pixels.
    pub width: u32,
    /// In pixels.
    pub height: u32,
    /// Pictures a second.
    pub rate: u32,
}

/// An answer, or a part of one.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Part<T> {
    /// What is there. A later part of the same answer has all of this as well.
    pub what: T,
    /// What to ask for to go on in a list. `None` at the end.
    pub next: Option<Arc<str>>,
    /// Whether this is the whole answer. After it nothing else comes.
    pub is_last: bool,
}

impl<T> Part<T> {
    /// An answer in one piece that does not go on.
    pub(crate) fn whole(what: T) -> Self {
        Self {
            what,
            next: None,
            is_last: true,
        }
    }
}

/// How to look for a song's sound.
#[expect(
    clippy::struct_excessive_bools,
    reason = "each is a wish of its own, and any of them may come with any other"
)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Want {
    /// Around 64 kbit/s instead of the best there is.
    pub saver: bool,
    /// Prefer the other format than usual, because the usual one did not work.
    pub second: bool,
    /// Begin anew with the site, because it did not keep to the address it gave before.
    pub anew: bool,
    /// [`Sound::loudness`] is wanted, also if it has to be asked for on its own. Nothing waits for
    /// it: it is left out when it is not there with the address.
    pub loudness: bool,
    /// What is asked for is a music video, and the song it is of is wanted in its place. Only
    /// somebody who is signed in is told of it.
    pub song: bool,
}

/// The catalogue. Dropping it withdraws every question and ends the helper programs.
#[derive(Debug)]
pub struct Catalog {
    site: Option<Direct>,
    /// Before the helpers: it waits for its threads, which may still ask them.
    sounds: Sounds,
    helpers: Arc<Helpers>,
    cookies: Mutex<Option<(PathBuf, SystemTime)>>,
}

/// The way to the site without the helper.
#[derive(Debug)]
struct Direct {
    site: Arc<Site>,
    finder: Arc<Finder>,
    /// Asks. Dropped after everything it waits for was withdrawn.
    crew: Crew,
}

impl Drop for Direct {
    fn drop(&mut self) {
        self.site.close();
        self.finder.close();
    }
}

impl Direct {
    fn new(address: String) -> io::Result<Self> {
        let crew = Crew::new()?;
        let site = Arc::new(Site::new(address));
        Ok(Self {
            finder: Arc::new(Finder::new(Arc::clone(&site), crew.hand())),
            site,
            crew,
        })
    }

    fn hand(&self) -> Hand {
        self.crew.hand()
    }
}

/// Makes an answer of what the helper says.
type Read<T> = fn(Value) -> Result<T, Error>;

impl Catalog {
    /// Prepares the helper. No program is started yet.
    pub fn new(config: Config) -> io::Result<Self> {
        let site = config.site.clone().map(Direct::new).transpose()?;
        let sound = config.sound_site.clone();
        let sound = sound.map(|address| player::Site::new(config.client.clone(), address));
        let config = Arc::new(helper::install(config)?);
        let helpers = Arc::new(Helpers {
            browse: Arc::new(Helper::new("browse", Arc::clone(&config))?),
            stream: Helper::new("stream", config)?,
        });
        Ok(Self {
            site,
            sounds: Sounds::new(sound, Arc::clone(&helpers)),
            helpers,
            cookies: Mutex::default(),
        })
    }

    /// Asks the site by `way`, which may give parts, and if that does not understand it the helper
    /// by `question`, whose answer is read by `read`.
    fn ask<T: 'static>(
        &self,
        question: Value,
        read: Read<T>,
        way: impl FnOnce(&Site, &Cancel, &mut dyn FnMut(T)) -> Result<(), Trouble> + Send + 'static,
        mut each: impl FnMut(Result<T, Error>) + Send + 'static,
    ) -> Ticket {
        let Some(direct) = &self.site else {
            let ticket = self.helpers.browse.ask(question, PAGE, move |answer| {
                each(answer.and_then(read));
            });
            return ticket.into();
        };
        let slot = Arc::new(Slot::default());
        let (site, helper) = (Arc::clone(&direct.site), Arc::clone(&self.helpers.browse));
        let of = Arc::clone(&slot);
        direct.hand().start(move || {
            let cancel = &of.cancel;
            let done = way(&site, cancel, &mut |part| {
                if !cancel.is_cancelled() {
                    each(Ok(part));
                }
            });
            let Err(trouble) = done else {
                return;
            };
            if cancel.is_cancelled() {
                return;
            }
            match trouble.settled() {
                Some(error) => each(Err(error)),
                None => of.hand_over(|| {
                    helper.ask(question, PAGE, move |answer| {
                        each(no_better(answer).and_then(read));
                    })
                }),
            }
        });
        slot.into()
    }

    /// Asks for what the site chooses for the person who is signed in, which the helper does. If it
    /// cannot, or their visit is over, the site is asked by `way` for what it chooses for anybody.
    /// Without somebody who is signed in this is [`Self::ask`].
    fn ask_for_them<T: 'static>(
        &self,
        mut question: Value,
        read: Read<T>,
        way: impl FnOnce(&Site, &Cancel) -> Result<T, Trouble> + Send + 'static,
        done: impl FnOnce(Result<T, Error>) + Send + 'static,
    ) -> Ticket {
        let cookies = self.signed();
        if cookies.is_null() {
            let way =
                |site: &Site, cancel: &Cancel, give: &mut dyn FnMut(T)| way(site, cancel).map(give);
            return self.ask(question, read, way, only(done));
        }
        if let Value::Object(fields) = &mut question {
            fields.insert("cookies".to_owned(), cookies);
        }
        let direct = self.site.as_ref();
        let direct = direct.map(|direct| (direct.hand(), Arc::clone(&direct.site)));
        let slot = Arc::new(Slot::default());
        let of = Arc::clone(&slot);
        slot.hand_over(|| {
            self.helpers.browse.ask(question, PAGE, move |answer| {
                let error = match answer.and_then(read) {
                    // Nobody else is answered then either.
                    Err(error) if !matches!(error, Error::Offline | Error::Busy) => error,
                    found => return done(found),
                };
                let Some((hand, site)) = direct else {
                    return done(Err(error));
                };
                hand.start(move || {
                    let found = way(&site, &of.cancel);
                    if !of.cancel.is_cancelled() {
                        done(found.map_err(|trouble| trouble.settled().unwrap_or(error)));
                    }
                });
            })
        });
        slot.into()
    }

    /// The shelves on Home: those for the person who is signed in, or for anybody.
    pub fn home(&self, done: impl FnOnce(Result<Vec<Shelf>, Error>) + Send + 'static) -> Ticket {
        self.ask_for_them(
            json!({"op": "home"}),
            |answer| read(answer).map(|shelves: Vec<wire::Shelf>| wire::all(shelves)),
            pages::home,
            done,
        )
    }

    /// What some words find, some 20 of each kind. `after` is `None` or what the part before said
    /// in [`Part::next`].
    ///
    /// A search for everything may be asked for again with every letter. Its answer comes in
    /// parts, each of which is the page with what is there by then. While
    /// [`SearchResults::more`] is [`More::Coming`](sung_model::More::Coming) some kinds of result
    /// are not there yet.
    pub fn search(
        &self,
        query: &str,
        filter: SearchFilter,
        after: Option<&str>,
        mut each: impl FnMut(Result<Part<SearchResults>, Error>) + Send + 'static,
    ) -> Ticket {
        let name = match filter {
            SearchFilter::All => "all",
            SearchFilter::Songs => "songs",
            SearchFilter::Albums => "albums",
            SearchFilter::Artists => "artists",
            SearchFilter::Playlists => "playlists",
            SearchFilter::Videos => "videos",
            SearchFilter::Podcasts => return self.podcasts(query, each),
        };
        let words = query.to_owned();
        let question = move |after: usize| json!({"op": "search", "query": words, "filter": name, "after": after});
        let read = |answer: Value| read(answer).map(|found: wire::Search| found.into());
        let place = Place::of(after);
        let direct = self.site.as_ref();
        let Some(direct) = direct.filter(|_| !matches!(place, Place::Helper(_))) else {
            let question = question(place.rows());
            let answered = move |answer: Result<Value, Error>| each(answer.and_then(read));
            return self.helpers.browse.ask(question, PAGE, answered).into();
        };
        let slot = Arc::new(Slot::default());
        let (of, helper) = (Arc::clone(&slot), Arc::clone(&self.helpers.browse));
        let instead = move |rows: usize, mut each: finder::Each| {
            of.hand_over(|| {
                helper.ask(question(rows), PAGE, move |answer| {
                    each(no_better(answer).and_then(read));
                })
            });
        };
        let (each, instead) = (Box::new(each), Box::new(instead));
        let finder = &direct.finder;
        match (filter, &place) {
            (SearchFilter::All, _) => finder.everything(query, &slot.cancel, each, instead),
            (filter, place) => {
                finder.kind(query, filter, place.token(), &slot.cancel, each, instead);
            }
        }
        slot.into()
    }

    /// Shows as playlists and episodes as songs. The answer comes in two parts, the shows first.
    fn podcasts(
        &self,
        query: &str,
        each: impl FnMut(Result<Part<SearchResults>, Error>) + Send + 'static,
    ) -> Ticket {
        let words = query.to_owned();
        self.ask(
            named("podcasts", query),
            |answer| read(answer).map(|found: wire::Search| found.into()),
            move |site, cancel, give| podcasts::search(site, &words, cancel, give),
            each,
        )
    }

    /// An album. For who is signed in it comes in two parts. The first has all but the new
    /// releases under it, which the site chooses for them and the helper asks for.
    pub fn album(
        &self,
        id: &str,
        each: impl FnMut(Result<Part<Album>, Error>) + Send + 'static,
    ) -> Ticket {
        let cookies = self.signed();
        let is_signed = !cookies.is_null();
        let joined = Arc::new(Mutex::new(Joined {
            each,
            album: None,
            releases: (!is_signed).then(Arc::default),
        }));
        let (name, of) = (id.to_owned(), Arc::clone(&joined));
        let album = self.ask(
            named("album", id),
            |answer| read(answer).map(wire::Album::into),
            move |site, cancel, give| pages::album(site, &name, cancel).map(give),
            move |album| of.lock().album(album),
        );
        if !is_signed {
            return album;
        }
        let question = json!({"op": "releases", "name": id, "cookies": cookies});
        album.and(self.helpers.browse.ask(question, RELEASES, move |answer| {
            let found = answer.and_then(read::<wire::Releases>);
            joined
                .lock()
                .releases(found.map_or_else(|_| Arc::default(), Into::into));
        }))
    }

    /// A playlist of the catalogue: its first hundred songs, or with `after` from
    /// [`Part::next`] all the others. A podcast gives some twenty episodes each time.
    pub fn playlist(
        &self,
        id: &str,
        after: Option<&str>,
        done: impl FnOnce(Result<Part<Playlist>, Error>) + Send + 'static,
    ) -> Ticket {
        let place = Place::of(after);
        let is_show = id.starts_with(CollectionId::SHOW);
        let op = if is_show { "show" } else { "playlist" };
        let cookies = self.signed();
        let is_signed = !(cookies.is_null() || is_show);
        let question = json!({"op": op, "name": id, "after": place.rows(), "cookies": cookies});
        let name = id.to_owned();
        self.ask(
            question,
            |answer| read(answer).map(wire::Playlist::into),
            move |site, cancel, give| {
                if matches!(place, Place::Helper(_)) {
                    return Err(Trouble::Shape);
                }
                let page = if is_show {
                    podcasts::show
                } else {
                    pages::playlist
                };
                let found = page(site, &name, place.token(), cancel);
                // Here nobody says who asks. It may be one of their own that others do not see.
                let found = found.map_err(|trouble| match trouble {
                    Trouble::Unavailable if is_signed => Trouble::Shape,
                    other => other,
                });
                found.map(give)
            },
            only(done),
        )
    }

    /// An artist's page. It may come in two parts, of which the first has fewer songs.
    pub fn artist(
        &self,
        id: &str,
        each: impl FnMut(Result<Part<Artist>, Error>) + Send + 'static,
    ) -> Ticket {
        let name = id.to_owned();
        self.ask(
            named("artist", id),
            |answer| read(answer).map(|artist: wire::Artist| Part::whole(artist.into())),
            move |site, cancel, give| pages::artist(site, &name, cancel, give),
            each,
        )
    }

    /// A page of what there is to discover: what is new for the person who is signed in, or for
    /// anybody, and the rest for everybody. The charts come in two parts, of which the first has no
    /// songs.
    pub fn explore(
        &self,
        what: Explore,
        each: impl FnMut(Result<Part<Explored>, Error>) + Send + 'static,
    ) -> Ticket {
        if self.is_signed()
            && let Some((page, _)) = explore::new(&what)
        {
            let read: Read<Part<Explored>> = match what {
                Explore::Albums => |answer| explore::theirs(&Explore::Albums, &answer),
                Explore::Videos => |answer| explore::theirs(&Explore::Videos, &answer),
                _ => |answer| explore::theirs(&Explore::Front, &answer),
            };
            return self.ask_for_them(
                named("explore_page", page),
                read,
                move |site, cancel| {
                    let mut found = Err(Trouble::Shape);
                    explore::page(site, &what, cancel, &mut |page| found = Ok(page))?;
                    found
                },
                each,
            );
        }
        let (op, name) = match &what {
            Explore::Front => ("front", ""),
            Explore::Charts(country) => ("charts", &**country),
            Explore::Albums => ("new_albums", ""),
            Explore::Videos => ("new_videos", ""),
            Explore::Mood(id) => ("mood", &**id),
        };
        self.ask(
            named(op, name),
            |answer| read(answer).map(|page: wire::Explored| Part::whole(page.into())),
            move |site, cancel, give| explore::page(site, &what, cancel, give),
            each,
        )
    }

    /// A song by its id.
    pub fn song(
        &self,
        video: &str,
        done: impl FnOnce(Result<Arc<Track>, Error>) + Send + 'static,
    ) -> Ticket {
        let name = video.to_owned();
        self.ask(
            named("song", video),
            |answer| read(answer).map(|track: wire::Track| Arc::new(track.into())),
            move |site, cancel, give| pages::song(site, &name, cancel).map(give),
            only(done),
        )
    }

    /// Songs like this one, without it, and with the taste of the person who is signed in.
    pub fn radio(
        &self,
        video: &str,
        done: impl FnOnce(Result<Vec<Arc<Track>>, Error>) + Send + 'static,
    ) -> Ticket {
        let name = video.to_owned();
        self.ask_for_them(
            named("radio", video),
            |answer| read(answer).map(|tracks: wire::Rows<wire::Track>| wire::songs(tracks.0)),
            move |site, cancel| pages::radio(site, &name, cancel),
            done,
        )
    }

    /// Puts a song into what the person who is signed in has listened to at the site. Nobody waits
    /// for that, so it is not said how it went. `None` if nobody is signed in.
    pub fn heard(&self, video: &str) -> Option<Ticket> {
        let cookies = self.signed();
        let question = json!({"op": "heard", "name": video, "cookies": cookies});
        let ask = || self.helpers.browse.ask(question, PAGE, |_| {}).into();
        (!cookies.is_null()).then(ask)
    }

    /// Likes songs in the account of the person who is signed in, or takes that back. `None` if
    /// nobody is.
    pub fn rate(
        &self,
        videos: &[&str],
        liked: bool,
        done: impl FnOnce(Result<(), Error>) + Send + 'static,
    ) -> Option<Ticket> {
        let cookies = self.signed();
        let question = json!({"op": "rate", "names": videos, "liked": liked, "cookies": cookies});
        let done = |answer: Result<Value, Error>| done(answer.map(|_| ()));
        let ask = || self.helpers.browse.ask(question, PAGE, done).into();
        (!cookies.is_null()).then(ask)
    }

    /// Videos that some words find, some 20. The site alone is asked, because the helper does not
    /// say which is the one that was made for a song.
    pub fn videos(
        &self,
        words: &str,
        done: impl FnOnce(Result<Vec<Video>, Error>) + Send + 'static,
    ) -> Ticket {
        let slot = Arc::new(Slot::default());
        let Some(direct) = &self.site else {
            done(Err(Error::Unavailable));
            return slot.into();
        };
        let (site, of, words) = (
            Arc::clone(&direct.site),
            Arc::clone(&slot),
            words.to_owned(),
        );
        direct.hand().start(move || {
            let found = pages::videos(&site, &words, &of.cancel);
            if !of.cancel.is_cancelled() {
                let old = || Error::Old("Sung".to_owned());
                done(found.map_err(|trouble| trouble.settled().unwrap_or_else(old)));
            }
        });
        slot.into()
    }

    /// Where the pictures of a video are, at most `tall` lines of them. `None` when it has none
    /// that can simply be fetched. Only the site is asked: a song is worth starting another program
    /// for, and what one looks at beside it is not.
    pub fn pictures(
        &self,
        video: &str,
        tall: u32,
        done: impl FnOnce(Result<Option<Pictures>, Error>) + Send + 'static,
    ) -> Finding {
        self.sounds.pictures(video, tall, done)
    }

    /// The words of a song, with times when the catalogue has them. `None` when it has no words.
    pub fn lyrics(
        &self,
        video: &str,
        done: impl FnOnce(Result<Option<Vec<LyricLine>>, Error>) + Send + 'static,
    ) -> Ticket {
        let name = video.to_owned();
        self.ask(
            named("lyrics", video),
            |answer| read(answer).map(|lines: Option<Vec<wire::Line>>| lines.map(wire::all)),
            move |site, cancel, give| pages::lyrics(site, &name, cancel).map(give),
            only(done),
        )
    }

    /// Makes ready for [`Self::resolve`], which is worth it when somebody looks at songs: if the
    /// site refused the last one, `yt-dlp` then answers about a second sooner. Costs nothing
    /// while it is ready.
    pub fn expect_songs(&self) {
        self.sounds.expect(&self.signed());
    }

    /// Makes ready for a search, because the field for its words is on screen: opening a connection
    /// takes longer than the answer to the first letter.
    pub fn expect_search(&self) {
        if let Some(direct) = &self.site {
            direct.finder.expect(0);
        }
    }

    /// Uses the cookies in a file of Netscape's format for songs that are not found without, or
    /// none any more. The time says whether it is still the same file. It is only read.
    pub fn use_cookies(&self, file: Option<(PathBuf, SystemTime)>) {
        // The question is a text, and a name that is none cannot be said in it.
        *self.cookies.lock() = file.filter(|(file, _)| file.to_str().is_some());
    }

    /// Uses the libraries in this directory from the next question on, if they are newer than the
    /// installed ones.
    pub fn renewed(&self, libraries: &Path) {
        self.helpers.browse.renewed(libraries.to_owned());
        self.helpers.stream.renewed(libraries.to_owned());
    }

    /// Where the sound of a song is.
    pub fn resolve(
        &self,
        video: &str,
        want: Want,
        done: impl FnOnce(Result<Sound, Error>) + Send + 'static,
    ) -> Finding {
        self.sounds.find(video, want, self.signed(), done)
    }

    /// Whether somebody is signed in, as far as is known here.
    pub fn is_signed(&self) -> bool {
        self.cookies.lock().is_some()
    }

    /// The cookies as the helpers are told of them: their file and its time, or null.
    fn signed(&self) -> Value {
        let cookies = self.cookies.lock();
        let cookies = cookies.as_ref().map(|(file, at)| {
            let at = at.duration_since(SystemTime::UNIX_EPOCH);
            json!([file, at.unwrap_or_default().as_nanos().to_string()])
        });
        json!(cookies)
    }

    /// What the person who is signed in keeps at the site: with [`View::Liked`] the songs they
    /// like, the newest first, which go on like [`Self::playlist`], and with [`View::Playlists`]
    /// their playlists. It is only read.
    pub fn mine(
        &self,
        view: View,
        after: Option<&str>,
        done: impl FnOnce(Result<Part<SearchResults>, Error>) + Send + 'static,
    ) -> Ticket {
        let cookies = self.signed();
        let name = match view {
            View::Liked => "liked",
            View::Playlists => "playlists",
            _ => {
                done(Err(Error::Unavailable));
                return Arc::new(Slot::default()).into();
            }
        };
        if cookies.is_null() {
            done(Err(Error::SignIn));
            return Arc::new(Slot::default()).into();
        }
        let after = Place::of(after).rows();
        let question = json!({"op": "mine", "name": name, "after": after, "cookies": cookies});
        let answered = move |answer: Result<Value, Error>| {
            done(answer.and_then(|answer| read(answer).map(|found: wire::Search| found.into())));
        };
        self.helpers.browse.ask(question, PAGE, answered).into()
    }
}

fn named(op: &str, name: &str) -> Value {
    json!({"op": op, "name": name})
}

fn read<T: serde::de::DeserializeOwned>(answer: Value) -> Result<T, Error> {
    serde_json::from_value(answer).map_err(|error| Error::Other(error.to_string()))
}

/// An album and what is new for the person who opens it, which are asked for at the same time.
struct Joined<F> {
    each: F,
    /// The album, while it waits for the releases.
    album: Option<Album>,
    /// What came for this person, which is empty if there is nothing for them alone.
    releases: Option<Arc<[Collection]>>,
}

impl<F: FnMut(Result<Part<Album>, Error>)> Joined<F> {
    fn album(&mut self, album: Result<Album, Error>) {
        let album = match album {
            Ok(album) => album,
            Err(error) => return (self.each)(Err(error)),
        };
        if let Some(releases) = self.releases.take() {
            return self.whole(album, releases);
        }
        // Those for anybody would be replaced a moment later.
        let mut first = album.clone();
        Arc::make_mut(&mut first.extra).releases = Arc::default();
        self.album = Some(album);
        (self.each)(Ok(Part {
            what: first,
            next: None,
            is_last: false,
        }));
    }

    fn releases(&mut self, releases: Arc<[Collection]>) {
        match self.album.take() {
            Some(album) => self.whole(album, releases),
            None => self.releases = Some(releases),
        }
    }

    fn whole(&mut self, mut album: Album, releases: Arc<[Collection]>) {
        if !releases.is_empty() {
            Arc::make_mut(&mut album.extra).releases = releases;
        }
        (self.each)(Ok(Part::whole(album)));
    }
}

/// For an answer that comes in one piece.
fn only<T>(done: impl FnOnce(Result<T, Error>)) -> impl FnMut(Result<T, Error>) {
    let mut done = Some(done);
    move |answer| {
        if let Some(done) = done.take() {
            done(answer);
        }
    }
}

/// What the helper says after the site was not understood here. If there is no helper on this
/// computer, it is a newer Sung that would help.
fn no_better(answer: Result<Value, Error>) -> Result<Value, Error> {
    answer.map_err(|error| match error {
        Error::Missing(_) => Error::Old("Sung".to_owned()),
        other => other,
    })
}

/// Where a list goes on, as [`Part::next`] says it.
#[derive(Debug)]
enum Place {
    Beginning,
    /// After so many rows, for the helper, which counts them.
    Helper(usize),
    /// The same, and what the site said to say.
    Site(usize, String),
}

impl Place {
    fn of(next: Option<&str>) -> Self {
        let Some(next) = next else {
            return Self::Beginning;
        };
        match next.split_once(':') {
            Some((rows, token)) => Self::Site(rows.parse().unwrap_or(0), token.to_owned()),
            None => Self::Helper(next.parse().unwrap_or(0)),
        }
    }

    fn rows(&self) -> usize {
        match self {
            Self::Beginning => 0,
            Self::Helper(rows) | Self::Site(rows, _) => *rows,
        }
    }

    fn token(&self) -> Option<(usize, &str)> {
        match self {
            Self::Site(rows, token) => Some((*rows, token)),
            Self::Beginning | Self::Helper(_) => None,
        }
    }
}
