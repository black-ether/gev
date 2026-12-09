#!/bin/sh
# gev local installer (A9.1a, follow-up hardened) — Linux and macOS.
#
#   install.sh [--stable | --dev] [--from DIR] [--install-dir DIR]
#
# Layout (deliberate, so bare `gev` is always the stable install):
#   stable: ~/.local/gev/bin holds gev + rrg + gev-install.toml
#           and is the directory to put on PATH.
#   dev:    ~/.local/gev-dev/libexec holds gev + rrg +
#           gev-install.toml (NOT a PATH directory);
#           ~/.local/gev-dev/bin holds only the `gev-dev`
#           launcher script. There is no development `gev`
#           executable on PATH to compete with the stable one,
#           regardless of installation order.
#
# Editor registration always runs with GEV_CONFIG_DIR set
# explicitly to the channel's own configuration root, so an
# ambient GEV_CONFIG_DIR in the caller's environment can never
# redirect a registration. The caller's GEV_CONFIG_DIR (set or
# unset) is restored on exit. Registration failure aborts the
# install: previous binaries and the previous editor registration
# are restored where they existed, and gev-install.toml is only
# written after registration succeeds.
set -eu

CHANNEL=""
FROM=""
INSTALL_DIR=""

while [ $# -gt 0 ]; do
    case "$1" in
        --stable) CHANNEL=stable ;;
        --dev) CHANNEL=dev ;;
        --from) FROM=$2; shift ;;
        --install-dir) INSTALL_DIR=$2; shift ;;
        *) echo "install.sh: unknown argument: $1" >&2; exit 2 ;;
    esac
    shift
done

# Preserve the caller's GEV_CONFIG_DIR exactly (value and
# set-ness) and restore it however this script exits.
if [ "${GEV_CONFIG_DIR+set}" = set ]; then
    SAVED_CONFIG_DIR=$GEV_CONFIG_DIR
    restore_env() { GEV_CONFIG_DIR=$SAVED_CONFIG_DIR; export GEV_CONFIG_DIR; }
else
    restore_env() { unset GEV_CONFIG_DIR; }
fi
trap restore_env EXIT

# TOML basic-string escaping for path values (backslash and
# double quote; other bytes, including non-ASCII UTF-8, pass
# through unchanged, which TOML permits).
toml_escape() {
    printf '%s' "$1" | sed -e 's/\\/\\\\/g' -e 's/"/\\"/g'
}
# POSIX shell single-quote escaping for generated scripts.
sh_escape() {
    printf '%s' "$1" | sed -e "s/'/'\\\\''/g"
}

OS=$(uname -s)
ARCH=$(uname -m)
case "$OS/$ARCH" in
    Linux/x86_64)  TRIPLE=x86_64-unknown-linux-gnu;  EDITOR_FILE=gev-editor ;;
    Linux/aarch64|Linux/arm64) TRIPLE=aarch64-unknown-linux-gnu; EDITOR_FILE=gev-editor ;;
    Darwin/arm64)  TRIPLE=aarch64-apple-darwin;      EDITOR_FILE=gev-editor-macos ;;
    Darwin/x86_64) TRIPLE=x86_64-apple-darwin;       EDITOR_FILE=gev-editor-macos ;;
    *) echo "install.sh: unsupported platform $OS/$ARCH" >&2; exit 1 ;;
esac

SCRIPT_DIR=$(CDPATH= cd -- "$(dirname -- "$0")" && pwd -P)
PKG=""
if [ -f "$SCRIPT_DIR/release.toml" ]; then
    release_field() {
        sed -n "s/^$1 = \"\([a-zA-Z0-9._-]*\)\"$/\1/p" "$SCRIPT_DIR/release.toml"
    }
    PACKAGE_CHANNEL=$(release_field channel)
    case "$PACKAGE_CHANNEL" in
        stable|dev) ;;
        *) echo "install.sh: invalid release channel" >&2; exit 1 ;;
    esac
    if [ -n "$FROM" ] || [ "${CHANNEL:-$PACKAGE_CHANNEL}" != "$PACKAGE_CHANNEL" ]; then
        echo "install.sh: the bundle fixes the source directory and channel ($PACKAGE_CHANNEL)" >&2
        exit 2
    fi
    if [ "$(release_field target)" != "$TRIPLE" ] || [ "$(release_field kind)" != bundle ]; then
        echo "install.sh: expected a bundle for $TRIPLE" >&2
        exit 1
    fi
    CHANNEL=$PACKAGE_CHANNEL
    FROM="$SCRIPT_DIR/bin"
    PKG="$SCRIPT_DIR/extensions/gev-editor"
    EDITOR="$PKG/$EDITOR_FILE"
