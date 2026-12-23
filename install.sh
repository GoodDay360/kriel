#!/usr/bin/env bash
# Install a locally built/downloaded Kriel single-file binary on Linux or macOS.
#
# No network access is used. Existing configuration and data are preserved.
# Compatible with bash 3.2+ (macOS system bash) and Linux bash.
set -euo pipefail

PROG="$(basename "$0")"
SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" >/dev/null 2>&1 && pwd)"
OS_NAME="$(uname -s)"

usage() {
  cat <<EOF
Usage: $PROG <path-to-kriel-binary> [install-dir] [env-template]

Copies the Kriel binary to an install directory and prepares config and service files.

Arguments:
  path-to-kriel-binary   Path to the kriel binary to install (required).
  install-dir            Install directory. Default: \$KRIEL_INSTALL_DIR if set,
                         otherwise /opt/kriel.
  env-template           Path to backend/.env.template. If omitted it is looked up in
                         ./backend/, next to this script, and next to the binary.

What it does:
  - installs <install-dir>/kriel (mode 755)
  - creates <install-dir>/.env (mode 600) from the env template if missing
  - on Linux: creates <install-dir>/kriel-data and copies kriel.service
  - on macOS: copies com.kriel.kriel.plist and tries to create /usr/local/var/log
  - prints the next steps (edit .env, firewall, service install)
EOF
}

die() {
  echo "error: $*" >&2
  exit 1
}

if [[ "${1:-}" == "-h" || "${1:-}" == "--help" ]]; then
  usage
  exit 0
fi

if [[ $# -lt 1 || $# -gt 3 ]]; then
  usage >&2
  exit 2
fi

BIN_SRC="$1"
INSTALL_DIR="${2:-${KRIEL_INSTALL_DIR:-/opt/kriel}}"
TEMPLATE_ARG="${3:-}"

[[ -f "$BIN_SRC" ]] || die "binary not found: $BIN_SRC"
[[ -r "$BIN_SRC" ]] || die "binary is not readable: $BIN_SRC"
[[ -n "$INSTALL_DIR" ]] || die "install directory must not be empty"

# Resolve the source binary without requiring it to be executable yet.
BIN_DIR="$(cd "$(dirname "$BIN_SRC")" >/dev/null 2>&1 && pwd)"
BIN_SRC_ABS="$BIN_DIR/$(basename "$BIN_SRC")"

if ! mkdir -p "$INSTALL_DIR" 2>/dev/null; then
  die "cannot create install directory $INSTALL_DIR (try running with sudo)"
fi
INSTALL_DIR_ABS="$(cd "$INSTALL_DIR" >/dev/null 2>&1 && pwd)"
[[ -w "$INSTALL_DIR_ABS" ]] || die "install directory $INSTALL_DIR_ABS is not writable (try running with sudo)"

# --- Binary ---------------------------------------------------------------
BIN_DEST="$INSTALL_DIR_ABS/kriel"
if [[ "$BIN_SRC_ABS" != "$BIN_DEST" ]]; then
  TMP_DEST="$BIN_DEST.tmp.$$"
  cp "$BIN_SRC_ABS" "$TMP_DEST"
  chmod 755 "$TMP_DEST"
  mv -f "$TMP_DEST" "$BIN_DEST"
  echo "Installed $BIN_DEST"
else
  chmod 755 "$BIN_DEST"
  echo "Binary already at $BIN_DEST"
fi

# --- Configuration --------------------------------------------------------
find_template() {
  local explicit="$1"
  local candidate
  if [[ -n "$explicit" ]]; then
    if [[ -f "$explicit" ]]; then
      printf '%s\n' "$explicit"
      return 0
    fi
    echo "error: env template not found: $explicit" >&2
    return 1
  fi
  for candidate in \
    "$SCRIPT_DIR/backend/.env.template" \
    "$BIN_DIR/../backend/.env.template" \
    "$BIN_DIR/backend/.env.template" \
    "$PWD/backend/.env.template" \
    "$SCRIPT_DIR/.env.template" \
    "$BIN_DIR/.env.template" \
    "$INSTALL_DIR_ABS/.env.template" \
    "$PWD/.env.template"; do
    if [[ -f "$candidate" ]]; then
      printf '%s\n' "$candidate"
      return 0
    fi
  done
  return 1
}

ENV_DEST="$INSTALL_DIR_ABS/.env"
if [[ -f "$ENV_DEST" ]]; then
  chmod 600 "$ENV_DEST" 2>/dev/null || true
  echo "Keeping existing $ENV_DEST"
else
  if ! TEMPLATE_SRC="$(find_template "$TEMPLATE_ARG")"; then
    die "could not find backend/.env.template; pass its path as the third argument: $PROG <binary> $INSTALL_DIR <repo>/backend/.env.template"
  fi
  cp "$TEMPLATE_SRC" "$ENV_DEST"
  chmod 600 "$ENV_DEST"
  echo "Created $ENV_DEST from $TEMPLATE_SRC (mode 600)"
fi

# --- Service file and platform bits ---------------------------------------
case "$OS_NAME" in
  Linux)
    # Matches platform default when /var/lib/kriel does not exist: <binary dir>/kriel-data.
    mkdir -p "$INSTALL_DIR_ABS/kriel-data"
    if [[ -f "$SCRIPT_DIR/kriel.service" ]]; then
      cp "$SCRIPT_DIR/kriel.service" "$INSTALL_DIR_ABS/kriel.service"
      chmod 644 "$INSTALL_DIR_ABS/kriel.service"
      echo "Copied kriel.service to $INSTALL_DIR_ABS/kriel.service"
    else
      echo "note: kriel.service not found next to $PROG; skipped copying the systemd unit"
    fi
    ;;
  Darwin)
    # Convenience folder for KRIEL_DATA_DIR=/opt/kriel/kriel-data in a LaunchDaemon.
    mkdir -p "$INSTALL_DIR_ABS/kriel-data"
    if [[ -f "$SCRIPT_DIR/com.kriel.kriel.plist" ]]; then
      cp "$SCRIPT_DIR/com.kriel.kriel.plist" "$INSTALL_DIR_ABS/com.kriel.kriel.plist"
      chmod 644 "$INSTALL_DIR_ABS/com.kriel.kriel.plist"
      echo "Copied com.kriel.kriel.plist to $INSTALL_DIR_ABS/com.kriel.kriel.plist"
    else
      echo "note: com.kriel.kriel.plist not found next to $PROG; skipped copying the launchd plist"
    fi
    # The plist logs to /usr/local/var/log/kriel.log.
    if ! mkdir -p /usr/local/var/log 2>/dev/null; then
      echo "note: could not create /usr/local/var/log; run: sudo mkdir -p /usr/local/var/log"
    fi
    ;;
  *)
    echo "note: unsupported OS '$OS_NAME'; installed the binary and .env only"
    ;;
