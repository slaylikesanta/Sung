"""Answers questions about the online catalogue.

Started with one argument: `browse` for pages, which uses ytmusicapi, or `stream` for sound
addresses, which uses yt-dlp. A second one may name a directory with newer libraries, which Sung
fetched by itself. Reads one JSON object a line from its input and writes one a line to
its output, in any order:

    {"id": 7, "op": "search", ...}  ->  {"id": 7, "ok": ...}
                                        {"id": 7, "error": {"kind": "offline", "text": "..."}}
    {"cancel": 7}                   ->  nothing, and no answer to 7 if it had not begun

It ends, with everything it started, when its input ends.
"""

import contextlib
import functools
import importlib.util
import io
import json
import os
import pathlib
import re
import shutil
import signal
import subprocess
import sys
import tempfile
import threading
import time
import urllib.parse
from concurrent.futures import ThreadPoolExecutor

# What the libraries print must not mix with the answers.
ANSWERS = os.fdopen(os.dup(1), "w", encoding="utf-8", newline="\n")
os.dup2(2, 1)
WRITING = threading.Lock()
STARTED = time.monotonic()

# The longest playlist that is fetched, and how much of one comes first: as much as the site
# gives at once.
MOST_TRACKS = 5000
FIRST_TRACKS = 100
# How many results of one kind come at a time, and how many there are at most. The site gives 20 at
# once and has to be asked for all of them again to go on, so this is not endless.
RESULTS = 40
MOST_RESULTS = 200
# What only who pays is given, in bits a second.
RICH = 200_000
# How many files are read at a time before an import.
READERS = 16


# The catalogue says how many decibels a song is above this many LUFS. It says so nowhere; songs
# measured with ffmpeg's ebur128 from -3.5 to -35.8 LUFS all agree within 0.02.
LOUDNESS_OF_ZERO = -7.0


# The playlist the site keeps the liked songs in, and those it makes for everybody besides: episodes
# for later, and new ones.
LIKED = "LM"
KEPT_THERE = (LIKED, "SE", "RDPN")
# What ytmusicapi says as well for who it is.
AGENT = "Mozilla/5.0 (Macintosh; Intel Mac OS X 10.15; rv:140.0) Gecko/20100101 Firefox/140.0"


class Unavailable(Exception):
    """What was asked for is not there."""


# Shapes. The library names the same thing differently from call to call; here it becomes one.


def art(item):
    """The largest picture. Watch playlists say `thumbnail`, everything else `thumbnails`."""
    pictures = item.get("thumbnails") or item.get("thumbnail") or []
    return pictures[-1].get("url") if pictures else None


def seconds(item):
    """The length. Some answers have it only as text, "3:45" or "1:02:03"."""
    if item.get("duration_seconds"):
        return item["duration_seconds"]
    text = item.get("duration") or item.get("length") or ""
    try:
        return functools.reduce(lambda sum, part: sum * 60 + int(part), text.split(":"), 0) or None
    except ValueError:
        return None


def artists(item):
    return [
        {"name": artist["name"], "id": artist.get("id")}
        for artist in item.get("artists") or []
        if artist.get("name")
    ]


def track(item, album=None):
    """A song, or None for one that cannot be played. `album` is the album it was listed under,
    whose songs come without its picture and id."""
    if not item.get("videoId") or item.get("isAvailable") is False:
        return None
    named = item.get("album")
    if album:
        named = {"title": album["title"], "id": album["id"]}
    elif isinstance(named, dict) and named.get("name"):
        named = {"title": named["name"], "id": named.get("id")}
    elif isinstance(named, str) and named:
        named = {"title": named, "id": None}
    else:
        named = None
    return {
        "id": item["videoId"],
        "title": item.get("title") or "",
        "artists": artists(item) or (album or {}).get("artists", []),
        "album": named,
        "seconds": seconds(item),
        "art": art(item) or (album or {}).get("art"),
        "explicit": bool(item.get("isExplicit")),
    }


def plays(items):
    """How often each song was played. The library leaves the word away."""
    said = {item.get("videoId"): item.get("views") for item in items or []}
    return {name: f"{count} plays" for name, count in said.items() if name and count}


def each(shape, items):
    """What becomes of the rows. One that has another shape than the rest is left out. If all have,
    it is the library that does not know the site any more, and that has to be said."""
    found, wrong = [], None
    for item in items or []:
        try:
            found.append(shape(item))
        except (KeyError, IndexError, TypeError, AttributeError) as error:
            wrong = error
    if wrong and not found:
        raise wrong
    return [row for row in found if row]


def tracks(items, album=None):
    return each(lambda item: track(item, album), items)


def line(*parts):
    """The small line under a title."""
    return " · ".join(str(part) for part in parts if part)


def names(item):
    return ", ".join(artist["name"] for artist in artists(item))


def playlist_id(text):
    """Pages name a playlist with a leading VL, players without."""
    return text.removeprefix("VL")


def collection(item):
    """An album, a playlist or an artist, or None for anything else, such as a podcast."""
    browse = item.get("browseId") or ""
    kind = item.get("resultType")
    if browse.startswith("MPREb") or kind == "album":
        detail = line(item.get("type") or "Album", names(item), item.get("year"))
        found = ("album", browse, item.get("title"), detail)
    elif browse.startswith(("UC", "MPLAUC")) or kind == "artist":
        named = item.get("title") or item.get("artist") or names(item)
        first = (item.get("artists") or [{}])[0].get("id")
        found = ("artist", browse or first, named, "Artist")
    elif browse.startswith("VL") or (item.get("playlistId") and not item.get("videoId")):
        author = item.get("author")
        if isinstance(author, list):
            author = ", ".join(one.get("name", "") for one in author)
        detail = author or item.get("description") or "Playlist"
        found = ("playlist", playlist_id(browse or item["playlistId"]), item.get("title"), detail)
    else:
        return None
    kind, name, title, detail = found
    if not name or not title:
        return None
    by = artists(item) if kind == "album" else []
    return {"kind": kind, "id": name, "title": title, "detail": detail, "art": art(item), "by": by}


