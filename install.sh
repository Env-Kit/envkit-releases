#!/usr/bin/env bash
# EnvKit installer (macOS) - https://github.com/Env-Kit/envkit-releases
#
# EnvKit is a desktop app (Electron), so this drops EnvKit.app into /Applications
# rather than installing a CLI. It downloads the latest release, checks that the app is
# signed by EnvKit's Apple Developer ID team and notarized by Apple, and only then
# installs it, clears the download quarantine and opens it. A download that fails the
# check is never installed.
#
# Usage:
#   Install / update:   curl -fsSL https://raw.githubusercontent.com/Env-Kit/envkit-releases/main/install.sh | bash
#         or:           wget -qO- <same-url> | bash
#   Uninstall:          curl -fsSL <same-url> | bash -s -- --uninstall
#
# Publish: this file lives in the PUBLIC Env-Kit/envkit-releases repo so the raw
# URL above resolves. The private source copy is envkit/install.sh.

set -euo pipefail

# -- Constants ----------------------------------------------------------------
# Fixed on purpose: no environment override (an ENVKIT_REPO in a shell profile or CI
# could point the whole install at someone else's repo; Env-Kit/envkit-releases#266).
REPO="Env-Kit/envkit-releases"
# Apple Developer ID teams that sign EnvKit: Ziad Talaat (96AT2Y44U3, current releases)
# and Emad Mousa (47ZPU8PCQ6, older builds). Same teams as build/designated-requirement.txt.
ALLOWED_TEAMS="96AT2Y44U3 47ZPU8PCQ6"
# A Developer ID Application certificate issued by Apple to one of those teams.
SIGNER_REQ='anchor apple generic and certificate 1[field.1.2.840.113635.100.6.2.6] and certificate leaf[field.1.2.840.113635.100.6.1.13] and (certificate leaf[subject.OU] = "96AT2Y44U3" or certificate leaf[subject.OU] = "47ZPU8PCQ6")'
APP="EnvKit.app"
APPS_DIR="${ENVKIT_APPS_DIR:-/Applications}"
APP_PATH="${APPS_DIR}/${APP}"
DATA_DIR="$HOME/Library/Application Support/EnvKit"
LOG_DIR="$HOME/Library/Logs/EnvKit"

# -- Colors -------------------------------------------------------------------
if [ -t 1 ]; then
  RED='\033[0;31m'; YELLOW='\033[1;33m'; GREEN='\033[0;32m'
  CYAN='\033[0;36m'; BOLD='\033[1m'; RESET='\033[0m'
else
  RED=''; YELLOW=''; GREEN=''; CYAN=''; BOLD=''; RESET=''
fi

info()    { echo -e "  ${CYAN}-->${RESET} $*"; }
success() { echo -e "  ${GREEN}OK${RESET}  $*"; }
warn()    { echo -e "  ${YELLOW}!${RESET}  $*"; }
error()   { echo -e "  ${RED}x${RESET}  $*" >&2; }
die()     { error "$*"; exit 1; }
header()  { echo -e "\n${BOLD}$*${RESET}"; }
ask()     { echo -en "  ${BOLD}?${RESET}  $* [y/N] "; read -r _ans </dev/tty 2>/dev/null || true; [[ "${_ans:-}" =~ ^[Yy]$ ]]; }

# -- Platform detection (macOS / Apple Silicon only) --------------------------
require_macos_arm64() {
  [ "$(uname -s)" = "Darwin" ] || die "EnvKit's installer is for macOS. On Windows, download the .exe from https://github.com/${REPO}/releases/latest"
  case "$(uname -m)" in
    arm64) : ;;
    x86_64)
      # Could still be an M-series under Rosetta - check the hardware.
      if [ "$(sysctl -n hw.optional.arm64 2>/dev/null || echo 0)" = "1" ]; then
        warn "Running under Rosetta; installing the native arm64 build."
      else
        die "EnvKit no longer supports Intel Macs - Apple Silicon (M-series) is required."
      fi
      ;;
    *) die "Unsupported architecture: $(uname -m)" ;;
  esac
}