esac

if [[ "$INSTALL_DIR_ABS" != "/opt/kriel" ]]; then
  echo "note: kriel.service / com.kriel.kriel.plist reference /opt/kriel; update their paths to $INSTALL_DIR_ABS before installing them"
fi

echo
echo "Kriel installed in $INSTALL_DIR_ABS"
echo
echo "Next steps:"
echo "  1. Edit $ENV_DEST (review KRIEL_SERVER_HOST/KRIEL_SERVER_PORT and port ranges;"
echo "     optionally set KRIEL_ADMIN_PASSWORD for the first run)."
echo "  2. Try it in the foreground:"
echo "       $BIN_DEST"
echo "     Then open http://127.0.0.1:8080 (or tunnel it over SSH)."
echo "  3. Open the public app port range once in your firewall if apps should be reachable"
echo "     (default range 4000-4099; Kriel never changes firewall rules itself):"

case "$OS_NAME" in
  Linux)
    echo "       sudo ufw allow 4000:4099/tcp"
    echo "       # firewalld: sudo firewall-cmd --permanent --add-port=4000-4099/tcp && sudo firewall-cmd --reload"
    echo "  4. Install as a systemd service (runs as user 'kriel'):"
    echo "       sudo useradd --system --user-group --home-dir $INSTALL_DIR_ABS --shell /usr/sbin/nologin kriel"
    echo "       sudo chown -R kriel:kriel $INSTALL_DIR_ABS"
    echo "       sudo cp $INSTALL_DIR_ABS/kriel.service /etc/systemd/system/kriel.service"
    echo "       sudo systemctl daemon-reload"
    echo "       sudo systemctl enable --now kriel.service"
    echo "       journalctl -u kriel -f"
    echo "     (For the data folder to default to /var/lib/kriel, also run:"
    echo "       sudo mkdir -p /var/lib/kriel && sudo chown kriel:kriel /var/lib/kriel)"
    ;;
  Darwin)
    echo "       # macOS has no ufw; the Application Firewall prompts when a port is bound."
    echo "  4. Install as a LaunchDaemon (system-wide, runs as root unless you"
    echo "     uncomment UserName/GroupName in the plist):"
    echo "       sudo cp $INSTALL_DIR_ABS/com.kriel.kriel.plist /Library/LaunchDaemons/com.kriel.kriel.plist"
    echo "       sudo chown root:wheel /Library/LaunchDaemons/com.kriel.kriel.plist"
    echo "       sudo chmod 644 /Library/LaunchDaemons/com.kriel.kriel.plist"
    echo "       sudo launchctl bootstrap system /Library/LaunchDaemons/com.kriel.kriel.plist"
    echo "     Logs: /usr/local/var/log/kriel.log"
    echo "     Stop: sudo launchctl bootout system /Library/LaunchDaemons/com.kriel.kriel.plist"
    echo "     As root, the default data dir would be under /var/root; consider setting"
    echo "     KRIEL_DATA_DIR in $ENV_DEST (for example $INSTALL_DIR_ABS/kriel-data)."
    echo "     If macOS quarantined a downloaded binary, clear it with:"
    echo "       xattr -d com.apple.quarantine $BIN_DEST"
    ;;
  *)
    echo "  4. Run $BIN_DEST under your process supervisor of choice."
    ;;
esac
