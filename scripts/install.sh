#!/bin/sh
set -eu

# Keep the installer available to the launcher even when setup is piped to sh.
bootstrap() (
    bootstrap_dir=$(mktemp -d "${TMPDIR:-/tmp}/scatto-bootstrap.XXXXXX") || exit 1
    trap 'rm -rf "$bootstrap_dir"' EXIT
    trap 'exit 1' HUP INT TERM
    cat >"$bootstrap_dir/install.sh" <<'SCATTO_INSTALLER' || exit 1
#!/bin/sh
set -eu
# Scatto installer body

RELEASES=https://github.com/luca-labarbera/scatto/releases

fail() {
    printf 'scatto installer: %s\n' "$*" >&2
    exit 1
}

valid_version() {
    printf '%s\n' "$1" | LC_ALL=C awk '
        !/^(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)$/ { exit 1 }
        END { if (NR != 1) exit 1 }
    '
}

newer_version() {
    LC_ALL=C awk -v next_version="$1" -v current_version="$2" 'BEGIN {
        split(next_version, next_part, ".")
        split(current_version, current_part, ".")
        for (i = 1; i <= 3; i++) {
            if (length(next_part[i]) != length(current_part[i]))
                exit !(length(next_part[i]) > length(current_part[i]))
            if ("v" next_part[i] != "v" current_part[i])
                exit !("v" next_part[i] > "v" current_part[i])
        }
        exit 1
    }'
}

fetch() (
    time_limit=$1
    shift
    for delay in 1 2 0; do
        # A failed curl attempt can still print its --write-out value.
        if response=$(curl -q --proto '=https' --proto-redir '=https' --tlsv1.2 \
            --connect-timeout 15 --max-time "$time_limit" -fSsL "$@"); then
            printf '%s' "$response"
            return 0
        else
            status=$?
        fi
        case "$status" in
            5|6|7|18|28|52|55|56) ;;
            *) return "$status" ;;
        esac
        [ "$delay" -gt 0 ] || return "$status"
        sleep "$delay"
    done
)

if [ "${mode:-install}" = update ]; then
    [ "$#" -eq 0 ] || fail "usage: scatto update"
    requested=
    release_override=
else
    [ "$#" -eq 0 ] || fail "usage: sh install.sh"
    requested=${SCATTO_VERSION:-}
    release_override=${SCATTO_RELEASE_BASE_URL:-}
    prefix=${SCATTO_INSTALL_DIR:-"${HOME:?HOME must be set}/.local"}
fi

[ -z "$requested" ] || valid_version "$requested" || fail "invalid version: $requested"
case "$release_override" in
    ''|https://*) ;;
    *) fail "release URL must use HTTPS" ;;
esac

if ! command -v curl >/dev/null 2>&1; then
    fail "curl is required"
fi

if [ "${mode:-install}" != update ]; then
    os=$(uname -s)
    arch=$(uname -m)
    case "$os/$arch" in
        Darwin/arm64|Darwin/aarch64) target=aarch64-apple-darwin ;;
        Linux/x86_64|Linux/amd64)
            command -v getconf >/dev/null 2>&1 && getconf GNU_LIBC_VERSION >/dev/null 2>&1 ||
                fail "x86_64 Linux requires glibc; musl/Alpine is not supported"
            target=x86_64-unknown-linux-gnu
            ;;
        *) fail "unsupported platform $os/$arch (supported: macOS arm64, glibc Linux x86_64)" ;;
    esac
fi

