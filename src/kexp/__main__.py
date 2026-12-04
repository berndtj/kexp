"""Entry point: `python -m kexp` or the `kexp` console script."""

import argparse
import logging
import sys

from kexp import __version__


def main() -> int:
    parser = argparse.ArgumentParser(
        prog="kexp", description="KEXP 90.3 FM radio player for the system tray"
    )
    parser.add_argument("--version", action="version", version=f"%(prog)s {__version__}")
    parser.add_argument("-p", "--play", action="store_true", help="start playing immediately")
    parser.add_argument("-w", "--window", action="store_true", help="open the Now Playing window")
    parser.add_argument("-v", "--verbose", action="store_true", help="enable debug logging")
    args = parser.parse_args()

    logging.basicConfig(
        level=logging.DEBUG if args.verbose else logging.INFO,
        format="%(asctime)s %(levelname)s %(name)s: %(message)s",
    )

    # Imported here so --help/--version work without a display or Qt installed.
    from kexp.app import run

    return run(sys.argv[:1], play=args.play, show_window=args.window)


if __name__ == "__main__":
    sys.exit(main())