else
    CHANNEL=${CHANNEL:-stable}
    FROM=${FROM:-$SCRIPT_DIR/../../target/release}
    EDITOR="$FROM/gev-editor"
fi
for bin in "$FROM/gev" "$FROM/rrg" "$EDITOR"; do
    if [ ! -x "$bin" ]; then
        echo "install.sh: $bin not found or not executable" >&2
        exit 1
    fi
done
if [ -n "$PKG" ] && [ ! -f "$PKG/extension.toml" ]; then
    echo "install.sh: bundled editor manifest is missing" >&2
    exit 1
fi
VERSION=$("$FROM/gev" --version)
VERSION=${VERSION#gev }
if [ -n "$PKG" ] && [ "$VERSION" != "$(release_field version)" ]; then
    echo "install.sh: core version does not match release metadata" >&2
    exit 1
fi

# Physical (symlink-resolved) home: the extension installer's
# checked path walk rejects symlinked components, and on macOS
# $HOME and the temp dir both sit behind /var -> /private/var.
# Resolve every path the installer hands to gev.
HOME_PHYS=$(CDPATH= cd -- "$HOME" && pwd -P)
if [ "$CHANNEL" = dev ]; then
    ROOT_DIR=${INSTALL_DIR:-$HOME_PHYS/.local/gev-dev}
    BIN_DIR="$ROOT_DIR/libexec"
    LAUNCHER_DIR="$ROOT_DIR/bin"
    CONFIG_ROOT="$HOME_PHYS/.config/gev-dev"
else
    BIN_DIR=${INSTALL_DIR:-$HOME_PHYS/.local/gev/bin}
    LAUNCHER_DIR=""
    CONFIG_ROOT="$HOME_PHYS/.config/gev"
fi
mkdir -p "$BIN_DIR"
[ -n "$LAUNCHER_DIR" ] && mkdir -p "$LAUNCHER_DIR"
BIN_DIR=$(CDPATH= cd -- "$BIN_DIR" && pwd -P)
[ -n "$LAUNCHER_DIR" ] && LAUNCHER_DIR=$(CDPATH= cd -- "$LAUNCHER_DIR" && pwd -P)

echo "installing gev $VERSION ($TRIPLE, $CHANNEL) into $BIN_DIR"

# Local build staging. Release bundles already contain the editor package.
if [ -z "$PKG" ]; then
    WORK=$(mktemp -d)
    WORK=$(CDPATH= cd -- "$WORK" && pwd -P)
    trap 'rm -rf "$WORK"; restore_env' EXIT
    PKG="$WORK/pkg"
    mkdir -p "$PKG"
    install -m 0755 "$EDITOR" "$PKG/$EDITOR_FILE"
    cat > "$PKG/extension.toml" <<EOF
contract = 1
id = "gev-editor"
version = "$VERSION"

[executables]
$TRIPLE = "$EDITOR_FILE"

[commands]
open = []
new = ["new"]
EOF
fi

GEV_BIN="$BIN_DIR/gev"
# Run a gev command against the channel's configuration root,
# explicitly selected — never the ambient environment's.
channel_gev() {
    GEV_CONFIG_DIR="$CONFIG_ROOT" "$GEV_BIN" "$@"
}

# Back up the previous usable installation so a failed
# registration can be rolled back to it. The binaries are set
# aside by rename (`.previous/`, same directory); the registered
# editor package is copied into `.install-backup/` under the
# configuration root (same filesystem as the registry).
PREV_BIN="$BIN_DIR/.previous"
BACKUP_DIR="$CONFIG_ROOT/.install-backup"
PKG_BACKUP="$BACKUP_DIR/editor-package"
HAD_PREVIOUS=0
HAD_PKG_BACKUP=0
rm -rf "$PREV_BIN" "$BACKUP_DIR"
if [ -x "$GEV_BIN" ]; then
    HAD_PREVIOUS=1
    mkdir -p "$PREV_BIN"
    mv "$GEV_BIN" "$PREV_BIN/gev"
    [ -f "$BIN_DIR/rrg" ] && mv "$BIN_DIR/rrg" "$PREV_BIN/rrg"
    # Ask the OLD binary (now in .previous) about the registry.
    if GEV_CONFIG_DIR="$CONFIG_ROOT" "$PREV_BIN/gev" ext list 2>/dev/null | grep -q '^gev-editor '; then
        mkdir -p "$BACKUP_DIR"
        cp -R "$CONFIG_ROOT/extensions/gev-editor/package" "$PKG_BACKUP"
        HAD_PKG_BACKUP=1
    fi
fi

rollback() {
    echo "install.sh: registration failed — restoring the previous installation" >&2
    if [ "$HAD_PREVIOUS" = 1 ]; then
        rm -f "$GEV_BIN" "$BIN_DIR/rrg"
        mv "$PREV_BIN/gev" "$GEV_BIN"
        [ -f "$PREV_BIN/rrg" ] && mv "$PREV_BIN/rrg" "$BIN_DIR/rrg"
        if [ "$HAD_PKG_BACKUP" = 1 ]; then
            channel_gev ext remove gev-editor >/dev/null 2>&1 || true
            channel_gev ext install "$PKG_BACKUP" --inherit-env >/dev/null 2>&1 || \
                echo "install.sh: WARNING: previous editor could not be re-registered; re-run the installer" >&2
        fi
    fi
    rm -rf "$PREV_BIN" "$BACKUP_DIR"
}

# Replace the binaries, then register the editor through the
# extension mechanism. Removal is explicit: it happens only when
# the editor is currently registered, and its failure aborts.
install -m 0755 "$FROM/gev" "$BIN_DIR/gev"
install -m 0755 "$FROM/rrg" "$BIN_DIR/rrg"

if channel_gev ext list 2>/dev/null | grep -q '^gev-editor '; then
    if ! channel_gev ext remove gev-editor; then
        rollback
        echo "install.sh: could not remove the previous editor registration; installation left as it was" >&2
        exit 1
    fi
fi
if ! channel_gev ext install "$PKG" --inherit-env; then
    rollback
    echo "install.sh: editor registration failed; no managed-installation manifest was written" >&2
    exit 1
fi
# Registration succeeded: the previous installation's backup is
# no longer needed.
rm -rf "$PREV_BIN" "$BACKUP_DIR"

# The gev-dev launcher (development channel only): a generated
# shell script with safely quoted paths — not a compiled core,
# and the only development entry point meant for PATH.
if [ "$CHANNEL" = dev ]; then
    cat > "$LAUNCHER_DIR/gev-dev" <<EOF
#!/bin/sh
# gev-dev launcher (generated by install.sh, A9.1a): runs the
# development installation's gev with the development
# configuration root, keeping its configuration, extension
# registry and credentials separate from the stable installation.
GEV_CONFIG_DIR='$(sh_escape "$CONFIG_ROOT")'
export GEV_CONFIG_DIR
exec '$(sh_escape "$BIN_DIR")/gev' "\$@"
EOF
    chmod 0755 "$LAUNCHER_DIR/gev-dev"
fi

# Managed-installation manifest — written LAST, only after
# registration succeeded, so it never claims a state that does
# not exist. This is the contract the A9.2 updater keys on.
cat > "$BIN_DIR/gev-install.toml" <<EOF
# gev managed installation (A9.1a). Written by the installer only
# after a successful install; the A9.2 updater operates only on
# installations carrying this manifest, and rewrites it as the
# final step of an update.
channel = "$CHANNEL"
version = "$VERSION"
target = "$TRIPLE"
config_root = "$(toml_escape "$CONFIG_ROOT")"
files = ["gev", "rrg"]
editor_package = "gev-editor"
EOF

echo "installed gev $VERSION ($CHANNEL)."
if [ "$CHANNEL" = dev ]; then
    echo "Invoke the development installation as: gev-dev"
    echo "  (launcher in $LAUNCHER_DIR; binaries in $BIN_DIR — do not put $BIN_DIR on PATH)"
    echo "Its configuration root is: $CONFIG_ROOT"
else
    echo "Add the install directory to your PATH:"
    echo "  export PATH=\"$BIN_DIR:\$PATH\""
fi
