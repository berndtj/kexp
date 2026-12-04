"""User settings persisted as JSON under $XDG_CONFIG_HOME/kexp/."""

import json
import logging
import os
from dataclasses import asdict, dataclass, field, fields
from pathlib import Path

from kexp import APP_ID

log = logging.getLogger(__name__)


def config_dir() -> Path:
    base = os.environ.get("XDG_CONFIG_HOME") or Path.home() / ".config"
    return Path(base) / APP_ID


def cache_dir() -> Path:
    base = os.environ.get("XDG_CACHE_HOME") or Path.home() / ".cache"
    return Path(base) / APP_ID


@dataclass
class Config:
    quality: str = "high"  # key into kexp.player.STREAMS
    volume: int = 80  # 0-100
    muted: bool = False
    autoplay: bool = False  # start playing when the app launches
    animate_icon: bool = True  # tray bars move with the music
    notifications: bool = True
    sound: str = "normal"  # key into kexp.player.SOUNDS
    leveling: bool = True  # even out loudness between live and archive
    output: str = ""  # audio output device key; "" = system default
    path: Path = field(default_factory=lambda: config_dir() / "config.json", repr=False)

    @classmethod
    def load(cls, path: Path | None = None) -> "Config":
        path = path or config_dir() / "config.json"
        known = {f.name for f in fields(cls)} - {"path"}
        try:
            data = json.loads(path.read_text())
        except FileNotFoundError:
            data = {}
        except (OSError, json.JSONDecodeError) as exc:
            log.warning("ignoring unreadable config %s: %s", path, exc)
            data = {}
        return cls(**{k: v for k, v in data.items() if k in known}, path=path)

    def update(self, **changes) -> None:
        """Set fields and save, skipping the write when nothing changed."""
        if any(getattr(self, k) != v for k, v in changes.items()):
            for key, value in changes.items():
                setattr(self, key, value)
            self.save()

    def save(self) -> None:
        data = {k: v for k, v in asdict(self).items() if k != "path"}
        self.path.parent.mkdir(parents=True, exist_ok=True)
        tmp = self.path.with_suffix(".tmp")
        tmp.write_text(json.dumps(data, indent=2) + "\n")
        tmp.replace(self.path)