def cookie_header(text):
    """What a browser would send to the site from a file in the format of Netscape."""
    parts = (line.removeprefix("#HttpOnly_").split("\t") for line in text.splitlines())
    sites = (".youtube.com", ".music.youtube.com", "music.youtube.com")
    found = {part[5]: part[6] for part in parts if len(part) == 7 and part[0] in sites}
    return "; ".join(f"{name}={value}" for name, value in found.items())


def signed_library(begin, file):
    """ytmusicapi for the person whose cookies are in this file. `begin` makes it."""
    text = pathlib.Path(file).read_text("utf-8", "replace")
    headers = {
        "cookie": cookie_header(text),
        # Made anew for each question. That it is there says how one is signed in.
        "authorization": "SAPISIDHASH",
        "origin": "https://music.youtube.com",
        "x-goog-authuser": "0",
        "user-agent": AGENT,
        "accept": "*/*",
        "content-type": "application/json",
    }
    return begin(auth=headers)


def begin_library(**whose):
    """ytmusicapi with a session of its own, or what the site says to somebody who is signed in would
    come along with the other questions. The library sets no time limit."""
    import requests
    from ytmusicapi import YTMusic

    session = requests.Session()
    session.request = functools.partial(session.request, timeout=15)
    return YTMusic(requests_session=session, **whose)


def within(page, name):
    """What stands under this name, wherever that is."""
    if isinstance(page, dict):
        if name in page:
            yield page[name]
        page = page.values()
    elif not isinstance(page, list):
        return
    for part in page:
        yield from within(part, name)


def loudness_of(page):
    """How loud a song is in LUFS, from what the site says about its sound, or None."""
    for offer in (page.get("streamingData") or {}).get("adaptiveFormats") or []:
        if offer.get("loudnessDb") is not None:
            return offer["loudnessDb"] + LOUDNESS_OF_ZERO
    return None


def collections(items):
    return each(collection, items)


def shelves(rows):
    """The shelves of Home that have a group on them."""
    found = (
        {"title": row.get("title") or "", "items": collections(row.get("contents"))} for row in rows
    )
    return [shelf for shelf in found if shelf["items"]]


def show(item):
    """A podcast, which is a playlist with a page of its own."""
    name = item.get("browseId") or item.get("podcastId")
    if not name or not item.get("title"):
        return None
    return {
        "kind": "playlist",
        "id": name if name.startswith("MPSP") else "MPSP" + name,
        "title": item["title"],
        "detail": names(item) or "Podcast",
        "art": art(item),
    }


def spoken(text):
    """A length in words: "5 hr 56 min"."""
    words = (text or "").split()
    unit = {"hr": 3600, "min": 60, "sec": 1}
    try:
        return sum(int(n) * unit[of] for n, of in zip(words[::2], words[1::2])) or None
    except (KeyError, ValueError):
        return None


def episode(item):
    """An episode as a song of its show."""
    named = (item.get("podcast") or {}).get("name")
    whose = (item.get("podcastAuthor") or {}).get("id")
    song = track({**item, "artists": [{"name": named, "id": whose}], "duration": None})
    return song and {**song, "seconds": spoken(item.get("duration"))}


# Pages.


