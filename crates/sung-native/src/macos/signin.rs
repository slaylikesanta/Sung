//! A window with the page where one signs in to YouTube.
//!
//! The page is Google's own, so what is typed there goes to Google and is not seen here. It runs in
//! a store of its own that is gone with the window. What is left is the visit it began, as the
//! cookies of YouTube.

use std::cell::RefCell;
use std::ptr::NonNull;

use block2::RcBlock;
use objc2::rc::Retained;
use objc2::runtime::{NSObjectProtocol, ProtocolObject};
use objc2::{DefinedClass, MainThreadMarker, MainThreadOnly, define_class, msg_send};
use objc2_app_kit::{NSBackingStoreType, NSWindow, NSWindowDelegate, NSWindowStyleMask};
use objc2_foundation::{
    NSArray, NSHTTPCookie, NSNotification, NSObject, NSPoint, NSRect, NSSize, NSString, NSURL,
    NSURLRequest,
};
use objc2_web_kit::{
    WKNavigation, WKNavigationDelegate, WKWebView, WKWebViewConfiguration, WKWebsiteDataStore,
};

/// Signs in to YouTube and goes on to its music.
const PAGE: &str = "https://accounts.google.com/ServiceLogin?service=youtube&continue=\
    https%3A%2F%2Fwww.youtube.com%2Fsignin%3Faction_handle_signin%3Dtrue%26app%3Ddesktop%26next%3D\
    https%253A%252F%252Fmusic.youtube.com%252F";
/// Whose cookies are taken. Those of the whole Google account stay behind.
const SITE: &str = "youtube.com";
/// Only somebody who is signed in has these.
const SIGNED: [&str; 2] = ["LOGIN_INFO", "__Secure-3PAPISID"];
const SIZE: NSSize = NSSize::new(480.0, 700.0);

type Done = Box<dyn FnOnce(String)>;

thread_local! {
    /// The window, while it is open.
    static OPEN: RefCell<Option<Held>> = const { RefCell::new(None) };
}

struct Held {
    window: Retained<NSWindow>,
    /// Both only know it weakly.
    _watcher: Retained<Watcher>,
}

struct Waiting {
    done: RefCell<Option<Done>>,
}

define_class!(
    // SAFETY: `NSObject` has no conditions for what is derived from it, and this has no `Drop`.
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "SungSignIn"]
    #[ivars = Waiting]
    struct Watcher;

    // SAFETY: it has no conditions.
    unsafe impl NSObjectProtocol for Watcher {}

    // SAFETY: the types are those of the protocol.
    unsafe impl NSWindowDelegate for Watcher {
        #[unsafe(method(windowWillClose:))]
        fn will_close(&self, _: &NSNotification) {
            // Not now, as this belongs to what would be freed.
            super::queue::main(|| drop(OPEN.take()));
        }
    }

    // SAFETY: the types are those of the protocol.
    unsafe impl WKNavigationDelegate for Watcher {
        /// The title says whose page it is, as the address does in a browser.
        #[unsafe(method(webView:didCommitNavigation:))]
        fn did_commit(&self, view: &WKWebView, _: Option<&WKNavigation>) {
            let host = host_of(view).unwrap_or_default();
            OPEN.with_borrow(|open| {
                if let Some(open) = open {
                    let title = NSString::from_str(&format!("Sign in: {host}"));
                    open.window.setTitle(&title);
                }
            });
        }

        #[unsafe(method(webView:didFinishNavigation:))]
        fn did_finish(&self, view: &WKWebView, _: Option<&WKNavigation>) {
            if host_of(view).is_some_and(|host| is_of(&host)) {
                self.look(view);
            }
        }
    }
);

impl Watcher {
    fn new(done: Done, first: MainThreadMarker) -> Retained<Self> {
        let this = Self::alloc(first).set_ivars(Waiting {
            done: RefCell::new(Some(done)),
        });
        #[expect(unsafe_code, reason = "how an object of the system is made")]
        // SAFETY: `init` of `NSObject` has this signature.
        unsafe {
            msg_send![super(this), init]
        }
    }

    /// Ends it if somebody is signed in by now.
    fn look(&self, view: &WKWebView) {
        let this = objc2::Message::retain(self);
        let then = RcBlock::new(move |all: NonNull<NSArray<NSHTTPCookie>>| {
            #[expect(unsafe_code, reason = "a pointer from the system")]
            // SAFETY: the system hands over a list that lives as long as this call.
            let all = unsafe { all.as_ref() };
            let Some(text) = text(all.iter().map(|cookie| Cookie::of(&cookie))) else {
                return;
            };
            if let Some(done) = this.ivars().done.take() {
                done(text);
                super::queue::main(|| {
                    if let Some(open) = OPEN.take() {
                        open.window.close();
                    }
                });
            }
        });
        #[expect(unsafe_code, reason = "calls of the system")]
        // SAFETY: this is the main thread, which these belong to.
        unsafe {
            let store = view.configuration().websiteDataStore().httpCookieStore();
            store.getAllCookies(&then);
        }
    }
}

fn host_of(view: &WKWebView) -> Option<String> {
    #[expect(unsafe_code, reason = "a call of the system without pointers")]
    // SAFETY: it has no conditions.
    let address = unsafe { view.URL() };
    Some(address?.host()?.to_string())
}