# -- Download tool ------------------------------------------------------------
_dl() {
  if command -v curl &>/dev/null; then echo curl
  elif command -v wget &>/dev/null; then echo wget
  else die "Neither curl nor wget found."; fi
}

fetch() {
  local url="$1" dest="$2"
  case "$(_dl)" in
    curl) curl -fSL --progress-bar "$url" -o "$dest" ;;
    wget) wget -q --show-progress "$url" -O "$dest" ;;
  esac
}

# -- Latest version via the releases/latest redirect (no API key, not rate-limited) --
latest_version() {
  local url="https://github.com/${REPO}/releases/latest" location
  case "$(_dl)" in
    curl) location="$(curl -fsSLI --stderr /dev/null -H 'User-Agent: envkit-installer' "$url" | grep -i '^location:' | tail -1)" ;;
    wget) location="$(wget -qS --spider --header 'User-Agent: envkit-installer' "$url" 2>&1 | grep -i 'location:' | tail -1)" ;;
  esac
  echo "$location" | sed -E 's|.*/releases/tag/v?([^[:space:]]+).*|\1|' | tr -d '\r'
}

# -- Newest macOS arm64 asset, even when /releases/latest is a Windows-only build --
# We cut Windows and macOS releases independently - a Windows-only release becomes
# /releases/latest with NO mac zip, so resolving the download from there 404s for
# Mac users. Instead, ask the API for the releases list and take the EnvKit-<ver>-arm64.zip
# with the HIGHEST version. The list is not in version order (every release shares one
# created_at, so GitHub sorts by tag text: 0.34.0-beta.9 before 0.34.0-beta.14), so the
# first zip in it is not the newest. The highest version is the new EnvKit, which is what
# a fresh install should get. Drafts are hidden from the unauthenticated API; betas count.
latest_mac_zip_url() {
  local api="https://api.github.com/repos/${REPO}/releases?per_page=100" json
  case "$(_dl)" in
    curl) json="$(curl -fsSL -H 'User-Agent: envkit-installer' -H 'Accept: application/vnd.github+json' "$api" 2>/dev/null || true)" ;;
    wget) json="$(wget -qO- --header 'User-Agent: envkit-installer' --header 'Accept: application/vnd.github+json' "$api" 2>/dev/null || true)" ;;
  esac
  [ -n "$json" ] || return 0
  # One "<sort key> <url>" line per zip; the key is major.minor.patch then the beta number
  # (a release without -beta.N sorts above every beta of the same version).
  echo "$json" \
    | grep -oE '"browser_download_url"[[:space:]]*:[[:space:]]*"[^"]*/EnvKit-[0-9]+\.[0-9]+\.[0-9]+(-beta\.[0-9]+)?-arm64\.zip"' \
    | sed -E 's/.*"(https[^"]+)"$/\1/' | tr -d '\r' \
    | awk '{
        v = $0; sub(/.*\/EnvKit-/, "", v); sub(/-arm64\.zip$/, "", v)
        b = 99999; if (match(v, /-beta\.[0-9]+$/)) { b = substr(v, RSTART + 6) + 0; v = substr(v, 1, RSTART - 1) }
        split(v, p, ".")
        printf "%06d%06d%06d%06d %s\n", p[1], p[2], p[3], b, $0
      }' \
    | sort -r | head -n1 | cut -d' ' -f2
}

