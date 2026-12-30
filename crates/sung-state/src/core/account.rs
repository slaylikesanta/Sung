//! What the engine does with the account at YouTube.

use std::sync::Arc;

use sung_model::{Edit, NoticeKind, PageRequest, Problem, Source, Track, View};
use sung_store::SavedHome;

use super::{Core, counted};
use crate::account::{Account, Then, VIEWS};
use crate::pages::Answer;

fn request(view: View) -> PageRequest {
    let source = Source::YouTube;
    PageRequest::Browse { source, view }
}

impl Core {
    /// Asks what is in the account, if there is one and it was not looked at lately.
    pub(super) fn look_at_account(&mut self) {
        if self.cookies.since().is_none() {
            return;
        }
        for view in VIEWS {
            if self.account.is_due(view) {
                let asked = self.pages.ask(&request(view), None);
                self.account.asks(view, asked);
            }
        }
    }

    /// There is another account now, or none. Nothing of the one before is to stay.
    pub(super) fn account_changed(&mut self) {
        self.account = Account::default();
        // Home was chosen for them. The next one is saved when it is there.
        self.store.save_home(&SavedHome::default());
        self.pages.account_changed(&self.store);
        self.show_library();
        self.look_at_account();
    }

    /// Takes an answer about the account. Gives back one that is not.
    pub(super) fn of_account(&mut self, number: u64, answer: Answer) -> Option<Answer> {
        let Some(view) = self.account.asked(number) else {
            return Some(answer);
        };
        match self.account.arrived(view, answer) {
            Then::Nothing => {}
            Then::Show => self.show_library(),
            Then::GoOn(next) => {
                self.show_library();
                let asked = self.pages.ask(&request(view), Some(next));
                self.account.asks(view, asked);
            }
            Then::SignIn => {
                let text = "YouTube wants you to sign in again, in Settings";
                self.notices.say(NoticeKind::Problem, text);
            }
        }
        None
    }

    /// Puts a song that was listened to into the history of the account, if that is wished.
    pub(super) fn heard_there(&mut self, track: &Track) {
        if track.source == Source::YouTube && self.view.settings.youtube_history {
            self.account.says(self.pages.heard(&track.remote));
        }
    }

    /// Shows the library as it is now, with what is in the account.
    pub(super) fn show_library(&mut self) {
        let library = self.account.with(&self.library);
        self.view.library = Arc::clone(&library);
        let songs = self.pages.songs();
        self.pages.library_changed(library, songs, &self.store);
    }

    /// Tells the account what somebody likes here, or likes no more.
    pub(super) fn like_in_account(&mut self, edit: &Edit) {
        match edit {
            Edit::Like(song, liked) => self.rate(std::slice::from_ref(song), *liked),
            Edit::LikeAll(songs, liked) => self.rate(songs, *liked),
            _ => {}
        }
    }

    /// The same of songs, of which the account hears only about those of YouTube. It is shown as if
    /// it was done already.
    pub(super) fn rate(&mut self, songs: &[Arc<Track>], liked: bool) {
        if self.cookies.since().is_none() {
            return;
        }
        let theirs = songs.iter().filter(|song| song.source == Source::YouTube);
        if self.account.rates(theirs, liked) {
            self.show_library();
            self.rate_next();
        }
    }

    fn rate_next(&mut self) {
        if let Some((songs, liked)) = self.account.next_rating() {
            let ticket = self.pages.rate(&songs, liked);
            self.account.rating(ticket);
        }
    }

    /// Takes what the account says to the likes it was told of last.
    pub(super) fn rated(&mut self, answer: Result<(), Problem>) {
        let Some((songs, liked)) = self.account.rated(answer.is_ok()) else {
            return;
        };
        if let Err(problem) = answer {
            self.show_library();
            let what = match &*songs {
                [song] => format!("“{}”", song.title),
                songs => counted(songs.len()),
            };
            let what = if liked {
                format!("{what} could not be liked on YouTube")
            } else {
                format!("{what} could not be removed from your likes on YouTube")
            };
            let text = match problem {
                Problem::SignIn => format!("{what}. Sign in again, in Settings"),
                _ => what,
            };
            self.notices.say(NoticeKind::Problem, text);
        }
        self.rate_next();
        self.look_at_account();
    }
}
