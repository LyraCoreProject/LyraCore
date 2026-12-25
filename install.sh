#!/bin/sh
# POSIX sh is required before any toolchain is installed.
set -eu

# Two installs: the Official Release (--release) or a Source Checkout (--source). With neither, a
# terminal is asked which; without a terminal it is the Official Release.

REPO_URL=https://github.com/LyraCoreProject/LyraCore.git
TARGET_DIR=LyraCore
SPACETIME_VERSION=2.14.0
BINARYEN_VERSION=131
BIN_DIR=$HOME/.local/bin
LAUNCHER=$BIN_DIR/lyracore
PROFILE_MARKER='# added by the LyraCore installer'
LAUNCHER_MARKER='# LyraCore launcher (installed by install.sh)'
RELEASE_REPO=LyraCoreProject/LyraCore
RELEASES_URL=https://github.com/$RELEASE_REPO/releases
RELEASE_ROOT=${LYRACORE_HOME:-$HOME/.local/share/lyracore}

assume_yes=0
mode=''
release_version=''
include_prereleases=0
# Retain the PATH inherited by this installer for the final shell instructions.
original_path=${PATH:-}
os=$(uname -s)
arch=$(uname -m)

say() { printf '%s\n' "$*"; }
note() { printf '  %s\n' "$*"; }
fail() {
    printf 'install.sh: %s\n' "$*" >&2
    exit 1
}

have() { command -v "$1" >/dev/null 2>&1; }

usage() {
    cat <<'USAGE'
Usage: sh install.sh [--help]
       sh install.sh --release [--version VERSION] [--prerelease]
       sh install.sh --source [--version VERSION] [--prerelease] [--yes]

LyraCore installs in one of two ways. With neither --release nor --source, the script asks which
one you want. When there is no terminal to ask on, it installs the Official Release.

With --release, downloads the LyraCore Official Release for this machine, checks its SHA-256,
unpacks it into ~/.local/share/lyracore/ (or $LYRACORE_HOME) and links ~/.local/bin/lyracore to it.
It installs no toolchain. Choose it to run a Realm.

With --source, checks out a Release tag in ./LyraCore, checks its prerequisites, offers to install Rust
and SpacetimeDB, and installs the `lyracore` launcher into $HOME/.local/bin. It never overwrites an
existing ./LyraCore. Choose it to change LyraCore itself, to use a Package that contains Rust, or
to build your own Release.

Neither runs sudo.

  --release          install the Official Release without asking
  --version VERSION  the Release to install (default: the newest full
                     Release, or newest prerelease until then); implies --release unless --source is set
  --prerelease       include prereleases even when a full Release exists; --version takes priority
  --source           set up a Source Checkout without asking
  --yes, -y          with --source: assume yes to every prompt (required for a run without a
                     terminal that has anything left to install)
  --help, -h         print this and exit

LYRACORE_DOWNLOAD_URL names another folder to download the Release archive from, such as a
file:// URL for a Release you built or took from a workflow run.
USAGE
}

# The platform name in an Official Release's archive, or nothing when this machine has none.
release_platform() {
    case $os-$arch in
        Linux-x86_64 | Linux-amd64) echo linux-x86_64 ;;
    esac
}

supported_openssl() {
    openssl_banner='not found'
    if have openssl && openssl_banner=$(openssl version 2>/dev/null); then
        case "$openssl_banner" in
            'OpenSSL '*)
                openssl_version=${openssl_banner#OpenSSL }
                openssl_version=${openssl_version%% *}
                openssl_core=${openssl_version%%[-+]*}
                openssl_suffix=${openssl_version#"$openssl_core"}
                openssl_major=${openssl_core%%.*}
                openssl_rest=${openssl_core#*.}
                openssl_minor=${openssl_rest%%.*}
                openssl_patch=${openssl_rest#*.}
                case "$openssl_major:$openssl_minor:$openssl_patch" in
                    *[!0-9:]* | :* | *::* | *:) ;;
                    *)
                        openssl_suffix_ok=1
                        if [ -n "$openssl_suffix" ]; then
                            case "${openssl_suffix#?}" in
                                '' | *[!abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789._~+-]*)
                                    openssl_suffix_ok=0
                                    ;;
                            esac
                        fi
                        if [ "$openssl_suffix_ok" -eq 1 ] &&
                           [ "$openssl_core" != "$openssl_rest" ] &&
                           [ "$openssl_rest" != "$openssl_patch" ] &&
                           [ "$openssl_major" -ge 3 ] 2>/dev/null; then
                            return 0
                        fi
                        ;;
                esac
                ;;
        esac
    fi
    return 1
}

