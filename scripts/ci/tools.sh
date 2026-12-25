#!/bin/sh
# Install the pinned tools the CI gate (make ci) runs, into .tools/ in this
# checkout. Nothing global, nothing unpinned:
#   .tools/venv  ruff, mypy, pip-audit, zizmor from scripts/ci/requirements-tools.txt
#                (exact versions, every file checked against its SHA-256)
#   .tools/bin   gitleaks, actionlint, cargo-deny release binaries, each
#                checked against the SHA-256 below before it is unpacked
# Re-running is cheap: a stamp per tool skips what is already in place.
# Windows x64 (Git Bash), macOS arm64 and Linux x64.
set -eu

# No argument retains the full setup for direct callers.
tool=${1-all}
case "$tool" in
  all|python|gitleaks|actionlint|cargo-deny) ;;
  *) echo "tools.sh: unknown tool: $tool" >&2; exit 2 ;;
esac
if [ "$#" -gt 1 ]; then
  echo "usage: tools.sh [all|python|gitleaks|actionlint|cargo-deny]" >&2
  exit 2
fi

ROOT=$(CDPATH='' cd -- "$(dirname -- "$0")/../.." && pwd)
TOOLS="$ROOT/.tools"
BIN="$TOOLS/bin"
CACHE="$TOOLS/cache"
mkdir -p "$BIN" "$CACHE"

GITLEAKS_VERSION=8.30.1
ACTIONLINT_VERSION=1.7.12
CARGO_DENY_VERSION=0.22.1

VENV_BIN=bin
EXE=
case "$(uname -s)-$(uname -m)" in
  MINGW*-x86_64|MSYS*-x86_64)
    VENV_BIN=Scripts
    EXE=.exe
    GITLEAKS_ASSET="gitleaks_${GITLEAKS_VERSION}_windows_x64.zip"
    GITLEAKS_SHA=d29144deff3a68aa93ced33dddf84b7fdc26070add4aa0f4513094c8332afc4e
    ACTIONLINT_ASSET="actionlint_${ACTIONLINT_VERSION}_windows_amd64.zip"
    ACTIONLINT_SHA=6e7241b51e6817ea6a047693d8e6fed13b31819c9a0dd6c5a726e1592d22f6e9
    DENY_TRIPLE=x86_64-pc-windows-msvc
    DENY_SHA=b8d7e473f54c328cc528ef8aea221c40b5ccac3d63844aa056f86ed0886800a2
    ;;

  Darwin-arm64)
    GITLEAKS_ASSET="gitleaks_${GITLEAKS_VERSION}_darwin_arm64.tar.gz"
    GITLEAKS_SHA=b40ab0ae55c505963e365f271a8d3846efbc170aa17f2607f13df610a9aeb6a5
    ACTIONLINT_ASSET="actionlint_${ACTIONLINT_VERSION}_darwin_arm64.tar.gz"
    ACTIONLINT_SHA=aba9ced2dee8d27fecca3dc7feb1a7f9a52caefa1eb46f3271ea66b6e0e6953f
    DENY_TRIPLE=aarch64-apple-darwin
    DENY_SHA=2afa2d672d2b2ee012835528d0c2acb73693ee973a8dc377db0e09d7d8dee9a2
    ;;
  Linux-x86_64)
    GITLEAKS_ASSET="gitleaks_${GITLEAKS_VERSION}_linux_x64.tar.gz"
    GITLEAKS_SHA=551f6fc83ea457d62a0d98237cbad105af8d557003051f41f3e7ca7b3f2470eb
    ACTIONLINT_ASSET="actionlint_${ACTIONLINT_VERSION}_linux_amd64.tar.gz"
    ACTIONLINT_SHA=8aca8db96f1b94770f1b0d72b6dddcb1ebb8123cb3712530b08cc387b349a3d8
    DENY_TRIPLE=x86_64-unknown-linux-musl
    DENY_SHA=13f7e825e9cb811c2f8de63f29b0f45851dfb53004029f0f2501af524728364d
    ;;
  *)
    echo "tools.sh: no pinned binaries for $(uname -s) $(uname -m) (Windows x64, macOS arm64 and Linux x64 only)" >&2
    exit 2
    ;;
