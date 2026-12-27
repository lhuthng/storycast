#!/usr/bin/env bash
# Install bm for the join token's release and join the conductor as a worker.
set -euo pipefail

usage() {
  cat <<'EOF'
usage: install-worker.sh <token> [--name <name>] [--with-mix] [--service] [--root <dir>]

  --name <name>   the worker name (default: hostname)
  --with-mix      install ffmpeg and sox when missing (brew / apt-get)
  --service       install a user service (systemd --user or launchd LaunchAgent)
  --root <dir>    the worker root (default: ~/.bm-worker)
EOF
}

if [[ $# -lt 1 ]]; then
  usage >&2
  exit 2
fi

TOKEN="$1"
shift
NAME="$(hostname 2>/dev/null || echo worker)"
ROOT="${BM_ROOT:-$HOME/.bm-worker}"
WITH_MIX=0
SERVICE=0

while [[ $# -gt 0 ]]; do
  case "$1" in
    --name) NAME="${2:?--name wants a value}"; shift 2 ;;
    --root) ROOT="${2:?--root wants a value}"; shift 2 ;;
    --with-mix) WITH_MIX=1; shift ;;
    --service) SERVICE=1; shift ;;
    -h|--help) usage; exit 0 ;;
    *) echo "unknown argument: $1" >&2; usage >&2; exit 2 ;;
  esac
done

decode_token() {
  local body
  body="$(printf '%s' "$1" | tr '_-' '/+')"
  while (( ${#body} % 4 != 0 )); do
    body="$body="
  done
  if printf '%s' "$body" | base64 -d >/dev/null 2>&1; then
    printf '%s' "$body" | base64 -d
  else
    printf '%s' "$body" | base64 -D
  fi
}

json_field() {
  printf '%s' "$JSON" | sed -n "s/.*\"$1\"[[:space:]]*:[[:space:]]*\"\([^\"]*\)\".*/\1/p"
}

JSON="$(decode_token "$TOKEN")"
TAG="$(json_field tag)"
REPO="$(json_field repo)"
[[ -n "$REPO" ]] || REPO="lhuthng/storycast"
if [[ -z "$TAG" || "$TAG" == "latest" ]]; then
  BASE="https://github.com/${REPO}/releases/latest/download"
else
  BASE="https://github.com/${REPO}/releases/download/${TAG}"
fi

OS="$(uname -s)"
ARCH="$(uname -m)"
case "$OS:$ARCH" in
  Darwin:arm64) TARGET="darwin-arm64" ;;
  Linux:x86_64|Linux:amd64) TARGET="linux-x86_64" ;;
  Linux:aarch64|Linux:arm64) TARGET="linux-arm64" ;;
  *) echo "unsupported platform: $OS $ARCH" >&2; exit 1 ;;
esac

ASSET="bm-${TARGET}.tar.gz"
TMP="$(mktemp -d)"
trap 'rm -rf "$TMP"' EXIT

fetch() {
  if command -v curl >/dev/null 2>&1; then
    curl -fsSL "$1" -o "$2"
  else
    wget -qO "$2" "$1"
  fi
}

echo "downloading $ASSET from $REPO ($TAG)"
fetch "${BASE}/${ASSET}" "${TMP}/${ASSET}"
fetch "${BASE}/SHA256SUMS" "${TMP}/SHA256SUMS"

if command -v sha256sum >/dev/null 2>&1; then
  GOT="$(sha256sum "${TMP}/${ASSET}" | awk '{print $1}')"
else
  GOT="$(shasum -a 256 "${TMP}/${ASSET}" | awk '{print $1}')"
fi
WANT="$(awk -v f="$ASSET" '$2 == f || $2 == "*" f {print $1}' "${TMP}/SHA256SUMS" | head -n 1)"
if [[ -z "$WANT" ]]; then
  echo "SHA256SUMS has no entry for $ASSET" >&2
  exit 1
fi
if [[ "$GOT" != "$WANT" ]]; then
  echo "checksum mismatch for $ASSET: got $GOT, want $WANT" >&2
  exit 1
fi

tar -xzf "${TMP}/${ASSET}" -C "$TMP"
mkdir -p "$HOME/.local/bin"
install -m 755 "${TMP}/bm" "$HOME/.local/bin/bm"
BIN="$HOME/.local/bin/bm"
echo "installed bm at $BIN"

if [[ "$WITH_MIX" == 1 ]]; then
  if [[ "$OS" == "Darwin" ]]; then
    if command -v brew >/dev/null 2>&1; then
      command -v ffmpeg >/dev/null 2>&1 || brew install ffmpeg
      command -v sox >/dev/null 2>&1 || brew install sox
    else
      echo "brew is missing; install ffmpeg and sox by hand" >&2
    fi
  else
    MISSING=()
    command -v ffmpeg >/dev/null 2>&1 || MISSING+=(ffmpeg)
    command -v sox >/dev/null 2>&1 || MISSING+=(sox)
    if [[ ${#MISSING[@]} -gt 0 ]]; then
      if command -v apt-get >/dev/null 2>&1; then
        sudo apt-get update
        sudo apt-get install -y "${MISSING[@]}"
      else
        echo "apt-get is missing; install ${MISSING[*]} by hand" >&2
      fi
    fi
  fi
fi

JOIN_ARGS=(--root "$ROOT" worker join "$TOKEN" --name "$NAME")

if [[ "$SERVICE" == 1 ]]; then
  if [[ "$OS" == "Darwin" ]]; then
    PLIST="$HOME/Library/LaunchAgents/com.storycast.bm-worker.plist"
    mkdir -p "$(dirname "$PLIST")"
    cat > "$PLIST" <<EOF
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>Label</key><string>com.storycast.bm-worker</string>
  <key>ProgramArguments</key>
  <array>
    <string>${BIN}</string>
    <string>--root</string><string>${ROOT}</string>
    <string>worker</string><string>join</string><string>${TOKEN}</string>
    <string>--name</string><string>${NAME}</string>
  </array>
  <key>RunAtLoad</key><true/>
  <key>KeepAlive</key><true/>
  <key>StandardOutPath</key><string>${ROOT}/worker.log</string>
  <key>StandardErrorPath</key><string>${ROOT}/worker.log</string>
</dict>
</plist>
EOF
    mkdir -p "$ROOT"
    launchctl unload "$PLIST" >/dev/null 2>&1 || true
    launchctl load -w "$PLIST"
    echo "installed LaunchAgent $PLIST"
  else
    UNIT_DIR="$HOME/.config/systemd/user"
    UNIT="$UNIT_DIR/bm-worker.service"
    mkdir -p "$UNIT_DIR" "$ROOT"
    cat > "$UNIT" <<EOF
[Unit]
Description=storycast bm worker
After=network-online.target

[Service]
ExecStart=${BIN} --root "${ROOT}" worker join "${TOKEN}" --name "${NAME}"
Restart=always
RestartSec=5

[Install]
WantedBy=default.target
EOF
    systemctl --user daemon-reload
    systemctl --user enable --now bm-worker
    loginctl enable-linger "$USER" >/dev/null 2>&1 || true
    echo "installed user service $UNIT"
  fi
  exit 0
fi

echo "joining conductor as $NAME"
exec "$BIN" "${JOIN_ARGS[@]}"