class Browse:
    """Questions answered by ytmusicapi."""

    LIBRARY = "ytmusicapi"

    MODULES = (("ytmusicapi", "**", "*"), ("requests", "", "*"), ("urllib3", "**", "*"))

    def __init__(self):
        read_ahead(*self.MODULES)
        self.music = begin_library()
        # The file with cookies and when it was made, and the library for who they belong to.
        self.whose = (None, None)
        # For questions that take several requests. Not the pool that answers questions, whose
        # threads would wait for each other.
        self.several = ThreadPoolExecutor(5)

    def account(self, ask):
        """The library for the person whose cookies these are."""
        file = tuple(ask["cookies"])
        known, music = self.whose
        if known != file:
            music = signed_library(begin_library, file[0])
            self.whose = (file, music)
        return music

    def signed(self, ask, work):
        """What `work` finds as this person. The site does not say that a visit is over: what was
        asked for is then empty or has another shape."""
        music = self.account(ask)
        try:
            found = work(music)
        except (KeyError, IndexError, TypeError):
            found, wrong = None, sys.exc_info()[1]
        else:
            wrong = None
        if not found:
            try:
                music.get_account_info()
            except (KeyError, IndexError, TypeError):
                raise Unavailable("sign in again") from None
        if wrong:
            raise wrong
        return found

    def mine(self, ask):
        """What the person has at the site. Nothing there is changed."""
        lists, songs, goes_on = [], [], None
        if ask["name"] == "liked":
            after = ask["after"]
            limit = MOST_TRACKS if after else FIRST_TRACKS
            page = self.signed(ask, lambda music: music.get_playlist(LIKED, limit=limit))
            rows = page["tracks"]
            songs = tracks(rows[after:])
            goes_on = len(rows) if not after and len(rows) >= FIRST_TRACKS else None
        else:
            rows = self.signed(ask, lambda music: music.get_library_playlists(limit=None))
            lists = [one for one in collections(rows) if one["id"] not in KEPT_THERE]
        found = {"top": None, "tracks": songs, "albums": [], "artists": [], "playlists": lists}
        return {**found, "next": goes_on}

    def home(self, ask):
        if ask.get("cookies"):
            # What it finds for this person comes after what they heard last, so more is asked for.
            return shelves(self.signed(ask, lambda music: music.get_home(limit=20)))
        return shelves(self.music.get_home(limit=8))

    def search(self, ask):
        query, wanted, after = ask["query"], ask["filter"], ask["after"]
        limit = after + RESULTS
        kinds = ["songs", "albums", "artists", "playlists"] if wanted == "all" else [wanted]
        # The mixed answer names the best match but leaves out albums and lengths, so for a bit of
        # everything each kind is asked for as well.
        find = lambda kind: self.music.search(query, filter=kind, limit=limit)
        waiting = {kind: self.several.submit(find, kind) for kind in kinds}
        mixed = self.several.submit(self.music.search, query) if wanted == "all" else None
        found = {kind: answer.result() for kind, answer in waiting.items()}
        # There may be more when there are as many as were asked for.
        rows = len(found[wanted]) if wanted in found else 0
        found = {kind: rows[after:] for kind, rows in found.items()}
        top = None
        if mixed:
            first = (mixed.result() or [{}])[0]
            top = collection(first) if first.get("category") == "Top result" else None
        return {
            "top": top,
            "tracks": tracks(found.get("songs") or found.get("videos")),
            "albums": collections(found.get("albums")),
            "artists": collections(found.get("artists")),
            "playlists": collections(found.get("playlists")),
            "next": rows if limit <= rows < MOST_RESULTS else None,
        }

    def album(self, ask):
        page = self.music.get_album(ask["name"])
        self.put_recordings(page)
        about = {
            "id": ask["name"],
            "title": page["title"],
            "art": art(page),
            "artists": artists(page),
        }
        return {
            "summary": collection({**page, "browseId": ask["name"]}),
            "artists": about["artists"],
            "year": page.get("year"),
            "tracks": tracks(page["tracks"], about),
            "extra": {
                "about": page.get("description") or "",
                "plays": plays(page["tracks"]),
                "versions": collections(page.get("other_versions")),
                "releases": collections(page.get("related_recommendations")),
            },
        }

    def releases(self, ask):
        """What is new for this person if they like this album."""
        page = self.signed(ask, lambda music: music.get_album(ask["name"]))
        return collections(page.get("related_recommendations"))

    def put_recordings(self, page):
        """Puts the recordings of an album in the place of their music videos, which are longer."""
        name, rows = page.get("audioPlaylistId"), page["tracks"]
        if not name or not any(row.get("videoType") == "MUSIC_VIDEO_TYPE_OMV" for row in rows):
            return
        # Without them the videos are better than nothing.
        with contextlib.suppress(Exception):
            songs = self.music.get_playlist(name, limit=len(rows))["tracks"]
            known = {(song["title"], song.get("duration")): song["videoId"] for song in songs}
            for row in rows:
                same = known.get((row["title"], row.get("duration")))
                row["videoId"] = same or row["videoId"]

    def playlist(self, ask):
        if ask.get("cookies"):
            return self.signed(ask, lambda music: self.playlist_of(music, ask))
        return self.playlist_of(self.music, ask)

    def playlist_of(self, music, ask):
        name, after = playlist_id(ask["name"]), ask["after"]
        if name.startswith("RD") and not name.startswith("RDCLAK"):
            # A mix is made up as it plays and has no page.
            page = music.get_watch_playlist(playlistId=name, limit=100)
            page = {"title": "Mix", **page}
        else:
            page = music.get_playlist(name, limit=MOST_TRACKS if after else FIRST_TRACKS)
        rows = page["tracks"]
        songs = tracks(rows[after:])
        there = page.get("trackCount") or 0
        goes_on = not after and FIRST_TRACKS <= len(rows) < min(there, MOST_TRACKS)
        count = there if goes_on else len(songs)
        author = page.get("author")
        author = author.get("name") if isinstance(author, dict) else author
        return {
            "summary": {
                "kind": "playlist",
                "id": name,
                "title": page["title"],
                "detail": line(author, f"{count} songs" if count != 1 else "1 song"),
                "art": art(page) or (songs[0]["art"] if songs else None),
            },
            "tracks": songs,
            "next": len(rows) if goes_on else None,
        }

    def artist(self, ask):
        page = self.music.get_artist(ask["name"])
        section = lambda name: page.get(name) or {}
        popular = tracks(section("songs").get("results"))
        # The page shows five songs without their lengths. The playlist behind them has more.
        more = section("songs").get("browseId")
        if more:
            try:
                longer = self.music.get_playlist(playlist_id(more), limit=30)
                popular = tracks(longer["tracks"])[:30] or popular
            except Exception:  # The five are good enough.
                pass
        titles = [("albums", "Albums"), ("singles", "Singles and EPs")]
        titles.append(("related", "Similar artists"))
        listeners = page.get("monthlyListeners")
        shelves = [(title, collections(section(name).get("results"))) for name, title in titles]
        return {
            "summary": {
                "kind": "artist",
                "id": ask["name"],
                "title": page["name"],
                "detail": "Artist",
                "art": art(page),
            },
            "popular": popular,
            "shelves": [{"title": title, "items": items} for title, items in shelves if items],
            "extra": {
                "about": page.get("description") or "",
                "audience": f"{listeners} monthly audience" if listeners else "",
                "plays": plays(section("songs").get("results")),
                "songs": playlist_id(more) if more else None,
                "videos": tracks(section("videos").get("results")),
            },
        }

    def front(self, ask):
        page = self.music.get_explore()
        moods = page.get("moods_and_genres") or []
        return {
            "front": {
                "albums": collections(page.get("new_releases")),
                "videos": tracks(page.get("new_videos")),
                "moods": [{"name": mood["title"], "id": mood["params"]} for mood in moods],
            }
        }

    def explore_page(self, ask):
        """A page of what is new as the site answers it for this person: it knows their country and
        what they listen to. The library would leave out the colours and most of the albums."""
        body = {"browseId": ask["name"]}
        return self.signed(ask, lambda music: music._send_request("browse", body))

    def new_albums(self, ask):
        albums = self.front(ask)["front"]["albums"]
        return {"shelves": [{"title": "", "items": albums}]}

    def new_videos(self, ask):
        return {"songs": self.front(ask)["front"]["videos"]}

    def charts(self, ask):
        page = self.music.get_charts(ask["name"])
        artists = page.get("artists") or []
        ranked = lambda item: {
            **collection(item),
            "detail": line(item.get("subscribers") and f"{item['subscribers']} subscribers"),
            "trend": item.get("trend") or "",
        }
        lists = collections(page.get("videos"))
        return {"charts": {"lists": lists, "artists": each(ranked, artists)}}

    def mood(self, ask):
        lists = collections(self.music.get_mood_playlists(ask["name"]))
        return {"shelves": [{"title": "", "items": lists}]}

    def podcasts(self, ask):
        find = lambda kind: self.music.search(ask["name"], filter=kind, limit=RESULTS)
        return {
            "top": None,
            "tracks": each(episode, find("episodes")),
            "albums": [],
            "artists": [],
            "playlists": each(show, find("podcasts")),
            "next": None,
        }

    def show(self, ask):
        after = ask["after"]
        page = self.music.get_podcast(ask["name"], limit=MOST_TRACKS if after else FIRST_TRACKS)
        whose = {"podcast": {"name": page["title"]}, "podcastAuthor": page.get("author")}
        rows = [(episode({**whose, **row}), row) for row in page["episodes"][after:]]
        rows = [(song, row) for song, row in rows if song]
        author = (page.get("author") or {}).get("name")
        return {
            "summary": {
                "kind": "playlist",
                "id": ask["name"],
                "title": page["title"],
                "detail": author or "Podcast",
                "art": art(page) or (rows[0][0]["art"] if rows else None),
            },
            "tracks": [song for song, _ in rows],
            "next": len(rows) if not after and len(rows) >= FIRST_TRACKS else None,
            "show": {
                "about": page.get("description") or "",
                "notes": [
                    {"when": row.get("date") or "", "text": row.get("description") or ""}
                    for _, row in rows
                ],
            },
        }

    def song(self, ask):
        found = tracks(self.music.get_watch_playlist(ask["name"], limit=1)["tracks"])
        # A music video may be answered with the song it is of.
        same = [song for song in found if song["id"] == ask["name"]]
        if not found:
            raise Unavailable("there is no such song")
        return (same or found)[0]

    def radio(self, ask):
        find = lambda music: music.get_watch_playlist(ask["name"], radio=True, limit=30)
        page = self.signed(ask, find) if ask.get("cookies") else find(self.music)
        return [song for song in tracks(page["tracks"]) if song["id"] != ask["name"]]

    def heard(self, ask):
        """Puts a song into what the person has listened to at the site."""

        def add(music):
            # The address for it comes with the song and is good for one time.
            return music.add_history_item(music.get_song(ask["name"])).status_code == 204

        return self.signed(ask, add)

    def rate(self, ask):
        """Likes songs at the site, or takes that back."""
        rating = "LIKE" if ask["liked"] else "INDIFFERENT"

        def rate(music):
            for name in ask["names"]:
                music.rate_song(name, rating)
            return True

        try:
            return self.signed(ask, rate)
        except Exception as error:
            # This is all the site says to somebody whose visit is over.
            if "HTTP 401" in str(error):
                raise Unavailable("sign in again") from None
            raise

    def loudness(self, ask):
        return loudness_of(self.music.get_song(ask["name"]))

    def lyrics(self, ask):
        name = self.music.get_watch_playlist(ask["name"], limit=1).get("lyrics")
        page = self.music.get_lyrics(name, timestamps=True) if name else None
        words = (page or {}).get("lyrics")
        if not words:
            return None
        if isinstance(words, str):
            return [{"text": text, "start": None, "end": None} for text in words.splitlines()]
        return [
            {"text": word.text, "start": word.start_time, "end": word.end_time} for word in words
        ]


