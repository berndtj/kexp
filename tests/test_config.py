from kexp.config import Config


def test_defaults_when_missing(tmp_path):
    cfg = Config.load(tmp_path / "config.json")
    assert cfg.quality == "high"
    assert cfg.volume == 80
    assert cfg.autoplay is False


def test_round_trip(tmp_path):
    path = tmp_path / "sub" / "config.json"
    cfg = Config.load(path)
    cfg.volume = 25
    cfg.save()
    assert Config.load(path).volume == 25


def test_ignores_unknown_and_corrupt(tmp_path):
    path = tmp_path / "config.json"
    path.write_text('{"volume": 50, "bogus": 1}')
    assert Config.load(path).volume == 50
    path.write_text("not json")
    assert Config.load(path).volume == 80
