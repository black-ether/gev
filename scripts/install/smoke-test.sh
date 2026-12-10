#!/bin/sh
# Installer smoke test (A9.1a follow-up) — Linux and macOS.
# Exercises scripts/install/install.sh under a sandboxed HOME:
# both channel installation orders, PATH resolution (bare `gev`
# is always stable; the dev channel exposes no `gev`), explicit
# registration roots under a hostile ambient GEV_CONFIG_DIR,
# refresh preservation, and failed-registration behaviour.
#
# Prerequisite: release binaries in target/release (or $GEV_FROM).
# Run from anywhere:  sh scripts/install/smoke-test.sh
set -eu

SCRIPT_DIR=$(CDPATH= cd -- "$(dirname -- "$0")" && pwd)
INSTALL="$SCRIPT_DIR/install.sh"
FROM=${GEV_FROM:-$SCRIPT_DIR/../../target/release}

FAILURES=0
check() {
    # check <description> <command...>
    desc=$1; shift
    if "$@" >/dev/null 2>&1; then
        echo "PASS $desc"
    else
        echo "FAIL $desc"
        FAILURES=$((FAILURES + 1))
    fi
}
check_not() {
    desc=$1; shift
    if "$@" >/dev/null 2>&1; then
        echo "FAIL $desc"
        FAILURES=$((FAILURES + 1))
    else
        echo "PASS $desc"
    fi
}