# Sound.


# What yt-dlp calls the programs for JavaScript, and what they are called, the quickest first. Sung
# brings QuickJS along where the system has none of them.
RUNTIMES = {"deno": "deno", "node": "node", "quickjs": "qjs", "bun": "bun"}


def runtime():
    """The program for JavaScript that is there, as yt-dlp calls it and where it is, or two Nones."""
    found = ((name, shutil.which(program)) for name, program in RUNTIMES.items())
    return next((one for one in found if one[1]), (None, None))


def wake_runtime():
    """The library asks it for its version before the first answer. That is 70 MB to read from the
    disk, seconds if that is busy, so the system has them in memory before."""
    _, program = runtime()
    if program:
        with contextlib.suppress(OSError, subprocess.SubprocessError):
            subprocess.run([program, "--version"], stdin=subprocess.DEVNULL, capture_output=True, timeout=30)


def read_ahead(*wanted):
    """Has the system read these compiled modules side by side. An import reads them one after the
    other, and hundreds of small files take a busy disk 5 s like that and 1 s like this. They are
    named by their package, a pattern for folders in it and one for names; what is not there is left
    to the import. A library without its source has the compiled ones in its place."""
    tag = sys.implementation.cache_tag

    def files(one):
        package, folder, name = one
        spec = importlib.util.find_spec(package)
        if not spec or not spec.origin:
            return []
        folder = pathlib.Path(spec.origin).parent / folder
        root = pathlib.Path(folder.anchor)
        within = folder.relative_to(root)
        patterns = (f"__pycache__/{name}.{tag}.pyc", f"{name}.pyc", f"{name}.so")
        return [path for pattern in patterns for path in root.glob(str(within / pattern))]

    def read(path):
        with contextlib.suppress(OSError):
            path.read_bytes()

    with contextlib.suppress(OSError, ImportError), ThreadPoolExecutor(READERS) as pool:
        found = [path for some in pool.map(files, wanted) for path in some]
        list(pool.map(read, found))