esac

sha256_of() {
  if command -v sha256sum >/dev/null 2>&1; then sha256sum "$1" | cut -d' ' -f1; else shasum -a 256 "$1" | cut -d' ' -f1; fi
}

# fetch <url> <sha256> <file in cache>
fetch() {
  dst="$CACHE/$3"
  if [ ! -f "$dst" ] || [ "$(sha256_of "$dst")" != "$2" ]; then
    curl --fail --location --proto '=https' --silent --show-error -o "$dst.part" "$1"
    mv "$dst.part" "$dst"
  fi
  got=$(sha256_of "$dst")
  if [ "$got" != "$2" ]; then
    rm -f "$dst"
    echo "tools.sh: SHA-256 mismatch for $3 (got $got, want $2)" >&2
    exit 1
  fi
}

# binary <name> <version> <url> <sha256> <path of the binary inside the archive>
binary() {
  if [ "$tool" != all ] && [ "$tool" != "$1" ]; then return 0; fi
  stamp="$BIN/.$1-$2"
  if [ -x "$BIN/$1$EXE" ] && [ -f "$stamp" ]; then return 0; fi
  archive=$(basename "$3")
  fetch "$3" "$4" "$archive"
  # Different make prerequisites can now run in parallel.
  unpack="$CACHE/unpack-$1"
  rm -rf "$unpack"
  mkdir -p "$unpack"
  case "$archive" in
    *.zip) python -m zipfile -e "$CACHE/$archive" "$unpack" ;;
    *) tar -xzf "$CACHE/$archive" -C "$unpack" "$5$EXE" ;;
  esac
  mv "$unpack/$5$EXE" "$BIN/$1$EXE"
  chmod 0755 "$BIN/$1$EXE"
  rm -rf "$unpack" "$BIN/.$1-"*
  touch "$stamp"
  echo "installed $1 $2"
}

binary gitleaks "$GITLEAKS_VERSION" \
  "https://github.com/gitleaks/gitleaks/releases/download/v${GITLEAKS_VERSION}/${GITLEAKS_ASSET}" \
  "$GITLEAKS_SHA" gitleaks
binary actionlint "$ACTIONLINT_VERSION" \
  "https://github.com/rhysd/actionlint/releases/download/v${ACTIONLINT_VERSION}/${ACTIONLINT_ASSET}" \
  "$ACTIONLINT_SHA" actionlint
binary cargo-deny "$CARGO_DENY_VERSION" \
  "https://github.com/EmbarkStudios/cargo-deny/releases/download/${CARGO_DENY_VERSION}/cargo-deny-${CARGO_DENY_VERSION}-${DENY_TRIPLE}.tar.gz" \
  "$DENY_SHA" "cargo-deny-${CARGO_DENY_VERSION}-${DENY_TRIPLE}/cargo-deny"

# Python tools: a venv of their own, hashes required.
if [ "$tool" != all ] && [ "$tool" != python ]; then exit 0; fi
REQS="$ROOT/scripts/ci/requirements-tools.txt"
VENV="$TOOLS/venv"
want=$(sha256_of "$REQS")
if [ ! -x "$VENV/$VENV_BIN/python$EXE" ] || [ "$(cat "$VENV/.reqs-sha256" 2>/dev/null || true)" != "$want" ]; then
  rm -rf "$VENV"
  if command -v uv >/dev/null 2>&1; then
    uv venv --quiet --python ">=3.11" "$VENV"
    uv pip install --quiet --python "$VENV/$VENV_BIN/python$EXE" --require-hashes --no-deps -r "$REQS"
  else
    "${PYTHON:-python3}" -m venv "$VENV"
    "$VENV/$VENV_BIN/python$EXE" -m pip install --quiet --disable-pip-version-check --require-hashes --no-deps -r "$REQS"
  fi
  echo "$want" > "$VENV/.reqs-sha256"
  echo "installed the Python tools in .tools/venv"
fi
