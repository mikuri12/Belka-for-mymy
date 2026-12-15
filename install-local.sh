#!/bin/sh
set -eu
export LC_ALL=C

ROOT=$(CDPATH='' cd "$(dirname "$0")" && pwd)
PREFIX=${BELKA_INSTALL_PREFIX:-$HOME/.local/belka}
BIN=${BELKA_INSTALL_BIN:-$HOME/.local/bin}
SYSTEM=0
case ${1:-} in
    --system)
        [ "$(id -u)" -eq 0 ] || { printf 'Usá doas sh %s --system\n' "$0" >&2; exit 1; }
        PREFIX=/usr/local/belka
        BIN=/usr/local/bin
        SYSTEM=1
        ;;
    ''|--user) ;;
    *) printf 'Uso: sh install-local.sh [--user|--system]\n' >&2; exit 1 ;;
esac

for tool in cargo rustc timeout curl sha256sum tar; do
    command -v "$tool" >/dev/null 2>&1 || { printf 'Falta %s\n' "$tool" >&2; exit 1; }
done

WORK=$(mktemp -d "${TMPDIR:-/tmp}/belka-install.XXXXXX")
trap 'rm -rf "$WORK"' 0
trap 'exit 1' HUP INT TERM

cargo build --release --locked --manifest-path "$ROOT/nix/Cargo.toml" --target-dir "$ROOT/nix/target"

BWRAP=${BELKA_NIX_BWRAP:-}
if [ -z "$BWRAP" ]; then
    for candidate in "$PREFIX/libexec/bwrap" "$(command -v bwrap || true)" /usr/local/belka/libexec/bwrap; do
        [ -x "$candidate" ] || continue
        # Un lanzador de Belka volvería a invocar este mismo bwrap.
        [ "$(head -c 4 "$candidate")" = "$(printf '\177ELF')" ] || continue
        BWRAP=$candidate
        break
    done
fi
if [ -z "$BWRAP" ]; then
    printf 'Compilando bubblewrap 0.13.1 para ejecutar paquetes sin /nix en el anfitrión...\n'
    curl -fL --connect-timeout 15 --max-time 120 -o "$WORK/bwrap.tar.xz" \
        https://github.com/containers/bubblewrap/releases/download/v0.13.1/bubblewrap-0.13.1.tar.xz
    printf '0e85c8702248b8dd64144f594147553650cdd0e4c951690345faace79c217c4d  %s\n' \
        "$WORK/bwrap.tar.xz" | sha256sum -c -
    tar -xJf "$WORK/bwrap.tar.xz" -C "$WORK"
    meson setup "$WORK/build" "$WORK/bubblewrap-0.13.1" -Dtests=false -Dman=disabled \
        -Dselinux=disabled -Dbash_completion=disabled -Dzsh_completion=disabled
    ninja -C "$WORK/build"
    BWRAP=$WORK/build/bwrap
fi
if ! "$BWRAP" \
    --ro-bind /usr /usr \
    --ro-bind /lib /lib \
    --ro-bind /lib64 /lib64 \
    --symlink /usr/bin /bin \
    --dev /dev \
    /usr/bin/true; then
    printf 'No se pudo ejecutar bubblewrap. Verificá que los espacios de nombres de usuario estén habilitados.\n' >&2
    exit 1
fi

mkdir -p "$PREFIX/libexec" "$BIN"
if [ "$BWRAP" != "$PREFIX/libexec/bwrap" ]; then
    install -m 755 "$BWRAP" "$PREFIX/libexec/bwrap"
fi
install -m 755 "$ROOT/nix/target/release/belka-nix" "$PREFIX/libexec/belka-nix"
install -m 644 "$ROOT/libexec/belka-nix.sh" "$ROOT/libexec/belka_nix.py" "$PREFIX/libexec/"
install -m 755 "$ROOT/bin/belka" "$PREFIX/libexec/belka-cli"
if [ -f "$ROOT/bin/belka-ui.sh" ]; then
    install -m 755 "$ROOT/bin/belka-ui.sh" "$PREFIX/libexec/belka-ui.sh"
fi
{
    printf '%s\n' '#!/bin/sh'
    printf "export BELKA_MODULE_DIR='%s/libexec'\n" "$(printf '%s' "$PREFIX" | sed "s/'/'\\\\''/g")"
    if [ "$SYSTEM" -eq 1 ]; then
        cat <<'ENV'
export BELKA_SYSTEM=1
export BELKA_SYSTEM_BIN=/usr/local/bin
export BELKA_PREFIX=/usr/local/belka
export BELKA_STATE_DIR=/var/lib/belka
export BELKA_CACHE_DIR=/var/cache/belka
export BELKA_TOML=/etc/belka/belka.toml
export BELKA_LOCK=/etc/belka/belka.lock
ENV
    else
        printf '%s\n' 'export BELKA_PREFIX=${BELKA_PREFIX:-${BELKA_MODULE_DIR%/libexec}}'
    fi
    printf '%s\n' 'exec "$BELKA_MODULE_DIR/belka-cli" "$@"'
} > "$WORK/belka"
install -m 755 "$WORK/belka" "$BIN/belka.new"
mv -f "$BIN/belka.new" "$BIN/belka"
if [ "$SYSTEM" -eq 1 ]; then
    CONFIG=/etc/belka
    PROFILE=/etc/profile.d/belka.sh
    printf 'export PATH="/usr/local/bin:/usr/local/belka/bin:$PATH"\n' > "$PROFILE"
    chmod 644 "$PROFILE"
    if [ -d /usr/share/zoneinfo ]; then
        if [ -L /etc/zoneinfo ] && [ ! -e /etc/zoneinfo ]; then
            rm -f /etc/zoneinfo
        fi
        if [ ! -e /etc/zoneinfo ] && [ ! -L /etc/zoneinfo ]; then
            # Nixpkgs Steam's FHS wrapper binds /etc/zoneinfo from the host.
            ln -s /usr/share/zoneinfo /etc/zoneinfo
        fi
    fi
    if command -v fish >/dev/null 2>&1; then
        mkdir -p /etc/fish/conf.d
        printf 'fish_add_path -gpm /usr/local/bin /usr/local/belka/bin\n' > /etc/fish/conf.d/belka.fish
        chmod 644 /etc/fish/conf.d/belka.fish
    fi
else
    CONFIG=${XDG_CONFIG_HOME:-$HOME/.config}/belka
fi
mkdir -p "$CONFIG"
if [ ! -e "$CONFIG/belka.toml" ]; then
    printf 'repos = []\npackages = []\nnix = []\n\n[external]\n\n[switch]\nkeep_generations = 2\n' > "$CONFIG/belka.toml"
fi
printf '\nInstalado: %s/belka\nLos nombres normales usan el índice de Belka.\n' "$BIN"
printf 'Para Nix, indicá la fuente: %s/belka install nix:hello\n' "$BIN"
