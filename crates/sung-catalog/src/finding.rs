//! Looking for a song's sound: at the site, and with the helper if that does not lead to it.

use std::fmt;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use parking_lot::Mutex;
use serde_json::{Value, json};
use sung_net::Cancel;

use crate::helper::{Helper, Ticket};
use crate::player::{Miss, Site};
use crate::threads::Threads;
use crate::{Error, PAGE, Pictures, RESOLVE, Sound, Want, named, read, wire};

/// Stands for a song that is looked for. Dropping it withdraws the question: its closure is dropped
/// without being called, unless it is running at that moment.
#[must_use = "dropping this withdraws the question"]
pub struct Finding {
    cancel: Cancel,
    asked: Asked,
}

/// What the helper was asked for one song. Looked at together with [`Finding::cancel`], so that
/// nothing is asked for a question that was withdrawn.
type Asked = Arc<Mutex<Vec<Ticket>>>;

impl fmt::Debug for Finding {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Finding").finish_non_exhaustive()
    }
}

impl Drop for Finding {
    fn drop(&mut self) {
        self.cancel.cancel();
        self.asked.lock().clear();
    }
}

/// Finds the sound of songs.
///
/// The site is asked on a thread for each song. A question that is withdrawn ends within a tenth of
/// a second, and [`Site`] lets two at a time do something, so there are few. Dropping this withdraws
/// all of them and waits.
pub(crate) struct Sounds {
    site: Option<Arc<Site>>,
    /// The site did not lead to the last song, so the helper is likely to be needed for the next.
    missed: Arc<AtomicBool>,
    threads: Threads,
    /// The wish that the helper gets ready, which would be withdrawn with this.
    preparing: Mutex<Option<Ticket>>,
    helpers: Arc<Helpers>,
}

/// The programs.
#[derive(Debug)]
pub(crate) struct Helpers {
    pub(crate) browse: Arc<Helper>,
    pub(crate) stream: Helper,
}

impl fmt::Debug for Sounds {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Sounds").finish_non_exhaustive()
    }
}

impl Sounds {
    pub(crate) fn new(site: Option<Site>, helpers: Arc<Helpers>) -> Self {
        Self {
            // Without a site it is the helper that finds everything.
            missed: Arc::new(AtomicBool::new(site.is_none())),
            site: site.map(Arc::new),
            threads: Threads::default(),
            preparing: Mutex::default(),
            helpers,
        }
    }

    /// Starts the helper if it is likely to be needed for the next song. For somebody who is signed
    /// in it is, and gets everything ready.
    pub(crate) fn expect(&self, cookies: &Value) {
        if !cookies.is_null() {
            let question = json!({"op": "prepare", "cookies": cookies});
            // If it did not work, the first song takes longer.
            let ticket = self.helpers.stream.ask(question, RESOLVE, |_| {});
            *self.preparing.lock() = Some(ticket);
        } else if self.missed.load(Ordering::Relaxed) {
            self.helpers.stream.warm();
        }
    }

    pub(crate) fn find(
        &self,
        video: &str,
        want: Want,
        cookies: Value,
        done: impl FnOnce(Result<Sound, Error>) + Send + 'static,
    ) -> Finding {
        let finding = Finding {
            cancel: Cancel::new(),
            asked: Asked::default(),
        };
        let question = Question {
            helpers: Arc::clone(&self.helpers),
            video: video.to_owned(),
            want,
            cookies,
            cancel: finding.cancel.clone(),
            asked: Arc::clone(&finding.asked),
        };
        if question.with_account() || question.with_song() {
            // Only there the site hears who asks. It is needed for the next song as well.
            self.missed.store(true, Ordering::Relaxed);
            question.ask_helper(true, done);
            return finding;
        }
        let Some(site) = self.site.clone() else {
            question.ask_helper(true, done);
            return finding;
        };
        if want.anew {
            // What the site said last was no good, so this time somebody else asks it.
            site.begin_anew();
            question.ask_helper(true, done);
            return finding;
        }
        let missed = Arc::clone(&self.missed);
        // In a place both can reach, because a thread that does not start takes its work with it.
        let both = Arc::new(Mutex::new(Some((question, done))));
        let theirs = Arc::clone(&both);
        // Those that ended are cleared away.
        self.threads.running();
        let started = self.threads.start("site", finding.cancel.clone(), move || {
            let Some((question, done)) = theirs.lock().take() else {
                return;
            };
            let answer = site.find(&question.video, question.want, &question.cancel);
            if question.cancel.is_cancelled() {
                return;
            }
            missed.store(answer.is_err(), Ordering::Relaxed);
            match answer {
                Ok(sound) => done(Ok(sound)),
                Err(Miss::Withdrawn) => {}
                Err(Miss::Offline) => done(Err(Error::Offline)),
                // It asks the site the same way first, unless that was just refused.
                Err(miss) => question.ask_helper(miss == Miss::Strange, done),
            }
        });
        if started.is_err()
            && let Some((question, done)) = both.lock().take()
        {
            question.ask_helper(true, done);
        }
        finding
    }