# -- Verify the downloaded app before anything is installed or un-quarantined --
# 1. the signature is intact (every nested binary, strict), 2. the signer is a Developer
# ID Application certificate of one of EnvKit's teams, 3. Gatekeeper accepts it as a
# notarized Developer ID app (the release's app is notarized and stapled).
verify_app() {
  local app="$1" team assess
  command -v codesign &>/dev/null || die "codesign not found; can't verify the download. Install EnvKit from the .dmg instead: https://github.com/${REPO}/releases/latest"
  # Extended attributes are not part of the signature, but --strict refuses Finder
  # detritus (com.apple.FinderInfo, resource forks) on the bundle. Clear them on this
  # temporary copy; the code itself is what gets checked below.
  xattr -cr "$app" 2>/dev/null || true
  codesign --verify --deep --strict "$app" 2>/dev/null \
    || die "The downloaded EnvKit.app has no valid code signature. Not installing it."
  codesign --verify --strict -R="$SIGNER_REQ" "$app" 2>/dev/null \
    || die "The downloaded EnvKit.app is not signed by EnvKit's Apple Developer ID. Not installing it."
  team="$(codesign -dv "$app" 2>&1 | sed -n 's/^TeamIdentifier=//p' | head -n1)"
  case " $ALLOWED_TEAMS " in
    *" $team "*) [ -n "$team" ] || die "The downloaded EnvKit.app has no signing team. Not installing it." ;;
    *) die "The downloaded EnvKit.app is signed by team '${team}', not EnvKit's. Not installing it." ;;
  esac
  assess="$(spctl -a -t exec -vv "$app" 2>&1 || true)"
  printf '%s\n' "$assess" | grep -q '^source=Notarized Developer ID' \
    || die "Gatekeeper does not accept the downloaded EnvKit.app as notarized (spctl: $(printf '%s' "$assess" | tr '\n' ' ')). Not installing it."
  success "Signature checked: Developer ID team ${team}, notarized by Apple"
}

installed_version() {
  local plist="${APP_PATH}/Contents/Info.plist"
  [ -f "$plist" ] || { echo ""; return; }
  /usr/bin/defaults read "${APP_PATH}/Contents/Info" CFBundleShortVersionString 2>/dev/null || echo ""
}

# -- Install / update ---------------------------------------------------------
cmd_install() {
  header "Installing EnvKit"
  require_macos_arm64

  # Prefer the newest release that actually ships a mac arm64 zip (Windows-only
  # releases don't), and derive the version from that asset. Fall back to the
  # /releases/latest tag only if the API is unreachable (rate-limited/offline).
  local url asset version
  url="$(latest_mac_zip_url)"
  if [ -n "$url" ]; then
    asset="${url##*/}"                                              # EnvKit-<ver>-arm64.zip
    version="$(echo "$asset" | sed -E 's/^EnvKit-(.+)-arm64\.zip$/\1/')"
  else
    warn "Couldn't query the releases API; falling back to /releases/latest."
    version="$(latest_version)"
    [ -n "$version" ] || die "Could not resolve a macOS release. Check https://github.com/${REPO}/releases"
    asset="EnvKit-${version}-arm64.zip"
    url="https://github.com/${REPO}/releases/download/v${version}/${asset}"
  fi

  local current; current="$(installed_version)"
  if [ -n "$current" ] && [ "$current" = "$version" ]; then
    success "EnvKit v${version} is already installed and up to date."
    if ask "Reinstall anyway?"; then : ; else exit 0; fi
  fi

  # electron-builder emits EnvKit-<ver>-arm64.zip (what the auto-updater uses); the
  # zip extracts straight to EnvKit.app with no hdiutil mounting.
  local tmp; tmp="$(mktemp -d)"
  # Double-quoted so $tmp expands NOW (while still in scope) into a literal
  # path baked into the trap command - a single-quoted trap defers the lookup
  # to EXIT time, by which point this function (and its `local tmp`) has
  # already returned, so $tmp is unset under `set -u` ("unbound variable").
  trap "rm -rf '$tmp'" EXIT

  info "Downloading ${asset} ..."
  fetch "$url" "${tmp}/${asset}" || die "Download failed: ${url}"

  info "Extracting ..."
  # ditto preserves the app bundle + code signature better than unzip.
  ditto -x -k "${tmp}/${asset}" "${tmp}/extracted" 2>/dev/null || unzip -q "${tmp}/${asset}" -d "${tmp}/extracted"
  [ -d "${tmp}/extracted/${APP}" ] || die "Archive did not contain ${APP}"

  info "Checking the signature ..."
  verify_app "${tmp}/extracted/${APP}"

  if [ -d "$APP_PATH" ]; then
    info "Removing the previous ${APP} ..."
    rm -rf "$APP_PATH" 2>/dev/null || sudo rm -rf "$APP_PATH"
  fi

  info "Installing to ${APPS_DIR} ..."
  if ! ditto "${tmp}/extracted/${APP}" "$APP_PATH" 2>/dev/null; then
    sudo ditto "${tmp}/extracted/${APP}" "$APP_PATH"
  fi

  # Check the copy that will actually run, not just the temporary one: the signature
  # must still be intact after the copy into ${APPS_DIR}. A failure removes it.
  if ! codesign --verify --deep --strict "$APP_PATH" 2>/dev/null; then
    rm -rf "$APP_PATH" 2>/dev/null || sudo rm -rf "$APP_PATH"
    die "The installed ${APP_PATH} failed the signature check after copying, so it was removed. Install EnvKit from the .dmg instead: https://github.com/${REPO}/releases/latest"
  fi

  # Verified above (Developer ID team + notarized), so the quarantine flag adds no
  # check; clear it so the first launch doesn't show the "downloaded from the
  # internet" prompt.
  xattr -dr com.apple.quarantine "$APP_PATH" 2>/dev/null || true

  # Install-source note for the app's first launch, one line `script-sh[,campaign]`
  # (campaign from $ENVKIT_CAMPAIGN). It goes in the app's data dir - lowercase
  # `envkit`, not Electron's `EnvKit` userData above. Best-effort: never fails the install.
  local source_line="script-sh" campaign="${ENVKIT_CAMPAIGN:-}"
  local app_data="$HOME/Library/Application Support/envkit"
  if [ -n "$campaign" ] && printf '%s' "$campaign" | grep -Eq '^[a-z0-9][a-z0-9_-]{0,63}$'; then
    source_line="$source_line,$campaign"
  fi
  { mkdir -p "$app_data" && printf '%s\n' "$source_line" > "$app_data/install-source.txt"; } 2>/dev/null || true

  success "Installed EnvKit v${version} -> ${APP_PATH}"
  info "Launching ..."
  open "$APP_PATH" || true
  echo ""
  echo -e "  ${CYAN}*${RESET}  A GitHub star helps others find EnvKit: https://github.com/${REPO}"
}