class Riddles:
    """Solves the riddles in the site's addresses with the site's own player.

    yt-dlp reads the player anew for each song, which takes most of the time it needs. Here one
    program for JavaScript stays and keeps it. What yt-dlp made of the player is kept on the disk
    too, so that is only done when there is a new one."""

    # How long a player is used before the site is asked for the one of the day.
    LASTS = 12 * 3600
    # How long an answer may take. The first one reads 3 MB of code.
    LONGEST = 20
    KEPT = pathlib.Path(__file__).with_name("player.json")

    LOOP = """
    function require(name) { return (lib?.lib ?? lib)[name]; }
    %s
    let kept = null, rest = "";
    const words = new TextDecoder();
    for await (const part of Deno.stdin.readable) {
      rest += words.decode(part, {stream: true});
      for (let end; (end = rest.indexOf("\\n")) >= 0; rest = rest.slice(end + 1)) {
        const ask = JSON.parse(rest.slice(0, end));
        let answer;
        try {
          if (ask.kept) kept = ask.kept;
          const how = ask.player
            ? {type: "player", player: ask.player, output_preprocessed: true}
            : {type: "preprocessed", preprocessed_player: kept};
          answer = jsc.default({...how, requests: ask.requests});
          if (ask.player) kept = answer.preprocessed_player;
        } catch (error) {
          answer = {type: "error", error: String(error)};
        }
        console.log(JSON.stringify(answer));
      }
    }
    """

    def __init__(self):
        from yt_dlp_ejs import version
        from yt_dlp_ejs.yt import solver

        self.deno = shutil.which("deno")
        if not self.deno:
            raise Unavailable("only deno can stay")
        self.script = solver.lib() + self.LOOP % solver.core()
        self.version = version
        self.lock = threading.Lock()
        self.program = None
        # When the player was fetched, and its number, which the site wants to hear.
        self.since = 0
        self.stamp = None

    def ready(self, music):
        """Has a player in memory. Returns its number."""
        with self.lock:
            is_new = 0 <= time.time() - self.since < self.LASTS
            if not (is_new and self.program and self.program.poll() is None):
                self.end()
                self.start()
                if not self.remember():
                    self.fetch(music)
            return self.stamp

    def start(self):
        # It gets the script as its input, and that is where the questions come from as well, so the
        # script is in a file. It may do nothing but compute.
        with tempfile.TemporaryDirectory() as folder:
            file = pathlib.Path(folder) / "riddles.js"
            file.write_text(self.script, "utf-8")
            command = [self.deno, "run", "--no-prompt", "--no-remote", "--no-lock", "--no-config"]
            self.program = subprocess.Popen(
                [*command, str(file)],
                stdin=subprocess.PIPE,
                stdout=subprocess.PIPE,
                stderr=subprocess.DEVNULL,
                encoding="utf-8",
            )
            # It has read the file once it answers.
            self.say({"kept": "", "requests": []})

    def end(self):
        if self.program:
            self.program.kill()
            self.program.communicate()
            self.program = None

    def say(self, ask):
        watch = threading.Timer(self.LONGEST, self.program.kill)
        watch.start()
        try:
            self.program.stdin.write(json.dumps(ask) + "\n")
            self.program.stdin.flush()
            text = self.program.stdout.readline()
        except OSError:
            # It ended. That is no broken connection to the site.
            text = ""
        finally:
            watch.cancel()
        return json.loads(text or "{}")

    def remember(self):
        """Takes the player from the disk, if there is one that is new enough."""
        with contextlib.suppress(OSError, ValueError, KeyError, TypeError):
            kept = json.loads(self.KEPT.read_text("utf-8"))
            if kept["version"] == self.version and 0 <= time.time() - kept["since"] < self.LASTS:
                if self.say({"kept": kept["player"], "requests": []}).get("type") == "result":
                    self.since, self.stamp = kept["since"], kept["stamp"]
                    return True
        return False

    def fetch(self, music):
        page = music._session.get("https://www.youtube.com/iframe_api").text
        name = re.search(r"player\\?/([0-9a-f]{8})\\?/", page)[1]
        address = f"https://www.youtube.com/s/player/{name}/player_ias.vflset/en_US/base.js"
        code = music._session.get(address).text
        stamp = int(re.search(r"signatureTimestamp[:=](\d+)", code)[1])
        made = self.say({"player": code, "requests": []})
        if not made.get("preprocessed_player"):
            raise ValueError("the player is of another kind")
        self.since, self.stamp = time.time(), stamp
        kept = {"version": self.version, "since": self.since, "stamp": stamp}
        # Without it the next program fetches it again.
        with contextlib.suppress(OSError):
            part = self.KEPT.with_name(f"player-{os.getpid()}.part")
            part.write_text(json.dumps({**kept, "player": made["preprocessed_player"]}), "utf-8")
            part.replace(self.KEPT)

    def forget(self):
        """The site did not keep to an address, so the player may be an old one."""
        with self.lock:
            # Not each time, because an address also ends by itself.
            if time.time() - self.since > 600:
                self.since = 0
                with contextlib.suppress(OSError):
                    self.KEPT.unlink()

    def solve(self, offer):
        """The address of an offer of the site."""
        said = dict(urllib.parse.parse_qsl(offer.get("signatureCipher") or ""))
        address = urllib.parse.urlsplit(said.get("url") or offer["url"])
        query = dict(urllib.parse.parse_qsl(address.query, keep_blank_values=True))
        asks = {"n": query.get("n"), "sig": said.get("s")}
        asks = {name: riddle for name, riddle in asks.items() if riddle}
        with self.lock:
            answer = self.say(
                {"requests": [{"type": name, "challenges": [asks[name]]} for name in asks]}
            )
        try:
            solved = {
                name: one["data"][asks[name]]
                for name, one in zip(asks, answer["responses"], strict=True)
            }
        except (KeyError, ValueError):
            self.forget()
            raise
        if "n" in solved:
            query["n"] = solved["n"]
        if "sig" in solved:
            query[said.get("sp") or "signature"] = solved["sig"]
        return address._replace(query=urllib.parse.urlencode(query)).geturl()