run_scenario() {
    ORDER=$1
    SB=$(mktemp -d)
    export HOME="$SB/home"
    mkdir -p "$HOME"
    # Physical spelling (macOS /var -> /private/var): the
    # extension installer's checked path walk rejects symlinked
    # components, so test with resolved paths like real usage
    # under a normal home directory.
    HOME=$(CDPATH= cd -- "$HOME" && pwd -P)
    SB=$(CDPATH= cd -- "$SB" && pwd -P)
    # A hostile ambient value: registration must ignore it and
    # use each channel's explicit root.
    export GEV_CONFIG_DIR="$SB/ambient-junk"

    if [ "$ORDER" = dev-first ]; then
        sh "$INSTALL" --dev --from "$FROM" >/dev/null
        sh "$INSTALL" --stable --from "$FROM" >/dev/null
    else
        sh "$INSTALL" --stable --from "$FROM" >/dev/null
        sh "$INSTALL" --dev --from "$FROM" >/dev/null
    fi

    STABLE_BIN="$HOME/.local/gev/bin"
    DEV_ROOT="$HOME/.local/gev-dev"
    DEV_BIN="$DEV_ROOT/bin"

    check "$ORDER: stable gev runs" "$STABLE_BIN/gev" --version
    check "$ORDER: gev-dev launcher runs" "$DEV_BIN/gev-dev" --version
    check "$ORDER: no dev gev executable in the launcher dir" test ! -e "$DEV_BIN/gev"
    check "$ORDER: dev binaries live in libexec" test -x "$DEV_ROOT/libexec/gev"
    check "$ORDER: stable manifest written" test -f "$STABLE_BIN/gev-install.toml"
    check "$ORDER: dev manifest written" test -f "$DEV_ROOT/libexec/gev-install.toml"
    check "$ORDER: stable editor registered" \
        env GEV_CONFIG_DIR="$HOME/.config/gev" "$STABLE_BIN/gev" ext list
    # (ext list exits 0 either way; content is asserted below via grep checks)
    check "$ORDER: stable registry has the editor" \
        sh -c "GEV_CONFIG_DIR='$HOME/.config/gev' '$STABLE_BIN/gev' ext list | grep -q '^gev-editor '"
    check "$ORDER: dev registry has the editor" \
        sh -c "'$DEV_BIN/gev-dev' ext list | grep -q '^gev-editor '"
    check "$ORDER: ambient root got no registry" test ! -e "$SB/ambient-junk/extensions"

    # Refresh preservation: plant markers, re-run dev install.
    mkdir -p "$HOME/.config/gev-dev/extension-data/gev-editor"
    echo keep > "$HOME/.config/gev-dev/extension-data/gev-editor/marker.txt"
    echo '# marker' > "$HOME/.config/gev-dev/ai.toml"
    sh "$INSTALL" --dev --from "$FROM" >/dev/null
    check "$ORDER: refresh preserves extension data" \
        grep -q keep "$HOME/.config/gev-dev/extension-data/gev-editor/marker.txt"
    check "$ORDER: refresh preserves configuration" \
        grep -q marker "$HOME/.config/gev-dev/ai.toml"
    check "$ORDER: refresh keeps the editor registered" \
        sh -c "'$DEV_BIN/gev-dev' ext list | grep -q '^gev-editor '"

    DEV_REGISTRATION="$HOME/.config/gev-dev/extensions/gev-editor"
    cp -R "$DEV_REGISTRATION/package" "$SB/editor-package"
    "$DEV_BIN/gev-dev" ext remove gev-editor >/dev/null
    "$DEV_BIN/gev-dev" ext install "$SB/editor-package" >/dev/null
    sh "$INSTALL" --dev --from "$FROM" >/dev/null
    check_not "$ORDER: refresh preserves restricted editor" test -e "$DEV_REGISTRATION/.inherit-environment"
    check "$ORDER: rollback restores retained images" "$DEV_BIN/gev-dev" --rollback
    check_not "$ORDER: rollback preserves restricted editor" test -e "$DEV_REGISTRATION/.inherit-environment"
    "$DEV_BIN/gev-dev" ext remove gev-editor >/dev/null
    sh "$INSTALL" --dev --from "$FROM" >/dev/null
    check_not "$ORDER: refresh preserves removed editor" test -e "$DEV_REGISTRATION"
    check "$ORDER: rollback succeeds with the editor removed" "$DEV_BIN/gev-dev" --rollback
    check_not "$ORDER: rollback preserves removed editor" test -e "$DEV_REGISTRATION"
    set -- "$DEV_ROOT"/libexec/backup/*/before/gev
    check "$ORDER: only one previous native generation is retained" test "$#" -eq 1
    check "$ORDER: retained core exists" test -f "$1"

    # Failed registration: block the registry path with a file.
    SB2="$SB/fail-home"
    mkdir -p "$SB2/.config/gev"
    : > "$SB2/.config/gev/extensions"
    if HOME="$SB2" sh "$INSTALL" --stable --from "$FROM" >/dev/null 2>&1; then
        echo "FAIL $ORDER: blocked registration must fail the install"
        FAILURES=$((FAILURES + 1))
    else
        echo "PASS $ORDER: blocked registration fails the install"
    fi
    check "$ORDER: failed install writes no manifest" \
        test ! -e "$SB2/.local/gev/bin/gev-install.toml"

    # Failed REFRESH: a good install exists; block its registry
    # and re-run. The previous binaries and manifest must survive
    # untouched (rollback), and the install must fail.
    MANIFEST_SUM=$(md5sum "$STABLE_BIN/gev-install.toml" | awk '{print $1}')
    GEV_SUM=$(md5sum "$STABLE_BIN/gev" | awk '{print $1}')
    rm -rf "$HOME/.config/gev/extensions"
    : > "$HOME/.config/gev/extensions"
    if sh "$INSTALL" --stable --from "$FROM" >/dev/null 2>&1; then
        echo "FAIL $ORDER: blocked refresh must fail the install"
        FAILURES=$((FAILURES + 1))
    else
        echo "PASS $ORDER: blocked refresh fails the install"
    fi
    check "$ORDER: rollback keeps the previous manifest" \
        sh -c "[ \"\$(md5sum '$STABLE_BIN/gev-install.toml' | awk '{print \$1}')\" = '$MANIFEST_SUM' ]"
    check "$ORDER: rollback keeps the previous binary" \
        sh -c "[ \"\$(md5sum '$STABLE_BIN/gev' | awk '{print \$1}')\" = '$GEV_SUM' ]"
    check "$ORDER: rolled-back gev still runs" "$STABLE_BIN/gev" --version

    unset GEV_CONFIG_DIR
    rm -rf "$SB"
}

# Component sets (A9.3b, as amended by Hana's design review): a
# core-only install is first-class, membership changes go through
# the installer, a plain refresh keeps the set, same-set rollback
# works, and a membership change invalidates the retained
# generation — rollback never undoes a component choice.
run_components() {
    SB=$(mktemp -d)
    export HOME="$SB/home"
    mkdir -p "$HOME"
    HOME=$(CDPATH= cd -- "$HOME" && pwd -P)
    SB=$(CDPATH= cd -- "$SB" && pwd -P)
    export GEV_CONFIG_DIR="$SB/ambient-junk"
    BIN="$HOME/.local/gev/bin"
    REG="$HOME/.config/gev/extensions/gev-editor"

    sh "$INSTALL" --stable --from "$FROM" --components core >/dev/null
    check "components: core-only gev runs" "$BIN/gev" --version
    check "components: core-only has no rrg" test ! -e "$BIN/rrg"
    check "components: core-only has no editor" test ! -e "$REG"
    check "components: core-only manifest lists only gev" \
        sh -c "grep -q 'files = \[\"gev\"\]' '$BIN/gev-install.toml'"
    check "components: core-only manifest has no editor" \
        sh -c "grep -q 'editor_package = \"\"' '$BIN/gev-install.toml'"

    # A plain refresh keeps the core-only set, and the generation
    # it retains rolls back within the same set.
    sh "$INSTALL" --stable --from "$FROM" >/dev/null
    check "components: refresh keeps core-only set" test ! -e "$BIN/rrg"
    check "components: same-set rollback succeeds" "$BIN/gev" --rollback
    check "components: rollback keeps core-only set" test ! -e "$BIN/rrg"

    # Membership addition: rrg and the editor join the set. The
    # retained core-only generation is invalidated, with notice.
    OUT=$(sh "$INSTALL" --stable --from "$FROM" --components core,rrg,editor 2>&1)
    check "components: addition installs rrg" test -x "$BIN/rrg"
    check "components: addition registers the editor" \
        sh -c "GEV_CONFIG_DIR='$HOME/.config/gev' '$BIN/gev' ext list | grep -q '^gev-editor '"
    case "$OUT" in
        *"component set changed"*)
            echo "PASS components: membership change invalidates with notice" ;;
        *)
            echo "FAIL components: membership change invalidates with notice"
            FAILURES=$((FAILURES + 1)) ;;
    esac

    # Rollback must not undo the membership decision.
    if "$BIN/gev" --rollback >/dev/null 2>&1; then
        echo "FAIL components: rollback across a set change must be unavailable"
        FAILURES=$((FAILURES + 1))
    else
        echo "PASS components: rollback across a set change is unavailable"
    fi
    check "components: refused rollback keeps rrg" test -x "$BIN/rrg"
    check "components: refused rollback keeps the editor" \
        sh -c "GEV_CONFIG_DIR='$HOME/.config/gev' '$BIN/gev' ext list | grep -q '^gev-editor '"

    # A refresh in the new set retains a same-set generation;
    # membership removal invalidates it again.
    sh "$INSTALL" --stable --from "$FROM" >/dev/null
    sh "$INSTALL" --stable --from "$FROM" --components core >/dev/null
    check "components: removal drops rrg" test ! -e "$BIN/rrg"
    check "components: removal unregisters the editor" test ! -e "$REG"
    if "$BIN/gev" --rollback >/dev/null 2>&1; then
        echo "FAIL components: rollback after removal must be unavailable"
        FAILURES=$((FAILURES + 1))
    else
        echo "PASS components: rollback after removal is unavailable"
    fi
    check "components: set stays core-only after removal" test ! -e "$BIN/rrg"

    unset GEV_CONFIG_DIR
    rm -rf "$SB"
}

# Managed-file ownership (A9.3b, as corrected by Hana's final
# audit): the installer never moves a file it does not own — an
# unmanaged companion blocks its addition outright, with or
# without --take-over, and stays exactly where it was. Moving it
# away is the user's explicit act. Separately, a managed binary
# replaced outside the installer is detected against the retained
# record, and --take-over adopts that replacement.
run_ownership() {
    SB=$(mktemp -d)
    export HOME="$SB/home"
    mkdir -p "$HOME"
    HOME=$(CDPATH= cd -- "$HOME" && pwd -P)
    SB=$(CDPATH= cd -- "$SB" && pwd -P)
    export GEV_CONFIG_DIR="$SB/ambient-junk"
    BIN="$HOME/.local/gev/bin"

    # An unmanaged rrg already sits in the install directory.
    mkdir -p "$BIN"
    printf 'unmanaged rrg\n' > "$BIN/rrg"
    if sh "$INSTALL" --stable --from "$FROM" --components core,rrg >/dev/null 2>&1; then
        echo "FAIL ownership: unmanaged rrg must block the addition"
        FAILURES=$((FAILURES + 1))
    else
        echo "PASS ownership: unmanaged rrg blocks the addition"
    fi
    check "ownership: refused addition leaves the file" \
        sh -c "grep -q 'unmanaged rrg' '$BIN/rrg'"
    check "ownership: refused addition writes no manifest" \
        test ! -e "$BIN/gev-install.toml"

    # --take-over does not displace it either: no rename, no
    # rrg.unmanaged, the file untouched. (The corrective-pass
    # regression: displacement used to happen before transaction
    # intent, stranding the file when the install then failed.)
    if sh "$INSTALL" --stable --from "$FROM" --components core,rrg --take-over >/dev/null 2>&1; then
        echo "FAIL ownership: --take-over must not displace an unmanaged rrg"
        FAILURES=$((FAILURES + 1))
    else
        echo "PASS ownership: --take-over does not displace an unmanaged rrg"
    fi
    check "ownership: file still untouched after --take-over refusal" \
        sh -c "grep -q 'unmanaged rrg' '$BIN/rrg'"
    check "ownership: nothing was moved aside" test ! -e "$BIN/rrg.unmanaged"

    # The user moves it away explicitly; the addition proceeds.
    mv "$BIN/rrg" "$SB/my-rrg"
    sh "$INSTALL" --stable --from "$FROM" --components core,rrg >/dev/null
    check "ownership: managed rrg runs after the user move" "$BIN/rrg" --version
    check "ownership: the user's copy is where they put it" \
        sh -c "grep -q 'unmanaged rrg' '$SB/my-rrg'"

    # Retain a generation, then replace the managed binary
    # outside the installer: the next refresh is refused.
    sh "$INSTALL" --stable --from "$FROM" >/dev/null
    printf 'replaced\n' >> "$BIN/rrg"
    if sh "$INSTALL" --stable --from "$FROM" >/dev/null 2>&1; then
        echo "FAIL ownership: replaced managed binary must block the refresh"
        FAILURES=$((FAILURES + 1))
    else
        echo "PASS ownership: replaced managed binary blocks the refresh"
    fi
    # --take-over adopts the replacement; the refresh installs
    # the genuine build over it.
    sh "$INSTALL" --stable --from "$FROM" --take-over >/dev/null
    check "ownership: adopted refresh restores a working rrg" "$BIN/rrg" --version

    unset GEV_CONFIG_DIR
    rm -rf "$SB"
}

# Editor overlay (Hana's B3): an editor-only membership change —
# same binaries, only the registration changes — must preserve
# the retained core rollback target, and rollback must preserve
# the user's current registration decision.
run_editor_only() {
    SB=$(mktemp -d)
    export HOME="$SB/home"
    mkdir -p "$HOME"
    HOME=$(CDPATH= cd -- "$HOME" && pwd -P)
    SB=$(CDPATH= cd -- "$SB" && pwd -P)
    export GEV_CONFIG_DIR="$SB/ambient-junk"
    BIN="$HOME/.local/gev/bin"
    REG="$HOME/.config/gev/extensions/gev-editor"

    sh "$INSTALL" --stable --from "$FROM" --components core,rrg >/dev/null
    # Retain a core generation with a plain refresh.
    sh "$INSTALL" --stable --from "$FROM" >/dev/null
    set -- "$BIN"/backup/*/
    RETAINED_BEFORE="$1"
    check "editor-only: a generation is retained before the change" \
        test -f "$BIN/backup/previous.toml"

    # Editor-only addition: the retained generation is untouched.
    sh "$INSTALL" --stable --from "$FROM" --components core,rrg,editor >/dev/null
    check "editor-only: addition registers the editor" test -d "$REG"
    set -- "$BIN"/backup/*/
    check "editor-only: addition keeps the retained generation" \
        sh -c "[ '$1' = '$RETAINED_BEFORE' ] && [ $# -eq 1 ]"
    check "editor-only: addition keeps the retained index" \
        test -f "$BIN/backup/previous.toml"

    # Rollback still works, and preserves the registration the
    # user chose most recently (the editor stays).
    check "editor-only: rollback succeeds after addition" "$BIN/gev" --rollback
    check "editor-only: rollback preserves the added editor" test -d "$REG"

    # Editor-only removal: same preservation, other direction.
    sh "$INSTALL" --stable --from "$FROM" --components core,rrg >/dev/null
    check "editor-only: removal unregisters the editor" test ! -e "$REG"
    check "editor-only: rollback succeeds after removal" "$BIN/gev" --rollback
    check "editor-only: rollback preserves the removed editor" test ! -e "$REG"

    unset GEV_CONFIG_DIR
    rm -rf "$SB"
}

run_scenario stable-first
run_scenario dev-first
run_components
run_ownership
run_editor_only

if [ "$FAILURES" -gt 0 ]; then
    echo "smoke-test: $FAILURES failure(s)"
    exit 1
fi
echo "smoke-test: all checks passed"
