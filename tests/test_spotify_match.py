from kexp.spotify_match import (
    best_match,
    clean_title,
    normalize,
    primary_artist,
    search_queries,
    track_key,
)
from kexp.tracks import Track


def item(name, artists, album="", uri="spotify:track:x"):
    return {
        "name": name,
        "uri": uri,
        "artists": [{"name": a} for a in artists],
        "album": {"name": album},
    }


def test_normalize_and_cleaning():
    assert normalize("Rogê & Friends!") == "roge and friends"
    assert clean_title("Song (Radio Edit) [feat. X]") == "Song"
    assert clean_title("Song - Live on KEXP") == "Song"
    assert clean_title("Song - Remastered 2011") == "Song"
    assert clean_title("Under Pressure - Pt. 2") == "Under Pressure - Pt. 2"  # not noise
    assert (
        primary_artist("Menahan Street Band feat. Arthur Verocai & Rogê") == "Menahan Street Band"
    )
    assert primary_artist("Simon & Garfunkel") == "Simon & Garfunkel"


def test_queries_go_strict_to_loose():
    t = Track(1, "From Healer to Dealer (edit)", artist="A ft. B", album="LP")
    assert search_queries(t) == [
        "track:From Healer to Dealer artist:A album:LP",
        "track:From Healer to Dealer artist:A",
        "From Healer to Dealer A",
    ]


def test_best_match_prefers_the_right_song():
    t = Track(1, "Continuation (edit)", artist="Factory Floor", album="One Trip")
    results = [
        item("Continuation", ["Some Cover Band"], uri="spotify:track:cover"),
        item("Continuation", ["Factory Floor"], "One Trip", uri="spotify:track:right"),
        item("Continuum", ["Factory Floor"], uri="spotify:track:near"),
    ]
    assert best_match(t, results)["uri"] == "spotify:track:right"


def test_best_match_refuses_a_wrong_song():
    t = Track(1, "Lanterns Over the Sound", artist="The Example Ensemble")
    assert best_match(t, [item("Something Else", ["Another Artist"])]) is None
    assert best_match(t, []) is None


def test_featured_artists_still_match():
    t = Track(1, "The Emerald Courtyard", artist="Menahan Street Band feat. Arthur Verocai & Rogê")
    hit = item("The Emerald Courtyard", ["Menahan Street Band", "Arthur Verocai", "Rogê"])
    assert best_match(t, [hit]) is hit


def test_track_key_ignores_noise():
    a = Track(1, "Song (edit)", artist="Band feat. Guest")
    b = Track(2, "Song", artist="BAND")
    assert track_key(a) == track_key(b)
