#!/bin/sh
# gev local installer (A9.1a, follow-up hardened) — Linux and macOS.
#
#   install.sh [--stable | --dev] [--from DIR] [--install-dir DIR]
#              [--components core[,rrg][,editor]] [--take-over]
#
# Components (A9.3b): gev is always installed; rrg and gev-editor
# are optional. --components selects the managed set explicitly —
# on an existing installation that is a membership change, which
# discards the retained rollback generation (rollback does not
# undo component choices). Without --components, a refresh keeps
# the installed set and a first install takes the full set when
# the source provides it. --take-over has one narrow meaning: a
# managed binary that was replaced outside the installer is
# adopted as the current state. It never applies to files the
# installation does not own — an unmanaged rrg in the install
# directory blocks its addition outright and is never moved;
# move it away yourself first.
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
COMPONENTS=""
TAKEOVER=""

while [ $# -gt 0 ]; do
    case "$1" in
        --stable) CHANNEL=stable ;;
        --dev) CHANNEL=dev ;;
        --from) FROM=$2; shift ;;
        --install-dir) INSTALL_DIR=$2; shift ;;
        --components) COMPONENTS=$2; shift ;;
        --take-over) TAKEOVER=takeover ;;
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
        echo "install.sh: the package fixes the source directory and channel ($PACKAGE_CHANNEL)" >&2
        exit 2
    fi
    PACKAGE_KIND=$(release_field kind)
    if [ "$(release_field target)" != "$TRIPLE" ]; then
        echo "install.sh: expected a package for $TRIPLE" >&2
        exit 1
    fi
    case "$PACKAGE_KIND" in
        bundle|gev) ;;
        *) echo "install.sh: a $PACKAGE_KIND package has no installer; use the gev-core or bundle package" >&2; exit 1 ;;
    esac
    CHANNEL=$PACKAGE_CHANNEL
    FROM="$SCRIPT_DIR/bin"
    if [ -d "$SCRIPT_DIR/extensions/gev-editor" ]; then
        PKG="$SCRIPT_DIR/extensions/gev-editor"
        EDITOR="$PKG/$EDITOR_FILE"
    fi
else
    CHANNEL=${CHANNEL:-stable}
    FROM=${FROM:-$SCRIPT_DIR/../../target/release}
    EDITOR="$FROM/gev-editor"
fi
if [ ! -x "$FROM/gev" ]; then
    echo "install.sh: $FROM/gev not found or not executable" >&2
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

# Resolve the component set (A9.3b). An explicit --components list
# is authoritative; otherwise a refresh keeps the set the existing
# manifest records, and a first install takes what the source
# provides (the full set from a bundle or a build tree, core only
# from a gev-core package).
WANT_RRG=0
WANT_EDITOR=0
if [ -n "$COMPONENTS" ]; then
    case ",$COMPONENTS," in *,core,*) ;; *)
        echo "install.sh: --components must include core" >&2; exit 2 ;;
    esac
    case ",$COMPONENTS," in *,rrg,*) WANT_RRG=1 ;; esac
    case ",$COMPONENTS," in *,editor,*) WANT_EDITOR=1 ;; esac
elif [ -f "$BIN_DIR/gev-install.toml" ]; then
    if sed -n '/^files/p' "$BIN_DIR/gev-install.toml" | grep -q rrg; then
        WANT_RRG=1
    fi
    if grep -q '^editor_package = "gev-editor"' "$BIN_DIR/gev-install.toml"; then
        WANT_EDITOR=1
    fi
else
    WANT_RRG=1
    WANT_EDITOR=1
    # A gev-core package on its own provides only the core.
    if [ "${PACKAGE_KIND:-}" = gev ] && [ ! -x "$FROM/rrg" ] && [ -z "$PKG" ]; then
        WANT_RRG=0
        WANT_EDITOR=0
    fi
fi
if [ "$WANT_RRG" = 1 ] && [ ! -x "$FROM/rrg" ]; then
    echo "install.sh: $FROM/rrg not found or not executable (required by the component set)" >&2
    exit 1
fi
if [ "$WANT_EDITOR" = 1 ]; then
    if [ -n "$PKG" ]; then
        if [ ! -f "$PKG/extension.toml" ] || [ ! -x "$EDITOR" ]; then
            echo "install.sh: bundled editor package is incomplete" >&2
            exit 1
        fi
    elif [ ! -x "$EDITOR" ]; then
        echo "install.sh: $EDITOR not found or not executable (required by the component set)" >&2
        exit 1
    fi
fi

# Local build staging. Release packages already contain the editor package.
if [ "$WANT_EDITOR" = 1 ] && [ -z "$PKG" ]; then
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

if [ "$WANT_EDITOR" = 1 ]; then
    EDITOR_ARG=$PKG
else
    EDITOR_ARG=none
fi
# Always name the resolved set explicitly: the script's defaults
# (a gev-core package installs core-only) are not the raw
# command's legacy defaults.
RESOLVED="core"
[ "$WANT_RRG" = 1 ] && RESOLVED="$RESOLVED,rrg"
[ "$WANT_EDITOR" = 1 ] && RESOLVED="$RESOLVED,editor"
if [ -n "$TAKEOVER" ]; then
    "$FROM/gev" --managed-install "$CHANNEL" "$BIN_DIR" "$FROM" "$EDITOR_ARG" "$RESOLVED" takeover
else
    "$FROM/gev" --managed-install "$CHANNEL" "$BIN_DIR" "$FROM" "$EDITOR_ARG" "$RESOLVED"
fi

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

echo "installed gev $VERSION ($CHANNEL)."
if [ "$CHANNEL" = dev ]; then
    echo "Invoke the development installation as: gev-dev"
    echo "  (launcher in $LAUNCHER_DIR; binaries in $BIN_DIR — do not put $BIN_DIR on PATH)"
    echo "Its configuration root is: $CONFIG_ROOT"
else
    echo "Add the install directory to your PATH:"
    echo "  export PATH=\"$BIN_DIR:\$PATH\""
fi