check_libc() {
    requirement="LyraCore is built for linux x86_64 with glibc 2.35 or newer"
    libc=$(getconf GNU_LIBC_VERSION 2>/dev/null || true)
    case $libc in
        "glibc "*) ;;
        *)
            banner=$(LC_ALL=C ldd --version 2>&1 || true)
            case $banner in
                *musl*) fail "$requirement, but this machine has musl." ;;
                *GLIBC* | *"GNU libc"*)
                    first=$(printf '%s\n' "$banner" | head -n 1)
                    libc="glibc ${first##* }" ;;
                *) fail "$requirement, but this machine's C library could not be identified." ;;
            esac
            ;;
    esac
    number=${libc#glibc }
    major=${number%%.*}
    minor=${number#*.}
    minor=${minor%%.*}
    if [ "$major" -gt 2 ] 2>/dev/null ||
        { [ "$major" = 2 ] && [ "$minor" -ge 35 ] 2>/dev/null; }; then
        return
    fi
    fail "$requirement, but this machine has $libc."
}

# GitHub redirects to the Releases page until the first full Release exists.
resolve_version() {
    version=$release_version
    if [ -z "$version" ] && ! have curl; then
        fail "Install the curl package to find the newest Release."
    fi
    if [ -z "$version" ] && [ "$include_prereleases" -eq 0 ]; then
        latest=$(curl -q -sS --max-time 30 -o /dev/null --write-out '%{redirect_url}' \
            "$RELEASES_URL/latest") || fail "cannot read LyraCore Releases from GitHub"
        case $latest in
            "$RELEASES_URL"/tag/v*) version=${latest#"$RELEASES_URL"/tag/v} ;;
            "$RELEASES_URL" | "$RELEASES_URL"/) ;;
            *) fail "GitHub did not redirect to a LyraCore Release." ;;
        esac
    fi
    if [ -z "$version" ]; then
        reply=$(curl -q -sSL --max-time 30 --write-out '\n%{http_code}' \
            "https://api.github.com/repos/$RELEASE_REPO/releases?per_page=1") ||
            fail "cannot read LyraCore Releases from GitHub"
        status=$(printf '%s\n' "$reply" | tail -n 1)
        [ "$status" = 200 ] || fail "GitHub could not list LyraCore Releases (HTTP $status).
GitHub limits anonymous requests. The Releases page lists the available versions at $RELEASES_URL
To skip the lookup, run sh install.sh --release --version VERSION"
        version=$(printf '%s\n' "$reply" |
            sed -n 's/^ *"tag_name": *"v\([0-9][^"]*\)".*/\1/p' | head -n 1)
        [ -n "$version" ] || fail "No LyraCore Release has been published yet."
    fi
    case $version in
        [!0-9]* | *[!0-9A-Za-z.+-]* | "") fail "'$version' is not a Release version" ;;
    esac
}

