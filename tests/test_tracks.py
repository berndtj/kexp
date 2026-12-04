from datetime import datetime, timedelta

from kexp.tracks import (
    Show,
    artwork_filename,
    current_play,
    next_song_start,
    parse_play,
    parse_plays,
    parse_show,
    previous_song_start,
    show_span,
)

TRACKPLAY = {
    "id": 3740662,
    "show": 68493,
    "image_uri": "https://example.org/art_thumb500.jpg",
    "thumbnail_uri": "https://example.org/art_thumb250.jpg",
    "song": "The Emerald Courtyard",
    "artist": "Menahan Street Band feat. Arthur Verocai & Rogê",
    "album": "Illusions",
    "release_date": "2026-11-13",
    "play_type": "trackplay",
}
AIRBREAK = {
    "id": 3740661,
    "show": 68493,
    "image_uri": "",
    "thumbnail_uri": "",
    "play_type": "airbreak",
}


def test_parse_trackplay():
    t = parse_play(TRACKPLAY)
    assert (t.play_id, t.title, t.album, t.release_year) == (
        3740662,
        "The Emerald Courtyard",
        "Illusions",
        "2026",
    )
    assert t.artist.endswith("& Rogê")
    assert t.album_line == "Illusions · 2026"
    assert not t.airbreak


def test_parse_airbreak_and_missing_fields():
    t = parse_play(AIRBREAK)
    assert t.airbreak and t.title == "Air break" and t.image_url == ""
    t = parse_play(
        {"id": 1, "play_type": "trackplay", "song": None, "album": None, "release_date": None}
    )
    assert (t.title, t.album, t.album_line) == ("Unknown title", "", "")


def test_parse_show():
    s = parse_show(
        {"id": 68493, "program_name": "The Midday Show", "host_names": ["John Richards"]}
    )
    assert s.label == "The Midday Show with John Richards"
    assert parse_show({"id": 1, "program_name": "Overnight", "host_names": []}).label == "Overnight"


def test_artwork_filename_is_stable():
    a = artwork_filename("https://example.org/a/b_thumb500.jpg")
    assert a == artwork_filename("https://example.org/a/b_thumb500.jpg") and a.endswith(".jpg")
    assert artwork_filename("https://example.org/img?id=3").endswith(".jpg")
    assert artwork_filename("https://example.org/x.PNG").endswith(".png")


def test_parse_shows_and_group_by_program():
    from datetime import timedelta

    from kexp.tracks import group_by_program, parse_shows

    def show(i, name, start):
        return {"id": i, "program_name": name, "start_time": start}

    shows = parse_shows(
        [
            show(1, "The Morning Show", "2026-12-03T07:03:08-08:00"),
            show(2, "the Midday Show", "2026-12-03T10:00:00-08:00"),
            show(3, "The Morning Show", "2026-12-04T07:00:00-08:00"),
            show(5, "Early", "2026-12-04T05:00:00-08:00"),
            show(4, "Variety Mix", None),  # no start time: dropped
        ]
    )
    assert [s.show_id for s in shows] == [3, 5, 2, 1]
    assert shows[0].start.utcoffset() == timedelta(hours=-8)

    groups = group_by_program(shows)
    # A-Z ignoring case and a leading "The": Early, (the) Midday, (The) Morning
    assert [name for name, _ in groups] == ["Early", "the Midday Show", "The Morning Show"]
    assert [s.show_id for s in groups[2][1]] == [3, 1]  # newest airing first


def test_parse_streaming_url():
    from kexp.tracks import parse_streaming_url

    ok = {"sg-url": "https://example.org/a.mp3", "sg-url-next": "x", "sg-offset": 7792}
    assert parse_streaming_url(ok) == ("https://example.org/a.mp3", 7792.0)
    assert parse_streaming_url({"sg-url": None, "sg-offset": None}) is None


# --- archive navigation ---------------------------------------------------------

_T0 = datetime.fromisoformat("2026-12-03T07:00:00-08:00")


def _play(i, minutes, kind="trackplay"):
    return {
        "id": i,
        "play_type": kind,
        "song": f"Song {i}",
        "artist": "A",
        "airdate": (_T0 + timedelta(minutes=minutes)).isoformat(),
    }


_PLAYS = parse_plays(
    [
        _play(4, 12),
        _play(3, 9, "airbreak"),
        _play(2, 4),
        _play(1, 0),
        {"id": 9, "play_type": "trackplay"},
    ]
)


def test_parse_plays_sorts_oldest_first_and_drops_undated():
    assert [t.play_id for t in _PLAYS] == [1, 2, 3, 4]
    assert _PLAYS[0].airdate == _T0


def test_current_play():
    assert current_play(_PLAYS, _T0 - timedelta(seconds=1)) is None
    assert current_play(_PLAYS, _T0 + timedelta(minutes=10)).play_id == 3  # air break
    assert current_play(_PLAYS, _T0 + timedelta(minutes=30)).play_id == 4


def test_previous_song_restarts_then_goes_back():
    at = _T0 + timedelta(minutes=6)
    assert previous_song_start(_PLAYS, at) == _T0 + timedelta(minutes=4)  # restart song 2
    assert previous_song_start(_PLAYS, _T0 + timedelta(minutes=4, seconds=2)) == _T0  # song 1
    assert previous_song_start(_PLAYS, _T0 + timedelta(seconds=2)) == _T0  # nothing before
    # During an air break, "previous" restarts the song before it.
    assert previous_song_start(_PLAYS, _T0 + timedelta(minutes=10)) == _T0 + timedelta(minutes=4)


def test_next_song_skips_air_breaks():
    assert next_song_start(_PLAYS, _T0 + timedelta(minutes=5)) == _T0 + timedelta(minutes=12)
    assert next_song_start(_PLAYS, _T0 + timedelta(minutes=20)) is None


def test_show_span():
    shows = [Show(2, "B", start=_T0 + timedelta(hours=3)), Show(1, "A", start=_T0)]
    now = _T0 + timedelta(hours=4)
    show, start, end = show_span(shows, _T0 + timedelta(hours=1), now)
    assert (show.name, start, end) == ("A", _T0, _T0 + timedelta(hours=3))
    show, start, end = show_span(shows, _T0 + timedelta(hours=3, minutes=5), now)
    assert (show.name, end) == ("B", now)  # still on air
    assert show_span(shows, _T0 - timedelta(hours=1), now) is None
