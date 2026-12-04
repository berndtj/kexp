#!/usr/bin/env bash
# Build (and optionally install) the KEXP pacman package on CachyOS / Arch.
#   ./packaging/arch/build.sh            build only -> packaging/arch/kexp-*.pkg.tar.zst
#   ./packaging/arch/build.sh --install  build, then install with pacman
set -euo pipefail
cd "$(dirname "$0")"

args=(--syncdeps --cleanbuild --force)   # --syncdeps installs missing deps via sudo pacman
[[ "${1:-}" == "--install" ]] && args+=(--install)

makepkg "${args[@]}"
ls -1 ./*.pkg.tar.*
