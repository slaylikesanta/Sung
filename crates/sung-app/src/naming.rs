//! The names of artists in a line of text, each of which leads to its page.

use std::ops::Range;
use std::sync::Arc;

use rune::{El, Link, LinkPaint, Tx};
use sung_model::{ArtistRef, CollectionId, CollectionKind};
use sung_theme::{Theme, metrics};

use crate::app::App;
use crate::nav::Page;

/// Where the artists stand in `words`, with what their pages are asked for by. One without a page
/// is left out.
fn places<'a>(
    words: &str,
    artists: &'a [ArtistRef],
) -> impl Iterator<Item = (Range<usize>, &'a Arc<str>)> {
    // A line may begin with what it is about: "Album \u{b7} Miles". An artist may be named Album.
    let mut from = words.find(" \u{b7} ").unwrap_or(0);
    let found = artists.iter().filter_map(move |artist| {
        let find = |from: usize| Some(from + words.get(from..)?.find(&*artist.name)?);
        // Or the artists are what it begins with: "Miles \u{b7} 2M plays".
        let start = if artist.name.is_empty() {
            return None;
        } else {
            find(from).or_else(|| find(0))?
        };
        let end = start + artist.name.len();
        from = end;
        Some((start..end, artist.id.as_ref()?))
    });
    found.collect::<Vec<_>>().into_iter()
}

/// The same `line`, which says `words`, with a link on every artist in it that has a page.
/// `by_keys` says whether the keyboard stops at each: in a list of many it does not, and the menu
/// of the song leads there. `first` is asked before one opens, and may take the press.
pub(crate) fn linked(
    t: &Theme,
    line: El,
    words: &str,
    artists: &[ArtistRef],
    by_keys: bool,
    first: impl Fn(&mut App, &mut Tx) -> bool + 'static,
) -> El {
    let mut places = places(words, artists).peekable();
    if places.peek().is_none() {
        return line;
    }
    let line = if by_keys { line } else { line.focusable(false) };
    let over = LinkPaint::new().color(t.on_surface).underline(t.on_surface);
    let line = places.fold(line, |line, (place, id)| {
        let link = Link::new(place, &**id)
            .hover(over)
            .focused(over.ring(t.on_surface, metrics::RING_OUTER));
        line.link(link)
    });
    line.link_menu(false)
        .on_link(move |app: &mut App, id, tx: &mut Tx| {
            if !first(app, tx) {
                app.open(Page::Collection(artist(id)), tx);
            }
        })
}

/// For a line on which a press means nothing else.
pub(crate) fn alone(_: &mut App, _: &mut Tx) -> bool {
    false
}

fn artist(id: &str) -> CollectionId {
    CollectionId {
        kind: CollectionKind::Artist,
        id: id.into(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_artist_is_found_where_they_are_named() {
        let artist = |name: &str, id: Option<&str>| ArtistRef {
            name: name.into(),
            id: id.map(Into::into),
        };
        let found = |words: &str, artists: &[ArtistRef]| -> Vec<(String, String)> {
            let places = places(words, artists);
            let said =
                |(place, id): (Range<usize>, &Arc<str>)| (words[place].to_owned(), id.to_string());
            places.map(said).collect()
        };
        let pair = |name: &str, id: &str| (name.to_owned(), id.to_owned());
        let two = [artist("Drake", Some("D")), artist("Che", Some("C"))];
        let both = [pair("Drake", "D"), pair("Che", "C")];
        assert_eq!(found("Drake, Che", &two), both);
        assert_eq!(found("Drake, Che \u{b7} 2M plays", &two), both);
        assert_eq!(found("Album \u{b7} Drake, Che \u{b7} 2024", &two), both);
        // One whose name is in that of another, one named as the kind, and one without a page.
        let odd = [artist("Cherry", None), artist("Che", Some("C"))];
        assert_eq!(found("Cherry, Che", &odd), [pair("Che", "C")]);
        let album = [artist("Album", Some("A"))];
        let words = "Album \u{b7} Album";
        let place = places(words, &album).next().unwrap().0;
        assert_eq!(place.end, words.len());
        assert_eq!(found("5 hours", &two), []);
    }
}