    /// Asks where the pictures of a video are.
    pub(crate) fn pictures(
        &self,
        video: &str,
        tall: u32,
        done: impl FnOnce(Result<Option<Pictures>, Error>) + Send + 'static,
    ) -> Finding {
        let finding = Finding {
            cancel: Cancel::new(),
            asked: Asked::default(),
        };
        let Some(site) = self.site.clone() else {
            done(Ok(None));
            return finding;
        };
        let (cancel, video) = (finding.cancel.clone(), video.to_owned());
        self.threads.running();
        // Without a thread for it nobody hears of it, and the cover stays.
        let _ = self
            .threads
            .start("video", finding.cancel.clone(), move || {
                let answer = site.pictures(&video, tall, &cancel);
                if !cancel.is_cancelled() {
                    match answer {
                        Err(Miss::Withdrawn) => {}
                        Err(Miss::Offline) => done(Err(Error::Offline)),
                        Err(Miss::Refused | Miss::Strange) => done(Ok(None)),
                        Ok(pictures) => done(Ok(pictures)),
                    }
                }
            });
        finding
    }
}

/// One song to be found.
struct Question {
    helpers: Arc<Helpers>,
    video: String,
    want: Want,
    cookies: Value,
    cancel: Cancel,
    asked: Asked,
}

impl Question {
    /// Whether to ask as the person who is signed in, who may get better sound for it. Not if that
    /// just led to an address that is no good, and not where less data is wanted.
    fn with_account(&self) -> bool {
        !(self.cookies.is_null() || self.want.saver || self.want.anew)
    }

    /// Whether to ask for the song that a music video is of.
    fn with_song(&self) -> bool {
        self.want.song && !(self.cookies.is_null() || self.want.anew)
    }

    /// Has `yt-dlp` find the song. `quick` lets it try the way first that asks for no JavaScript.
    ///
    /// It does not say how loud a song is. That is asked for beside it, which takes less time, and
    /// goes into the answer if it is there by then.
    fn ask_helper(self, quick: bool, done: impl FnOnce(Result<Sound, Error>) + Send + 'static) {
        let (account, song) = (self.with_account(), self.with_song());
        let Want {
            saver,
            second,
            anew,
            loudness,
            song: _,
        } = self.want;
        let question = json!({
            "op": "resolve", "name": self.video, "saver": saver, "second": second, "anew": anew,
            "cookies": self.cookies, "quick": quick, "account": account,
            "song": song,
        });
        let said = Arc::new(Mutex::new(None));
        let heard = Arc::clone(&said);
        // Held, so that whoever withdraws the question comes before or after all of it.
        let mut asked = self.asked.lock();
        if self.cancel.is_cancelled() {
            return;
        }
        if loudness {
            let question = named("loudness", &self.video);
            asked.push(self.helpers.browse.ask(question, PAGE, move |answer| {
                *said.lock() = answer.and_then(read).ok().flatten();
            }));
        }
        asked.push(self.helpers.stream.ask(question, RESOLVE, move |answer| {
            done(answer.and_then(read).map(|sound: wire::Sound| {
                let mut sound = Sound::from(sound);
                if sound.song.is_none() {
                    // What was heard is about the video.
                    sound.loudness = sound.loudness.or(*heard.lock());
                }
                sound.loudness = sound.loudness.filter(|loudness| loudness.is_finite());
                sound
            }));
        }));
    }
}