class Person:
    """The site as somebody who is signed in sees it, asked with one question for a song."""

    def __init__(self, file):
        self.music = signed_library(begin_library, file)
        # They were given the sound that is only for who pays.
        self.pays = False

    def song_of(self, name):
        """The song that a music video is of, or None if the site has none."""
        from ytmusicapi.parsers.watch import parse_watch_playlist

        # Without the songs that would follow, which the library always asks for: 0.2 s and not 1 s.
        page = self.music._send_request("next", {"videoId": name})
        found = next(within(page, "playlistPanelRenderer"), {}).get("contents") or []
        found = parse_watch_playlist(found)
        shown = next((one for one in found if one.get("videoId") == name), {})
        other = shown.get("counterpart") or {}
        is_song = other.get("videoType") == "MUSIC_VIDEO_TYPE_ATV"
        return track(other) if is_song and shown.get("videoType") != other["videoType"] else None

    def sound(self, riddles, name, second):
        page = self.music.get_song(name, riddles.ready(self.music))
        first = "audio/mp4" if second else "audio/webm"

        def worth(offer):
            rate = offer.get("averageBitrate") or offer.get("bitrate") or 0
            is_usual = (offer.get("audioTrack") or {}).get("audioIsDefault", True)
            is_first = offer["mimeType"].startswith(first)
            # Those with less between loud and quiet have the same numbers otherwise.
            return is_usual, not offer.get("isDrc"), rate >= RICH, is_first, rate

        offers = [
            offer
            for offer in (page.get("streamingData") or {}).get("adaptiveFormats") or []
            if offer["mimeType"].startswith("audio/") and ("url" in offer or "signatureCipher" in offer)
        ]
        best = max(offers, key=worth, default=None)
        if not best:
            raise Unavailable("no sound was offered")
        self.pays = self.pays or worth(best)[2]
        if not self.pays:
            # The site cuts off what it gives like this to anybody else.
            raise Unavailable("nothing better for this account")
        return {
            "url": riddles.solve(best),
            "headers": {"User-Agent": AGENT},
            "seconds": int((page.get("videoDetails") or {}).get("lengthSeconds") or 0) or None,
            "loudness": loudness_of(page),
        }