install_release() {
    platform=$(release_platform)
    [ -n "$platform" ] ||
        fail "there is no Official Release for $os $arch yet. Set up a Source Checkout and run
  \`lyracore build\` to make a Release for this machine:
  sh install.sh --source"

    check_libc
    for tool in curl tar gzip; do
        have "$tool" || fail "Install the $tool package."
    done
    tar -czf /dev/null -T /dev/null 2>/dev/null ||
        fail "Install tar with gzip support and the gzip package."
    if have sha256sum; then
        sha256() { sha256sum "$1" | cut -d' ' -f1; }
    elif have shasum; then
        sha256() { shasum -a 256 "$1" | cut -d' ' -f1; }
    else
        fail "Install coreutils for sha256sum or libdigest-sha-perl for shasum."
    fi

    resolve_version

    name=lyracore-$version-$platform
    release=$RELEASE_ROOT/releases/$name
    [ -e "$release" ] && fail "$release already exists — nothing was changed.
  Remove it to install it again."

    if [ -L "$LAUNCHER" ]; then
        target=$(readlink "$LAUNCHER")
        old=${target#"$RELEASE_ROOT/releases/lyracore-"}
        old=${old%"/bin/lyracore"}
        case $old in
            "" | */*) fail "$LAUNCHER is not a link to a LyraCore Release — nothing was changed." ;;
        esac
        [ "$target" = "$RELEASE_ROOT/releases/lyracore-$old/bin/lyracore" ] ||
            fail "$LAUNCHER is not a link to a LyraCore Release — nothing was changed."
    elif [ -e "$LAUNCHER" ]; then
        fail "$LAUNCHER exists and is not a link to a Release — nothing was changed.
  Move it away first if you used install.sh --source."
    fi

    mkdir -p "$RELEASE_ROOT/releases" "$BIN_DIR"
    work=$(mktemp -d "$RELEASE_ROOT/.download.XXXXXX")
    trap 'rm -rf "$work"' EXIT INT TERM

    say "Downloading LyraCore $version for $platform..."
    base=${LYRACORE_DOWNLOAD_URL:-$RELEASES_URL/download/v$version}
    progress=--silent
    if [ -t 2 ]; then
        progress=--progress-bar
    fi
    curl -q "$progress" -SfL -o "$work/$name.tar.gz" "$base/$name.tar.gz" ||
        fail "cannot download $base/$name.tar.gz"
    curl -q -sSfL -o "$work/$name.tar.gz.sha256" "$base/$name.tar.gz.sha256" ||
        fail "cannot download $base/$name.tar.gz.sha256"
    expected=$(cut -d' ' -f1 "$work/$name.tar.gz.sha256")
    actual=$(sha256 "$work/$name.tar.gz")
    [ "$expected" = "$actual" ] || fail "the download's SHA-256 is $actual, but the Release says $expected"

    tar -xzf "$work/$name.tar.gz" -C "$work"
    [ -x "$work/$name/bin/lyracore" ] || fail "the archive holds no $name/bin/lyracore"
    "$work/$name/bin/lyracore" --help >/dev/null
    mv "$work/$name" "$release"
    ln -sfn "$release/bin/lyracore" "$LAUNCHER"
    say "Installed $release"
    say "Linked $LAUNCHER"

    supported_openssl || say 'Note: `lyracore start` needs OpenSSL 3 or newer. Install the openssl package.'
    have ps || say 'Note: `lyracore start` needs ps. Install procps on Debian or Ubuntu, or procps-ng on Fedora.'
    have python3 || say 'Note: `lyracore import` needs Python 3. Install the python3 package.'

    if [ "$(command -v lyracore || true)" != "$LAUNCHER" ]; then
        say "To use $LAUNCHER, run this in your shell and add it to your shell profile:
  export PATH=\"\$HOME/.local/bin:\$PATH\""
    fi

    say "
Next, for a new Realm:
  lyracore init my-realm
  cd my-realm
  lyracore start"
    line=${version#*.}
    line=${version%%.*}.${line%%.*}
    for other in "$RELEASE_ROOT/releases"/lyracore-*; do
        [ "$other" = "$release" ] && continue
        made_by=${other##*/lyracore-}
        # `lyracore update` refuses a Realm of another line or of a prerelease such as 0.1.0-rc.1.
        case ${made_by%-"$platform"} in
            "$line".0-*) continue ;;
            "$line".*) ;;
            *) continue ;;
        esac
        say "
A Realm that you already have keeps its Release. To move it to $version, run this in its project folder:
  lyracore update"
        break
    done
}

confirm() {
    if [ "$assume_yes" -eq 1 ]; then
        printf '%s [y/N] y (--yes)\n' "$1"
        return 0
    fi
    # Opening /dev/tty detects a controlling terminal; a readable device node does not.
    if ! (exec </dev/tty) 2>/dev/null; then
        fail "no terminal to prompt on and --yes was not given.
  Re-run as: sh install.sh --source --yes"
    fi
    printf '%s [y/N] ' "$1"
    read -r reply </dev/tty || reply=n
    case $reply in
        [yY] | [yY][eE][sS]) return 0 ;;
        *) return 1 ;;
    esac
}

confirm_optional() {
    if [ "$assume_yes" -eq 1 ]; then
        printf '%s [y/N] y (--yes)\n' "$1"
        return 0
    fi
    if ! (exec </dev/tty) 2>/dev/null; then
        printf '%s [y/N] n (no terminal to prompt on — skipping)\n' "$1"
        return 1
    fi
    printf '%s [y/N] ' "$1"
    read -r reply </dev/tty || reply=n
    case $reply in
        [yY] | [yY][eE][sS]) return 0 ;;
        *) return 1 ;;
    esac
}

pick() {
    [ -z "$mode" ] || [ "$mode" = "$1" ] ||
        fail "--release and --source are two different installs. Give one of them."
    mode=$1
}

# Asks which install to run. Only a terminal can answer, so a run without one keeps the install
# this script made before it asked: the Official Release.
choose_install() {
    if [ "$assume_yes" -eq 1 ] || ! (exec </dev/tty) 2>/dev/null; then
        mode=release
        say "Installing the Official Release. For a Source Checkout instead, add --source."
        return
    fi
    say "LyraCore installs in one of two ways:"
    say ""
    if [ -n "$(release_platform)" ]; then
        say "  1  Official Release  Run a Realm. A ready-built server: nothing to compile and no"
        say "                       database to install. You change the game with Packages."
        default=1
    else
        say "  1  Official Release  Not available for $os $arch yet."
        default=2
    fi
    say "  2  Source Checkout   Change LyraCore itself. Clones the code and sets up Rust and"
    say "                       SpacetimeDB. Needed for a Package that contains Rust, and to build"
    say "                       your own Release."
    say ""
    while :; do
        printf 'Which one? [%s] ' "$default"
        read -r reply </dev/tty ||
            fail "no answer — nothing was changed. Re-run with --release or --source."
        case ${reply:-$default} in
            1 | [rR]*) mode=release ;;
            2 | [sS]*) mode=source ;;
            *)
                say "Type 1 or 2."
                continue
                ;;
        esac
        break
    done
    say ""
}

while [ $# -gt 0 ]; do
    case $1 in
        --release) pick release ;;
        --source) pick source ;;
        --version)
            [ $# -ge 2 ] || fail "--version needs a value. See $RELEASES_URL for available versions."
            release_version=${2#v}
            shift
            ;;
        --prerelease) include_prereleases=1 ;;
        -y | --yes) assume_yes=1 ;;
        -h | --help)
            usage
            exit 0
            ;;
        *)
            printf 'install.sh: unknown option %s\n' "$1" >&2
            usage >&2
            exit 2
            ;;
    esac
    shift
done

case $os in
    MINGW* | MSYS* | CYGWIN*)
        fail "Run the installer in WSL2 as described in docs/windows.md." ;;
    Linux)
        case $(uname -r) in
            *WSL2* | *wsl2*) ;;
            *Microsoft* | *microsoft*)
                fail "Convert your distribution to WSL2 as described in docs/windows.md." ;;
        esac ;;
esac

# A version names a Release, so it answers the question.
[ -z "$release_version" ] || [ -n "$mode" ] || mode=release
[ -n "$mode" ] || choose_install

if [ "$mode" = release ]; then
    install_release
    exit 0
fi

# Refuse an existing checkout before installing prerequisites.
if [ -e "$TARGET_DIR" ]; then
    fail "$(pwd)/$TARGET_DIR already exists — nothing was changed.
  Move or remove it, or run the installer from another directory."
fi

if [ -L "$LAUNCHER" ] ||
    { [ -e "$LAUNCHER" ] && ! grep -Fq "$LAUNCHER_MARKER" "$LAUNCHER" 2>/dev/null; }; then
    fail "$LAUNCHER already exists and was not written by this installer — leaving it alone.
  Remove it yourself if you want the launcher, or just use ./lyracore inside the checkout."
fi

resolve_version

say "LyraCore installer — checking prerequisites (nothing here runs sudo)."

missing=''
need_xcode=0
apt_pkgs=''
want() {
    missing="$missing $1"
    case " $apt_pkgs " in
        *" $2 "*) ;;
        *) apt_pkgs="$apt_pkgs $2" ;;
    esac
}

recommended=''
recommended_pkgs=''
want_recommended() {
    recommended="$recommended $1"
    case " $recommended_pkgs " in
        *" $2 "*) ;;
        *) recommended_pkgs="$recommended_pkgs $2" ;;
    esac
}

have git || want git git
have curl || want curl curl
have python3 || want python3 python3

need_openssl=0
if ! supported_openssl; then
    need_openssl=1
    want "OpenSSL 3 or newer command" openssl
    note "OpenSSL command: ${openssl_banner:-unavailable}"
fi

if [ "$os" = Linux ]; then
    if ! have cc && ! have gcc && ! have clang; then
        want "a C compiler" build-essential
    fi
    if have pkg-config; then
        if ! pkg-config --exists openssl; then
            want "OpenSSL development headers" libssl-dev
        fi
    else
        want pkg-config pkg-config
        want "OpenSSL development headers" libssl-dev
    fi
elif [ "$os" = Darwin ]; then
    if ! have cc && ! have clang; then
        need_xcode=1
        missing="$missing the-Xcode-Command-Line-Tools"
    fi
else
    fail "unsupported platform \"$os\" — LyraCore supports Linux and macOS only."
fi

if [ -n "$missing" ]; then
    printf 'install.sh: missing prerequisite(s):%s\n' "$missing" >&2
    printf 'install.sh: this installer never runs sudo — install them yourself, then re-run it:\n' >&2
    if [ "$os" = Darwin ]; then
        printf '\n' >&2
        if [ "$need_xcode" -eq 1 ]; then
            printf '  xcode-select --install\n' >&2
        fi
        if ! have python3; then
            printf '  brew install python3\n' >&2
        fi
        if [ "$need_openssl" -eq 1 ]; then
            printf '%s\n' '  brew install openssl@3' \
                '  export PATH="$(brew --prefix openssl@3)/bin:$PATH"' \
                '  Keep that PATH entry in your shell configuration; LibreSSL is not supported.' >&2
        fi
        printf '\n' >&2
    elif have apt-get; then
        printf '\n  sudo apt-get update\n  sudo apt-get install -y%s\n\n' "$apt_pkgs" >&2
    else
        printf '\n  (your package manager'\''s equivalent of:%s )\n\n' "$apt_pkgs" >&2
    fi
    exit 1
fi
note "✓ system packages"

# rustup reads the checkout's rust-toolchain.toml on the first cargo command.
cargo_needs_reload=0
if ! have cargo && [ -f "$HOME/.cargo/env" ]; then
    # shellcheck disable=SC1091
    . "$HOME/.cargo/env"
    cargo_needs_reload=1
fi
if have cargo; then
    note "✓ Rust ($(cargo --version 2>/dev/null || echo cargo))"
else
    say ""
    say "Rust is not installed. The official rustup installer would be run, unmodified:"
    note "curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh -s -- -y"
    note "(it installs into ~/.rustup and ~/.cargo, needs no root, and adds its own PATH line to"
    note " your shell profile — that part is rustup's, not this script's)"
    confirm "Install rustup now?" || fail "Rust is required. Install it and re-run this script."
    curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh -s -- -y ||
        fail "the rustup installer failed"
    if [ -f "$HOME/.cargo/env" ]; then
        # shellcheck disable=SC1091
        . "$HOME/.cargo/env"
        cargo_needs_reload=1
    fi
    have cargo || fail "rustup installed, but cargo is still not on PATH — open a new shell and re-run"
    note "✓ Rust ($(cargo --version 2>/dev/null || echo cargo))"
fi

case ":$PATH:" in
    *":$BIN_DIR:"*) ;;
    *) PATH="$BIN_DIR:$PATH" ;;
esac
export PATH

if ! have spacetime; then
    say ""
    say "SpacetimeDB is not installed. The official installer would be run, unmodified:"
    note "curl -sSf https://install.spacetimedb.com | sh -s -- -y"
    note "(it installs into $BIN_DIR and needs no root)"
    confirm "Install SpacetimeDB now?" || fail "SpacetimeDB is required. Install it and re-run this script."
    curl -sSf https://install.spacetimedb.com | sh -s -- -y || fail "the SpacetimeDB installer failed"
    have spacetime || fail "SpacetimeDB installed, but \`spacetime\` is not in $BIN_DIR"
fi

found=$(spacetime --version 2>/dev/null | sed -n 's/.*version[ ]*\([0-9][0-9.]*\).*/\1/p' | head -n 1)
if [ "$found" = "$SPACETIME_VERSION" ]; then
    note "✓ SpacetimeDB $found"
else
    say ""
    say "This repository is pinned to SpacetimeDB exactly $SPACETIME_VERSION (found: ${found:-unknown})."
    say "Versions install side by side, so this is not destructive:"
    note "spacetime version install $SPACETIME_VERSION"
    note "spacetime version use $SPACETIME_VERSION"
    confirm "Pin SpacetimeDB to $SPACETIME_VERSION now?" ||
        fail "SpacetimeDB $SPACETIME_VERSION is required (\`lyracore preflight\` enforces an exact match)."
    spacetime version install "$SPACETIME_VERSION" || fail "spacetime version install $SPACETIME_VERSION failed"
    spacetime version use "$SPACETIME_VERSION" || fail "spacetime version use $SPACETIME_VERSION failed"
    note "✓ SpacetimeDB $SPACETIME_VERSION"
fi

# Keep the Binaryen lib/ directory beside wasm-opt for its runtime library lookup.
if have wasm-opt; then
    note "✓ wasm-opt ($(wasm-opt --version 2>/dev/null || echo wasm-opt))"
else
    binaryen_asset=''
    case "$os-$arch" in
        Linux-x86_64) binaryen_asset=x86_64-linux ;;
        Linux-aarch64 | Linux-arm64) binaryen_asset=aarch64-linux ;;
        Darwin-x86_64) binaryen_asset=x86_64-macos ;;
        Darwin-arm64 | Darwin-aarch64) binaryen_asset=arm64-macos ;;
    esac

    if [ -z "$binaryen_asset" ]; then
        say ""
        say "wasm-opt: no prebuilt Binaryen $BINARYEN_VERSION release for $os/$arch — skipping the local install."
        want_recommended wasm-opt binaryen
    else
        binaryen_url="https://github.com/WebAssembly/binaryen/releases/download/version_$BINARYEN_VERSION/binaryen-version_$BINARYEN_VERSION-$binaryen_asset.tar.gz"
        binaryen_dir="$HOME/.local/share/lyracore/binaryen-version_$BINARYEN_VERSION"
        say ""
        say "wasm-opt is not installed. spacetime publish uses it to optimise the module wasm — it still"
        say "works without it, just unoptimised. This would be downloaded and extracted, user-local:"
        note "$binaryen_url"
        note "-> $binaryen_dir  (symlinked as $BIN_DIR/wasm-opt)"
        if confirm_optional "Install wasm-opt now?"; then
            binaryen_tmp=$(mktemp -d "${TMPDIR:-/tmp}/lyracore-binaryen.XXXXXX") || binaryen_tmp=''
            if [ -n "$binaryen_tmp" ] &&
                curl -sSfL -o "$binaryen_tmp/binaryen.tar.gz" "$binaryen_url" &&
                tar -xzf "$binaryen_tmp/binaryen.tar.gz" -C "$binaryen_tmp"; then
                mkdir -p "$HOME/.local/share/lyracore" "$BIN_DIR"
                rm -rf "$binaryen_dir"
                mv "$binaryen_tmp/binaryen-version_$BINARYEN_VERSION" "$binaryen_dir"
                ln -sf "$binaryen_dir/bin/wasm-opt" "$BIN_DIR/wasm-opt"
                rm -rf "$binaryen_tmp"
                if have wasm-opt; then
                    note "✓ wasm-opt ($(wasm-opt --version 2>/dev/null || echo installed))"
                else
                    note "wasm-opt was extracted but is not runnable here — continuing without it"
                    want_recommended wasm-opt binaryen
                fi
            else
                [ -n "$binaryen_tmp" ] && rm -rf "$binaryen_tmp"
                note "download or extract failed — continuing without wasm-opt"
                want_recommended wasm-opt binaryen
            fi
        else
            note "skipping — re-run this installer later, or install by hand from $binaryen_url"
            want_recommended wasm-opt binaryen
        fi
    fi
fi

if [ -n "$recommended" ]; then
    say ""
    printf 'install.sh: recommended (optional) prerequisite(s) missing:%s\n' "$recommended"
    printf 'install.sh: everything still works without them, just slower — install when convenient:\n'
    if [ "$os" = Darwin ]; then
        printf '\n  brew install%s\n\n' "$recommended_pkgs"
    elif have apt-get; then
        printf '\n  sudo apt-get install -y%s\n\n' "$recommended_pkgs"
    else
        printf '\n  (your package manager'\''s equivalent of:%s )\n\n' "$recommended_pkgs"
    fi
fi

say ""
tag=refs/tags/v$version
git ls-remote --exit-code --tags "$REPO_URL" "$tag" >/dev/null ||
    fail "cannot find Release tag v$version in the LyraCore repository"
say "Cloning Release v$version into $(pwd)/$TARGET_DIR ..."
git clone --no-checkout "$REPO_URL" "$TARGET_DIR" || fail "git clone failed"
git -C "$TARGET_DIR" checkout --detach "$tag" || fail "cannot check out Release v$version"

mkdir -p "$BIN_DIR"
{
    printf '#!/bin/sh\n'
    printf '%s — https://github.com/LyraCoreProject/LyraCore\n' "$LAUNCHER_MARKER"
    cat <<'LAUNCHER_EOF'
# Walks up from $PWD for the checkout you are standing in and execs THAT checkout's ./lyracore by
# path (never by PATH, so there is no recursion) — every clone therefore runs the CLI revision
# pinned in its own .lyracore-cli-rev, and this file never needs updating.
set -eu
dir=$(pwd -P)
while [ ! -f "$dir/.lyracore-cli-rev" ]; do
    if [ "$dir" = / ]; then
        printf 'lyracore: not inside a LyraCore checkout (no .lyracore-cli-rev here or in any parent of %s)\n' "$(pwd -P)" >&2
        exit 2
    fi
    dir=$(dirname -- "$dir")
done
if [ ! -x "$dir/lyracore" ]; then
    printf 'lyracore: %s is missing or not executable\n' "$dir/lyracore" >&2
    exit 2
fi
exec "$dir/lyracore" "$@"
LAUNCHER_EOF
} >"$LAUNCHER"
chmod +x "$LAUNCHER"
say ""
note "✓ launcher installed at $LAUNCHER"

path_export='export PATH="$HOME/.local/bin:$PATH"'
path_line="$path_export  $PROFILE_MARKER"
path_ready=0
profile=''

case ":$original_path:" in
    *":$BIN_DIR:"*)
        path_ready=1
        note "✓ $BIN_DIR is already on your PATH — nothing appended"
        ;;
    *)
        case ${SHELL:-} in
            */zsh) profile=$HOME/.zshrc ;;
            */bash) profile=$HOME/.bashrc ;;
            *) profile=$HOME/.profile ;;
        esac
        if [ -f "$profile" ] && grep -Fq "$PROFILE_MARKER" "$profile"; then
            path_ready=1
            note "✓ $profile already has the installer's PATH line — not appending a second one"
        elif [ -f "$profile" ] && grep -Fq '.local/bin' "$profile"; then
            path_ready=1
            note "✓ $profile already puts $BIN_DIR on PATH its own way — leaving it untouched"
        else
            say ""
            say "$BIN_DIR is not on your PATH. This line would be appended to $profile:"
            note "$path_line"
            if confirm "Append it?"; then
                printf '%s\n' "$path_line" >>"$profile"
                path_ready=1
                note "✓ appended to $profile (one line, marked; re-running never duplicates it)"
            else
                note "nothing appended — use ./lyracore inside the checkout instead"
            fi
        fi
        ;;
esac

say ""
say "✓ LyraCore is installed in $(pwd)/$TARGET_DIR"
say ""
if [ "$cargo_needs_reload" -eq 1 ]; then
    say 'This shell doesn'"'"'t have cargo on PATH yet (rustup only wires up new shells) — run: . "$HOME/.cargo/env"'
    say "(or start a new shell, which picks this up too)"
    say ""
fi
if [ "$path_ready" -eq 1 ]; then
    case ":$original_path:" in
        *":$BIN_DIR:"*) ;;
        *) say "Start a new shell first (or run: $path_export)" ;;
    esac
    say "  cd $TARGET_DIR"
    say "  lyracore doctor        # check prerequisites"
    say "  lyracore dev up        # start the local Realm"
else
    say "  cd $TARGET_DIR"
    say "  ./lyracore doctor      # check prerequisites"
    say "  ./lyracore dev up      # start the local Realm"
fi
say ""
say "The first CLI command compiles the pinned development CLI (a minute or two); later runs are"
say "instant. Then: docs/quickstart-source.md — account creation, your 1.12.1 client, and troubleshooting."
