from kexp.tracks import artwork_filename, parse_play, parse_show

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
AIRBREAK = {"id": 3740661, "show": 68493, "image_uri": "", "thumbnail_uri": "", "play_type": "airbreak"}


def test_parse_trackplay():
    t = parse_play(TRACKPLAY)
    assert (t.play_id, t.title, t.album, t.release_year) == (3740662, "The Emerald Courtyard", "Illusions", "2026")
    assert t.artist.endswith("& Rogê")
    assert t.album_line == "Illusions · 2026"
    assert not t.airbreak


def test_parse_airbreak_and_missing_fields():
    t = parse_play(AIRBREAK)
    assert t.airbreak and t.title == "Air break" and t.image_url == ""
    t = parse_play({"id": 1, "play_type": "trackplay", "song": None, "album": None, "release_date": None})
    assert (t.title, t.album, t.album_line) == ("Unknown title", "", "")


def test_parse_show():
    s = parse_show({"id": 68493, "program_name": "The Midday Show", "host_names": ["John Richards"]})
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

    shows = parse_shows([
        show(1, "The Morning Show", "2026-12-03T07:03:08-08:00"),
        show(2, "the Midday Show", "2026-12-03T10:00:00-08:00"),
        show(3, "The Morning Show", "2026-12-04T07:00:00-08:00"),
        show(5, "Early", "2026-12-04T05:00:00-08:00"),
        show(4, "Variety Mix", None),  # no start time: dropped
    ])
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