class Stream:
    """Questions answered by yt-dlp, and for who pays by the site itself where that works."""

    LIBRARY = "yt-dlp"

    # All of the library but the thousand sites it knows besides this one: 12 MB with the rest.
    MODULES = (
        ("yt_dlp", "", "*"),
        ("yt_dlp", "[!e]*", "*"),
        *(("yt_dlp", "extractor", name) for name in ("*_*", "common", "openload")),
        ("yt_dlp", "extractor/youtube/**", "*"),
        ("yt_dlp_ejs", "**", "*"),
        ("Cryptodome", "**", "*"),
        ("requests", "", "*"),
        ("urllib3", "**", "*"),
        ("websockets", "**", "*"),
    )

    # What each way asks of the site. The quick one takes the player that hands out addresses
    # without a riddle in JavaScript: 2 s. Solving the riddle takes 3 s on a good day, and 30 when
    # the site changed it and every runtime fails at it one after the other. The web page before
    # the player's answer stays, because without it the site takes us for a robot.
    QUICK = {"youtube": {"player_client": ["visionos"], "player_skip": ["js"], "skip": ["hls"]}}
    FULL = {}
    # How many songs one loader looks up. It remembers a little of each.
    USES = 50

    def __init__(self):
        read_ahead(*self.MODULES)
        import yt_dlp

        # It would load what it knows about the site with the first question. Another version may
        # keep that elsewhere, and then it does.
        with contextlib.suppress(ImportError):
            import yt_dlp.extractor.youtube  # noqa: F401
        self.library = yt_dlp
        # Loaders nobody uses at the moment, by what they were made for. Making one takes half a
        # second, so the likeliest is made before it is asked for. There are never more of a kind
        # than there are threads that answer.
        self.free = {}
        # The file with cookies and when it was made, or None.
        self.cookies = None
        self.person = None
        self.riddles = None
        self.meeting = threading.Lock()
        likely = self.formats(False, False)
        quick = self.kind(likely, self.QUICK)
        self.give_back(quick, self.loader(likely, self.QUICK, None), 0)

    def formats(self, saver, second, rich=False):
        first, second = ("m4a", "webm") if second else ("webm", "m4a")
        # Our downloader needs one file over HTTP, not a list of pieces.
        some = "bestaudio[protocol^=http]"
        if saver:
            some += "[abr<=80]"
        usual = f"{some}[ext={first}]/{some}[ext={second}]/{some}/bestaudio[protocol^=http]"
        # Only who pays gets more than 160 kbit/s, in either of the two.
        best = f"{some}[abr>=200]"
        return f"{best}[ext={first}]/{best}[ext={second}]/{usual}" if rich else usual

    def kind(self, formats, way):
        """What tells one loader from another. The quick way has nothing to do with an account: the
        site does not take cookies from that player, and need not know who asks."""
        is_quick = way is self.QUICK
        return formats, is_quick, None if is_quick else self.cookies

    def loader(self, formats, way, cookies):
        # Only the first is on by default. One that is installed will do; if it fails, so do the
        # others. The quick way does not run it, but without one the site cut off 2 of 8 downloads
        # after their first part, and with one none of 8.
        name, program = runtime()
        options = {
            "quiet": True,
            "noprogress": True,
            "no_warnings": True,
            "noplaylist": True,
            "cachedir": False,
            "skip_download": True,
            "socket_timeout": 15,
            "retries": 2,
            "extractor_retries": 2,
            "format": formats,
            "extractor_args": way,
            "js_runtimes": {name: {"path": program}} if name else {},
        }
        if cookies:
            # As a text it is not written back. Several loaders at once would spoil the file.
            with contextlib.suppress(OSError):
                text = pathlib.Path(cookies[0]).read_text("utf-8", "replace")
                options["cookiefile"] = io.StringIO(text)
        return self.library.YoutubeDL(options)

    def give_back(self, kind, loader, uses):
        # One with other cookies than now is not asked for again.
        if uses < self.USES and kind[2] in (None, self.cookies):
            self.free.setdefault(kind, []).append((loader, uses))

    def forget(self):
        """Begins anew with the site, which knows a loader again and may refuse it everything."""
        self.free.clear()

    def look_up(self, name, formats, way):
        kind = self.kind(formats, way)
        try:
            loader, uses = self.free.get(kind, []).pop()
        except IndexError:
            loader, uses = self.loader(formats, way, kind[2]), 0
        address = "https://music.youtube.com/watch?v=" + name
        # One that failed is not used again.
        page = loader.extract_info(address, download=False)
        self.give_back(kind, loader, uses + 1)
        if not page or not page.get("url"):
            raise Unavailable("no sound was offered")
        return page

    def meet(self, ask):
        """The person who is signed in."""
        with self.meeting:
            if not self.person:
                self.person = Person(ask["cookies"][0])
            return self.person

    def solver(self):
        """What solves riddles."""
        with self.meeting:
            if not self.riddles:
                self.riddles = Riddles()
            return self.riddles

    def prepare(self, ask):
        """Has everything there that the next song of this person needs."""
        self.know(ask)
        self.solver().ready(self.meet(ask).music)

    def know(self, ask):
        """Goes by these cookies from now on."""
        cookies = ask.get("cookies") and tuple(ask["cookies"])
        if ask.get("anew") or cookies != self.cookies:
            with self.meeting:
                self.cookies = cookies
                self.person = None
            self.forget()

    def resolve(self, ask):
        formats = self.formats(ask["saver"], ask["second"])
        self.know(ask)
        if ask["anew"] and self.riddles:
            self.riddles.forget()
        begun, how = time.monotonic(), []
        took = lambda step: how.append(f"{step} by {time.monotonic() - begun:.2f} s")
        page = song = None
        if ask.get("song"):
            # It plays all the same if this does not work.
            try:
                song = self.meet(ask).song_of(ask["name"])
                took("song of the video" if song else "video without a song")
            except Exception as error:
                took(f"song of the video failed ({type(error).__name__})")
        name = song["id"] if song else ask["name"]
        if ask.get("account"):
            try:
                found = self.meet(ask).sound(self.solver(), name, ask["second"])
                took("found at once")
                return {**found, "song": song, "how": self.told(begun, how)}
            except Exception as error:
                if kind_of(error, "resolve") == "offline":
                    raise
                took(f"at once failed ({type(error).__name__})")
            try:
                rich = self.formats(ask["saver"], ask["second"], rich=True)
                page = self.look_up(name, rich, self.FULL)
            except Exception as error:
                # The visit may have ended. Most songs are there for everybody.
                if kind_of(error, "resolve") == "offline":
                    raise
                took(f"account failed ({type(error).__name__})")
        try:
            # Not if the site refused the same way a moment ago.
            if page is None and ask["quick"]:
                page = self.look_up(name, formats, self.QUICK)
        except Exception as error:
            if kind_of(error, "resolve") == "offline":
                raise
            took(f"quick way failed ({type(error).__name__})")
        if page is None:
            # Out here, or what the quick way said would count as a cause if this fails too.
            page = self.look_up(name, formats, self.FULL)
        took("found")
        return {
            "url": page["url"],
            "headers": page.get("http_headers") or {},
            "seconds": page.get("duration"),
            "song": song,
            "how": self.told(begun, how),
        }

    @staticmethod
    def told(begun, how):
        return f"program {begun - STARTED:.2f} s old, " + ", ".join(how)