/// Opens it, or brings it to the front. `done` gets the cookies in the format of Netscape once
/// somebody has signed in, and is dropped if the window is closed before. Does nothing on another
/// thread than the first.
pub fn open(done: impl FnOnce(String) + 'static) {
    let Some(first) = MainThreadMarker::new() else {
        return;
    };
    let is_open = OPEN.with_borrow(|open| {
        if let Some(open) = open {
            open.window.makeKeyAndOrderFront(None);
        }
        open.is_some()
    });
    if is_open {
        return;
    }
    let Some(address) = NSURL::URLWithString(&NSString::from_str(PAGE)) else {
        return;
    };
    let watcher = Watcher::new(Box::new(done), first);
    let frame = NSRect::new(NSPoint::new(0.0, 0.0), SIZE);
    let style =
        NSWindowStyleMask::Titled | NSWindowStyleMask::Closable | NSWindowStyleMask::Resizable;
    #[expect(unsafe_code, reason = "how a window and its page are made")]
    // SAFETY: this is the main thread. The window is kept by `OPEN` and not freed by closing it, and
    // the watcher lives as long as both that know it.
    let window = unsafe {
        let about = WKWebViewConfiguration::new(first);
        about.setWebsiteDataStore(&WKWebsiteDataStore::nonPersistentDataStore(first));
        let view = WKWebView::initWithFrame_configuration(WKWebView::alloc(first), frame, &about);
        view.setNavigationDelegate(Some(ProtocolObject::from_ref(&*watcher)));
        let window = NSWindow::initWithContentRect_styleMask_backing_defer(
            NSWindow::alloc(first),
            frame,
            style,
            NSBackingStoreType::Buffered,
            false,
        );
        window.setReleasedWhenClosed(false);
        window.setContentView(Some(&view));
        view.loadRequest(&NSURLRequest::requestWithURL(&address));
        window
    };
    window.setTitle(&NSString::from_str("Sign in"));
    window.setDelegate(Some(ProtocolObject::from_ref(&*watcher)));
    window.center();
    window.makeKeyAndOrderFront(None);
    OPEN.set(Some(Held {
        window,
        _watcher: watcher,
    }));
}

/// What a line of the file says.
struct Cookie {
    site: String,
    path: String,
    secure: bool,
    hidden: bool,
    /// In seconds since 1970, and 0 for one that ends with the visit.
    until: f64,
    name: String,
    value: String,
}

impl Cookie {
    fn of(cookie: &NSHTTPCookie) -> Self {
        Self {
            site: cookie.domain().to_string(),
            path: cookie.path().to_string(),
            secure: cookie.isSecure(),
            hidden: cookie.isHTTPOnly(),
            until: cookie
                .expiresDate()
                .map_or(0.0, |date| date.timeIntervalSince1970()),
            name: cookie.name().to_string(),
            value: cookie.value().to_string(),
        }
    }
}

/// Whether it is the site itself or a part of it.
fn is_of(host: &str) -> bool {
    let before = host.strip_suffix(SITE);
    before.is_some_and(|before| before.is_empty() || before.ends_with('.'))
}

/// The cookies of the site as a file, once somebody is signed in.
fn text(all: impl Iterator<Item = Cookie>) -> Option<String> {
    let ours: Vec<_> = all.filter(|cookie| is_of(&cookie.site)).collect();
    let is_there = |name: &&str| ours.iter().any(|cookie| cookie.name == **name);
    if !SIGNED.iter().all(is_there) {
        return None;
    }
    let mut text = String::from("# Netscape HTTP Cookie File\n");
    for cookie in ours {
        let choice = |is: bool| if is { "TRUE" } else { "FALSE" };
        let parts = [
            &*cookie.site,
            choice(cookie.site.starts_with('.')),
            &cookie.path,
            choice(cookie.secure),
            &format!("{:.0}", cookie.until.max(0.0)),
            &cookie.name,
            &cookie.value,
        ];
        // One of these would end the line or the part.
        let is_odd = |part: &&str| part.contains(['\t', '\r', '\n']);
        if parts.iter().any(is_odd) || cookie.value.is_empty() {
            continue;
        }
        if cookie.hidden {
            text.push_str("#HttpOnly_");
        }
        text.push_str(&parts.join("\t"));
        text.push('\n');
    }
    Some(text)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn one(site: &str, name: &str, value: &str) -> Cookie {
        Cookie {
            site: site.to_owned(),
            path: "/".to_owned(),
            secure: true,
            hidden: name == "LOGIN_INFO",
            until: 1_900_000_000.4,
            name: name.to_owned(),
            value: value.to_owned(),
        }
    }

    #[test]
    fn a_visit_is_taken_once_it_is_signed_in_and_only_from_youtube() {
        let before = [one(".youtube.com", "YSC", "a")];
        assert_eq!(text(before.into_iter()), None);
        // Being signed in to Google alone is not enough.
        let others = [
            one(".google.com", "LOGIN_INFO", "a"),
            one(".google.com", SIGNED[1], "a"),
        ];
        assert_eq!(text(others.into_iter()), None);
        let mut brief = one("music.youtube.com", "A", "f");
        (brief.until, brief.secure) = (0.0, false);
        let all = [
            one(".youtube.com", "LOGIN_INFO", "b"),
            one(".youtube.com", SIGNED[1], "c"),
            one(".google.com", "SID", "d"),
            one(".notyoutube.com", "SID", "e"),
            one(".youtube.com", "ODD", "x\ty"),
            brief,
        ];
        let wanted = "# Netscape HTTP Cookie File\n\
            #HttpOnly_.youtube.com\tTRUE\t/\tTRUE\t1900000000\tLOGIN_INFO\tb\n\
            .youtube.com\tTRUE\t/\tTRUE\t1900000000\t__Secure-3PAPISID\tc\n\
            music.youtube.com\tFALSE\t/\tFALSE\t0\tA\tf\n";
        assert_eq!(text(all.into_iter()).as_deref(), Some(wanted));
    }
}