# -- Uninstall ----------------------------------------------------------------
cmd_uninstall() {
  header "Uninstalling EnvKit"

  osascript -e 'quit app "EnvKit"' 2>/dev/null || true

  if [ -d "$APP_PATH" ]; then
    rm -rf "$APP_PATH" 2>/dev/null || sudo rm -rf "$APP_PATH"
    success "Removed ${APP_PATH}"
  else
    info "No app at ${APP_PATH}"
  fi

  warn "EnvKit's privileged helper, the /etc/resolver/test entry, and /etc/hosts lines"
  warn "are set up with admin rights - remove them from inside the app (Settings) BEFORE"
  warn "deleting it, or clean up manually. This script does not touch them (needs sudo)."

  if ask "Also remove EnvKit data + logs? (${DATA_DIR})"; then
    rm -rf "$DATA_DIR" "$LOG_DIR" 2>/dev/null || true
    # Some early builds used a lowercased dir.
    rm -rf "$HOME/Library/Application Support/envkit" "$HOME/Library/Logs/envkit" 2>/dev/null || true
    success "Removed data and logs"
  else
    info "Data kept at ${DATA_DIR}"
  fi

  success "EnvKit uninstalled"
}

# -- Entry point --------------------------------------------------------------
main() {
  echo -e "${BOLD}"
  echo "  EnvKit - local web-dev stack for macOS"
  echo -e "${RESET}  https://github.com/${REPO}\n"

  case "${1:-install}" in
    --update|-u|update)    cmd_install ;;
    --uninstall|uninstall) cmd_uninstall ;;
    --install|install|"")  cmd_install ;;
    --help|-h)
      echo "Usage: install.sh [--update | --uninstall]"
      echo "  (no args)     Install or update EnvKit (latest arm64 release)"
      echo "  --update      Same as install - fetch the latest"
      echo "  --uninstall   Remove EnvKit (asks about data)"
      ;;
    *) die "Unknown option: $1 (try --help)" ;;
  esac
}

# Run main when executed or piped to bash, not when sourced.
set +u
_src="${BASH_SOURCE[0]:-}"
set -u
if [[ -z "$_src" || "$_src" == "$0" ]]; then
  main "$@"
fi
unset _src
