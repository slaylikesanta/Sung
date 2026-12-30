//! What the person keeps in their account at YouTube: the songs they like there and their
//! playlists. It stands in the library with what is kept here, and is only read; the one thing that
//! is told there is what was listened to, for who wants that. None of it is written
//! into the library on the disk, so it is gone with the account.

use std::collections::{HashSet, VecDeque};
use std::sync::Arc;
use std::time::{Duration, Instant};

use sung_catalog::Ticket;
use sung_model::{Collection, Library, PageBody, Problem, Track, TrackId, View};

use crate::pages::{Answer, Asked};

/// It is looked at again after this long, when somebody goes somewhere.
const AGE: Duration = Duration::from_mins(30);
/// The same when it could not be had.
const REST: Duration = Duration::from_mins(1);

/// So many songs are said to be listened to at the same time at most.
const SAYING: usize = 8;

type Songs = Arc<[Arc<Track>]>;

/// What is asked for. The likes first: there are more of them.
pub(crate) const VIEWS: [View; 2] = [View::Liked, View::Playlists];

/// One of the two, and how it is coming.
#[derive(Debug, Default)]
struct Part {
    /// The number of the question under way, and what withdraws it when dropped.
    asked: Option<(u64, Option<Asked>)>,
    /// When to ask again. `None` for at once.
    due: Option<Instant>,
}

#[derive(Debug, Default)]
pub(crate) struct Account {
    likes: Part,
    lists: Part,
    /// The songs that are liked there, the newest first, and the same to look one up.
    liked: Vec<Arc<Track>>,
    ids: HashSet<TrackId>,
    /// Those that came with the answers until now, while more follow.
    coming: Vec<Arc<Track>>,
    playlists: Arc<[Collection]>,
    /// The liked songs of the library, and those with the ones from there.
    joined: Option<(Songs, Songs)>,
    /// It was said that one has to sign in again.
    told: bool,
    /// The last songs that are said to be listened to, the newest last.
    saying: VecDeque<Ticket>,
}

/// What is to be done after an answer.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Then {
    Nothing,
    /// There is something else to show.
    Show,
    /// The same, and the songs go on there.
    GoOn(Arc<str>),
    /// The account is not open any more.
    SignIn,
}

impl Account {
    /// Keeps what stands for a question until it was surely answered.
    pub(crate) fn says(&mut self, ticket: Option<Ticket>) {
        self.saying.extend(ticket);
        if self.saying.len() > SAYING {
            self.saying.pop_front();
        }
    }

    fn part(&mut self, view: View) -> &mut Part {
        if view == View::Liked {
            &mut self.likes
        } else {
            &mut self.lists
        }
    }

    pub(crate) fn is_due(&mut self, view: View) -> bool {
        let part = self.part(view);
        part.asked.is_none() && part.due.is_none_or(|due| due <= Instant::now())
    }

    pub(crate) fn asks(&mut self, view: View, asked: (u64, Option<Asked>)) {
        self.part(view).asked = Some(asked);
    }

    /// Which of the two this is the answer to, if it is one.
    pub(crate) fn asked(&self, number: u64) -> Option<View> {
        let is_it = |part: &Part| matches!(part.asked, Some((asked, _)) if asked == number);
        if is_it(&self.likes) {
            Some(View::Liked)
        } else {
            is_it(&self.lists).then_some(View::Playlists)
        }
    }

    pub(crate) fn arrived(&mut self, view: View, answer: Answer) -> Then {
        let part = self.part(view);
        part.asked = None;
        let found = match answer {
            Ok(found) => found,
            Err(problem) => {
                part.due = Some(Instant::now() + REST);
                self.coming.clear();
                let is_news =
                    problem == Problem::SignIn && !std::mem::replace(&mut self.told, true);
                return if is_news { Then::SignIn } else { Then::Nothing };
            }
        };
        part.due = Some(Instant::now() + AGE);
        let PageBody::Search(results) = found.body else {
            return Then::Nothing;
        };
        if view != View::Liked {
            if self.playlists == results.playlists {
                return Then::Nothing;
            }
            self.playlists = results.playlists;
            return Then::Show;
        }
        self.coming.extend(results.tracks.iter().cloned());
        // What is there stays until all of the new is, unless this is more already.
        let is_more = found.next.is_none() || self.coming.len() > self.liked.len();
        if is_more && self.coming != self.liked {
            self.liked.clone_from(&self.coming);
            self.ids = self.liked.iter().map(|song| song.id.clone()).collect();
            self.joined = None;
        }
        if let Some(next) = found.next {
            return Then::GoOn(next);
        }
        self.coming.clear();
        Then::Show
    }

    /// Whether a song is liked there.
    pub(crate) fn likes(&self, id: &TrackId) -> bool {
        self.ids.contains(id)
    }

    /// The library with what is in the account: the songs behind those liked here, each once.
    pub(crate) fn with(&mut self, own: &Arc<Library>) -> Arc<Library> {
        if self.liked.is_empty() && self.playlists.is_empty() {
            return Arc::clone(own);
        }
        let joined = match &self.joined {
            Some((from, joined)) if Arc::ptr_eq(from, &own.liked) => Arc::clone(joined),
            _ => {
                let mut known = HashSet::new();
                let all = own.liked.iter().chain(&self.liked);
                let joined: Songs = all.filter(|song| known.insert(&song.id)).cloned().collect();
                self.joined = Some((Arc::clone(&own.liked), Arc::clone(&joined)));
                joined
            }
        };
        Arc::new(Library {
            liked: joined,
            online: Arc::clone(&self.playlists),
            ..(**own).clone()
        })
    }
}
