//! What the engine does with the account at YouTube.

use std::sync::Arc;

use sung_model::{Edit, NoticeKind, PageRequest, Source, Track, View};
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

    /// Says so if songs that somebody likes no more stay among the liked ones, because they are
    /// liked in the account as well.
    pub(super) fn say_what_stays(&mut self, edit: &Edit) {
        let songs: &[Arc<Track>] = match edit {
            Edit::Like(song, false) => std::slice::from_ref(song),
            Edit::LikeAll(songs, false) => songs,
            _ => return,
        };
        let mut stay = songs.iter().filter(|song| self.account.likes(&song.id));
        let Some(first) = stay.next() else {
            return;
        };
        let text = match stay.count() {
            0 => format!("“{}” is liked on YouTube. Remove it there", first.title),
            others => format!(
                "{} are liked on YouTube. Remove them there",
                counted(others + 1)
            ),
        };
        self.notices.say(NoticeKind::Problem, text);
    }
}