# Errors.


def causes(error):
    """The error and what led to it. yt-dlp keeps the cause in attributes of its own."""
    seen = []
    while error is not None and error not in seen:
        seen.append(error)
        info = getattr(error, "exc_info", None) or (None, None)
        error = getattr(error, "cause", None) or info[1] or error.__cause__ or error.__context__
    return seen


# How the site says that it wants to be left alone for a while. It asks whoever it takes for a robot
# to sign in, which goes over by itself.
BUSY = ("not a bot", "too many requests", "rate-limited", "likely being blocked", "captcha")


def kind_of(error, op):
    """Says in the caller's words what went wrong. The types are known here and not there."""
    chain = causes(error)
    kinds = {name.__name__ for one in chain for name in type(one).__mro__}
    text = " ".join(str(one) for one in chain).lower()
    if "ImportError" in kinds:
        # Without a name it says that Python is too old, and with this text that another library is.
        named = getattr(error, "name", None) and "cannot import name" not in text
        return "missing" if named else "old"
    # `requests` cannot talk to such a proxy by itself, and names what it lacks no further.
    if "dependencies for socks" in text:
        return "missing"
    # Before the next two: it is also told to sign in, and to yt-dlp an answer that says no is a kind
    # of broken connection.
    if re.search(r"http (error )?(403|429|5\d\d)\b", text) or any(words in text for words in BUSY):
        return "busy"
    if any(words in text for words in ("sign in", "log in", "--cookies", "login required")):
        return "sign_in"
    # `requests` names its errors like this; yt-dlp has one parent for all of them.
    if kinds & {"ConnectionError", "Timeout", "TransportError", "TimeoutError", "gaierror"}:
        return "offline"
    if "GeoRestrictedError" in kinds or "in your country" in text:
        return "region"
    # What yt-dlp says when it did not expect an answer, and when it cannot use what is offered.
    if "please report this issue" in text or "requested format is not available" in text:
        return "old"
    if kinds & {"Unavailable", "YTMusicUserError", "YTMusicServerError"}:
        return "unavailable"
    gone = ("not available", "unavailable", "private", "removed", "blocked", "does not exist")
    if any(words in text for words in gone):
        return "unavailable"
    # A page that is not there comes back as an answer without its usual parts.
    if op in ("album", "playlist", "artist", "radio", "song") and kinds & {"KeyError", "TypeError"}:
        return "unavailable"
    if kinds & {"KeyError", "TypeError", "AttributeError", "IndexError"}:
        return "old"
    return "other"


def answer(kind, book, ask):
    op = ask["op"]
    try:
        result = {"ok": getattr(book(), op)(ask)}
    except BaseException as error:
        why = kind_of(error, op)
        words = {"missing": getattr(error, "name", None) or "PySocks", "old": kind.LIBRARY}
        text = words.get(why) or str(error) or type(error).__name__
        result = {"error": {"kind": why, "text": text[-500:]}}
    write({"id": ask["id"], **result})


def write(message):
    text = json.dumps(message, ensure_ascii=False, separators=(",", ":"))
    with WRITING:
        ANSWERS.write(text + "\n")
        ANSWERS.flush()


def edition(folder):
    """Which yt-dlp is in a directory of libraries. Its versions are dates."""
    about = next(pathlib.Path(folder).glob("yt_dlp-*.*-info"), None)
    return [int(part) for part in re.findall(r"\d+", about.name)] if about else []


def take_up(fetched):
    """Has Python look in this directory: first, unless something newer is installed, as after an
    update of Sung, and then only for what is not installed."""
    spec = importlib.util.find_spec("yt_dlp")
    installed = pathlib.Path(spec.origin).parent.parent if spec and spec.origin else None
    is_older = installed and edition(fetched) < edition(installed)
    sys.path.insert(len(sys.path) if is_older else 0, fetched)


def main():
    if sys.argv[2:]:
        take_up(sys.argv[2])
    kind = {"browse": Browse, "stream": Stream}[sys.argv[1]]
    opening = threading.Lock()
    opened = []

    def book():
        """Made once. One that could not be made is tried again for the next question."""
        with opening:
            if not opened:
                opened.append(kind())
            return opened[0]

    pool = ThreadPoolExecutor(4)
    # Importing the library takes a quarter of a second, best spent before the first question.
    pool.submit(book)
    if kind is Stream:
        pool.submit(wake_runtime)
    waiting = {}
    for text in sys.stdin:
        ask = json.loads(text)
        waiting = {name: job for name, job in waiting.items() if not job.done()}
        if "cancel" in ask:
            job = waiting.pop(ask["cancel"], None)
            if job:
                job.cancel()
        else:
            waiting[ask["id"]] = pool.submit(answer, kind, book, ask)
    # Nobody listens any more. The JavaScript programs yt-dlp starts are in the same group. Windows
    # knows no groups, and Sung ends them itself.
    if hasattr(os, "killpg") and os.getpgrp() == os.getpid():
        os.killpg(0, signal.SIGKILL)
    os._exit(0)


main()