case "$prefix" in
    /*) ;;
    *) prefix="$PWD/$prefix" ;;
esac
mkdir -p "$prefix/bin" "$prefix/lib/scatto"
toolchains="$prefix/lib/scatto"
launcher="$prefix/bin/scatto"
lock="$toolchains/.install.lock"
mkdir "$lock" 2>/dev/null || fail "cannot acquire $lock (another install or update may be running)"
download_dir=
stage=
launcher_tmp=
cleanup() {
    [ -z "$launcher_tmp" ] || rm -f "$launcher_tmp"
    [ -z "$stage" ] || rm -rf "$stage"
    [ -z "$download_dir" ] || rm -rf "$download_dir"
    rmdir "$lock"
}
trap cleanup EXIT
trap 'exit 1' HUP INT TERM

active_version=
if [ -e "$launcher" ] || [ -L "$launcher" ]; then
    [ -f "$launcher" ] && [ ! -L "$launcher" ] || fail "refusing to replace non-installer entry point: $launcher"
    [ "$(sed -n '2p; 2q' "$launcher")" = '# Managed by the Scatto installer' ] ||
        fail "refusing to replace existing file: $launcher"
    active_version=$(sed -n '3s/^# Scatto version: //p; 3q' "$launcher")
fi

if [ -n "$requested" ]; then
    version=$requested
else
    latest=$(fetch 30 --head -o /dev/null -w '%{url_effective}' "$RELEASES/latest") ||
        fail "cannot find the latest Scatto release"
    case "$latest" in
        "$RELEASES/tag/v"*) version=${latest#"$RELEASES/tag/v"} ;;
        *) fail "unexpected latest release URL: $latest" ;;
    esac
    valid_version "$version" || fail "invalid latest release version: $version"
    if [ -n "$active_version" ] && ! newer_version "$version" "$active_version"; then
        if [ "${mode:-install}" = update ] || [ "$version" != "$active_version" ]; then
            printf 'Scatto %s is already up to date.\n' "$active_version"
            exit 0
        fi
    fi
fi

command -v tar >/dev/null 2>&1 || fail "tar is required"

if command -v sha256sum >/dev/null 2>&1; then
    hash_file() { sha256sum "$1" | awk '{print $1}'; }
elif command -v shasum >/dev/null 2>&1; then
    hash_file() { shasum -a 256 "$1" | awk '{print $1}'; }
else
    fail "sha256sum or shasum is required to verify the release archive"
fi

release_base=${release_override:-"$RELEASES/download/v$version"}
archive_root="scatto-${version}-${target}"
archive_name="$archive_root.tar.gz"
archive_url="${release_base%/}/$archive_name"
download_dir=$(mktemp -d "${TMPDIR:-/tmp}/scatto-install.XXXXXX") || fail "cannot create temporary directory"

archive="$download_dir/$archive_name"
checksum="$archive.sha256"
fetch 30 -o "$checksum" "$archive_url.sha256" || fail "cannot download the SHA-256 sidecar"

expected=$(awk 'NR == 1 { print $1 }' "$checksum")
case "$expected" in
    ''|*[!0-9a-f]*) fail "invalid SHA-256 sidecar" ;;
esac
[ "${#expected}" -eq 64 ] || fail "invalid SHA-256 length in sidecar"

validate_archive() {
    tar -tzf "$archive" >"$download_dir/entries" || fail "cannot inspect release archive"
    awk -v root="$archive_root" '
        BEGIN { prefix = root "/"; count = 0 }
        {
            path = $0
            if (path == root || path == root "/") { count++; next }
            if (substr(path, 1, 1) == "/" || index(path, prefix) != 1) exit 1
            parts = split(path, component, "/")
            for (i = 1; i <= parts; i++) {
                if (component[i] == ".." || component[i] == ".") exit 1
            }
            count++
        }
        END { if (count == 0) exit 1 }
    ' "$download_dir/entries" || fail "archive contains a path outside $archive_root"
    tar -tvzf "$archive" >"$download_dir/entry-types" || fail "cannot inspect release archive entry types"
    awk 'substr($0, 1, 1) != "-" && substr($0, 1, 1) != "d" { exit 1 }' \
        "$download_dir/entry-types" || fail "archive contains a non-file entry"
}

validate_toolchain() {
    [ -d "$1" ] && [ ! -L "$1" ] || fail "missing toolchain directory: $1"
    [ -f "$1/bin/scatto" ] && [ -x "$1/bin/scatto" ] && [ ! -L "$1/bin/scatto" ] ||
        fail "toolchain is missing the executable compiler"
    [ -f "$1/bin/libscatto_runtime.a" ] && [ ! -L "$1/bin/libscatto_runtime.a" ] ||
        fail "toolchain is missing the runtime sidecar"
}

version_root="$toolchains/$version"
install_root="$version_root/$archive_root"
if [ -e "$install_root" ] || [ -L "$install_root" ]; then
    validate_toolchain "$install_root"
    marker="$install_root/.installer-archive-sha256"
    [ -f "$marker" ] && [ ! -L "$marker" ] || fail "version directory exists but is not managed by this installer: $install_root"
    installed=$(cat "$marker")
    [ "$installed" = "$expected" ] || fail "version $version is already installed from a different archive"
else
    fetch 300 -o "$archive" "$archive_url" || fail "cannot download $archive_name"
    actual=$(hash_file "$archive")
    [ "$actual" = "$expected" ] || fail "SHA-256 mismatch for $archive_name"
    validate_archive
    stage=$(mktemp -d "$toolchains/.install.XXXXXX") || fail "cannot create staging directory under $toolchains"
    tar -xzf "$archive" --no-same-owner --no-same-permissions -C "$stage" ||
        fail "cannot extract release archive"
    package="$stage/$archive_root"
    validate_toolchain "$package"
    printf '%s\n' "$expected" >"$package/.installer-archive-sha256"
    mkdir -p "$version_root"
    mv "$package" "$install_root" || fail "cannot install toolchain into $install_root"
fi

launcher_tmp=$(mktemp "$prefix/bin/.scatto-install.XXXXXX") || fail "cannot create launcher"
cat >"$launcher_tmp" <<EOF
#!/bin/sh
# Managed by the Scatto installer
# Scatto version: $version
set -eu
prefix=\$(CDPATH= cd "\$(dirname "\$0")/.." && pwd)
if [ "\${1:-}" != update ]; then
    exec "\$prefix/lib/scatto/$version/$archive_root/bin/scatto" "\$@"
fi
shift
mode=update
target=$target
EOF
sed -n '/^# Scatto installer body$/,$p' "$0" >>"$launcher_tmp"
chmod 755 "$launcher_tmp"
mv -f "$launcher_tmp" "$launcher"

printf 'Scatto %s installed at %s\n' "$version" "$launcher"
if [ "${mode:-install}" = update ]; then
    exit 0
fi
case ":${PATH:-}:" in
    *":$prefix/bin:"*) ;;
    *) printf 'Add %s/bin to PATH in your shell profile.\n' "$prefix" ;;
esac
SCATTO_INSTALLER
    mode=install sh "$bootstrap_dir/install.sh" "$@"
)

bootstrap "$@"
