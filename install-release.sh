#!/bin/sh
# Installs an Official Release. POSIX sh, because the machine has no toolchain.
set -eu

REPO=LyraCoreProject/LyraCore
RELEASES_URL=https://github.com/$REPO/releases
INSTALL_ROOT=${LYRACORE_HOME:-$HOME/.local/share/lyracore}
BIN_DIR=$HOME/.local/bin
LINK=$BIN_DIR/lyracore

version=''

say() { printf '%s\n' "$*"; }
fail() {
    printf 'install-release.sh: %s\n' "$*" >&2
    exit 1
}
have() { command -v "$1" >/dev/null 2>&1; }

usage() {
    cat <<'USAGE'
Usage: sh install-release.sh [--version VERSION] [--help]

Downloads the LyraCore Official Release for this machine, checks its SHA-256, unpacks it into
~/.local/share/lyracore/ (or $LYRACORE_HOME) and links ~/.local/bin/lyracore to it. Never runs
sudo and installs no toolchain.

  --version VERSION  the Release to install, such as 0.1.0-alpha.1 (default: the newest)
  --help, -h         print this and exit

LYRACORE_DOWNLOAD_URL names another folder to download the archive from, such as a file:// URL
for a Release you built or took from a workflow run.
USAGE
}

while [ $# -gt 0 ]; do
    case $1 in
        --version)
            [ $# -ge 2 ] || fail "--version needs a value, such as 0.1.0-alpha.1"
            version=${2#v}
            shift
            ;;
        -h | --help)
            usage
            exit 0
            ;;
        *)
            printf 'install-release.sh: unknown option %s\n' "$1" >&2
            usage >&2
            exit 2
            ;;
    esac
    shift
done

case $(uname -s)-$(uname -m) in
    Linux-x86_64 | Linux-amd64) platform=linux-x86_64 ;;
    *)
        fail "there is no Official Release for $(uname -s) $(uname -m) yet.
  Clone the source and run \`lyracore build\` to make a Release for this machine:
  https://github.com/$REPO/blob/main/docs/quickstart-source.md"
        ;;
esac

for tool in curl tar; do
    have "$tool" || fail "$tool is required"
done
if have sha256sum; then
    sha256() { sha256sum "$1" | cut -d' ' -f1; }
elif have shasum; then
    sha256() { shasum -a 256 "$1" | cut -d' ' -f1; }
else
    fail "sha256sum or shasum is required to check the download"
fi

if [ -z "$version" ]; then
    # The newest Release, prereleases included: every 0.1 Release is an alpha.
    version=$(curl -sSfL "https://api.github.com/repos/$REPO/releases?per_page=1" |
        sed -n 's/^ *"tag_name": *"v\{0,1\}\([^"]*\)".*/\1/p' | head -n 1) ||
        fail "cannot read the newest Release from $RELEASES_URL"
    [ -n "$version" ] || fail "$RELEASES_URL lists no Release yet"
fi
case $version in
    *[!0-9A-Za-z.+-]* | "") fail "'$version' is not a Release version" ;;
esac

name=lyracore-$version-$platform
release=$INSTALL_ROOT/releases/$name
[ -e "$release" ] && fail "$release already exists — nothing was changed.
  Remove it to install it again."

if [ -e "$LINK" ] && [ ! -L "$LINK" ]; then
    fail "$LINK exists and is not a link to a Release — nothing was changed.
  It is probably the Source Checkout launcher from install.sh. Move it away to use a Release."
fi

mkdir -p "$INSTALL_ROOT/releases" "$BIN_DIR"
work=$(mktemp -d "$INSTALL_ROOT/.download.XXXXXX")
trap 'rm -rf "$work"' EXIT INT TERM

say "Downloading LyraCore $version for $platform..."
base=${LYRACORE_DOWNLOAD_URL:-$RELEASES_URL/download/v$version}
curl -sSfL -o "$work/$name.tar.gz" "$base/$name.tar.gz" ||
    fail "cannot download $base/$name.tar.gz"
curl -sSfL -o "$work/$name.tar.gz.sha256" "$base/$name.tar.gz.sha256" ||
    fail "cannot download $base/$name.tar.gz.sha256"
expected=$(cut -d' ' -f1 "$work/$name.tar.gz.sha256")
actual=$(sha256 "$work/$name.tar.gz")
[ "$expected" = "$actual" ] || fail "the download's SHA-256 is $actual, but the Release says $expected"

tar -xzf "$work/$name.tar.gz" -C "$work"
[ -x "$work/$name/bin/lyracore" ] || fail "the archive holds no $name/bin/lyracore"
mv "$work/$name" "$release"
ln -sfn "$release/bin/lyracore" "$LINK"
say "Installed $release"
say "Linked $LINK"

# The launcher checks the machine against the Release's manifest.
"$LINK" --help >/dev/null

have python3 || say "Note: \`lyracore import\` needs python3. Install Python 3 before you import the world."

case ":$PATH:" in
    *":$BIN_DIR:"*) ;;
    *) say "$BIN_DIR is not on your PATH. Add this line to your shell profile:
  export PATH=\"\$HOME/.local/bin:\$PATH\"" ;;
esac

say "
Next:
  lyracore init my-realm
  cd my-realm
  lyracore start"
