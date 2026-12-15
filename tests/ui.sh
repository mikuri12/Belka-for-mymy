#!/bin/sh
# tests/ui.sh - pruebas de belka-ui.sh: color forzado, sin color, quiet
#               y columnas de paquetes. POSIX sh, sin dependencias.
# Se ejecuta de forma independiente: sh tests/ui.sh
set -u

UI_LIB=$(CDPATH='' cd "$(dirname "$0")/../bin" && pwd)/belka-ui.sh
[ -f "$UI_LIB" ] || { echo "no se encuentra $UI_LIB" >&2; exit 2; }

T=$(mktemp -d "${TMPDIR:-/tmp}/belka-ui.XXXXXX" 2>/dev/null) ||
    T="${TMPDIR:-/tmp}/belka-ui.$$"
mkdir -p "$T"
trap 'rm -rf "$T"' 0

ESC=$(printf '\033')

PASS=0
FAIL=0

ok() { printf 'ok   - %s\n' "$1"; PASS=$((PASS + 1)); }
bad() { printf 'FAIL - %s\n' "$1"; FAIL=$((FAIL + 1)); }

. "$UI_LIB"

# Elimina secuencias SGR para comparar solo el texto visible.
strip() {
  sed "s/${ESC}\[[0-9;]*m//g"
}

# Devuelve 0 si el archivo contiene un byte ESC (color activo).
has_esc() {
  grep -q "${ESC}" "$1"
}

# --------------------------------------------------------------------------
# 1) color forzado: BELKA_COLOR=always activa SGR aunque no haya TTY
# --------------------------------------------------------------------------
BELKA_COLOR=always
NO_COLOR=
TERM=xterm
BELKA_QUIET=0
belka_ui_init
ui_step 'instalando helix' > "$T/t.out" 2>&1
if has_esc "$T/t.out"; then
  ok 'color forzado emite secuencias SGR'
else
  bad 'color forzado deberia emitir SGR'
fi
vis=$(strip < "$T/t.out")
[ "$vis" = '>>> instalando helix' ] \
  && ok 'color forzado: texto del paso correcto' \
  || bad "color forzado: texto inesperado [$vis]"

# --------------------------------------------------------------------------
# 2) nunca / no-color: nunca hay secuencias SGR
# --------------------------------------------------------------------------
BELKA_COLOR=never
NO_COLOR=
TERM=xterm
BELKA_QUIET=0
belka_ui_init
ui_step 'instalando helix' > "$T/t.out" 2>&1
if has_esc "$T/t.out"; then
  bad 'BELKA_COLOR=never no deberia tener color'
else
  ok 'BELKA_COLOR=never sin color'
fi

# NO_COLOR=1 (modo auto)
BELKA_COLOR=auto
NO_COLOR=1
TERM=xterm
belka_ui_init
ui_info 'datos' > "$T/t.out" 2>&1
if has_esc "$T/t.out"; then
  bad 'NO_COLOR=1 no deberia tener color'
else
  ok 'NO_COLOR=1 sin color'
fi

# TERM=dumb (modo auto)
BELKA_COLOR=auto
NO_COLOR=
TERM=dumb
belka_ui_init
ui_info 'datos' > "$T/t.out" 2>&1
if has_esc "$T/t.out"; then
  bad 'TERM=dumb no deberia tener color'
else
  ok 'TERM=dumb sin color'
fi

# auto sin TTY (salida capturada): sin color
BELKA_COLOR=auto
NO_COLOR=
TERM=xterm
BELKA_QUIET=0
belka_ui_init
ui_info 'datos' > "$T/t.out" 2>&1
if has_esc "$T/t.out"; then
  bad 'auto sin TTY no deberia tener color'
else
  ok 'auto sin TTY sin color'
fi

# --------------------------------------------------------------------------
# 3) BELKA_QUIET=1 silencia step, info y total; warn/err siguen en stderr
# --------------------------------------------------------------------------
BELKA_COLOR=never
BELKA_QUIET=1
NO_COLOR=
TERM=xterm
belka_ui_init
ui_step 'deberia silenciarse' > "$T/t.out" 2>&1
ui_info 'tampoco' >> "$T/t.out" 2>&1
ui_total 1 0 0 0 >> "$T/t.out" 2>&1
if [ -s "$T/t.out" ]; then
  bad 'BELKA_QUIET=1 no silencio step/info/total'
else
  ok 'BELKA_QUIET=1 silencia step/info/total'
fi

# avisos y errores siguen emitiéndose a stderr aun con quiet
BELKA_QUIET=1
belka_ui_init
ui_warn 'aviso real' > "$T/t.out" 2> "$T/t.err"
ui_err 'error real' >> "$T/t.out" 2> "$T/t.err"
if [ -s "$T/t.err" ]; then
  ok 'quiet no silencia warn/err (stderr)'
else
  bad 'quiet deberia dejar pasar warn/err'
fi

# --------------------------------------------------------------------------
# 4) columnas de paquetes
# --------------------------------------------------------------------------
BELKA_COLOR=never
BELKA_QUIET=0
NO_COLOR=
TERM=xterm
belka_ui_init

ui_pkg N helix 25.07.1 github:helix-editor/helix > "$T/t.out"
vis=$(strip < "$T/t.out")
case "$vis" in
  '[N] helix'*) ok 'ui_pkg N imprime estado y nombre' ;;
  *) bad "ui_pkg N inicio inesperado [$vis]" ;;
esac

ui_pkg U helix 25.07.1 '' > "$T/t.out"
vis=$(strip < "$T/t.out")
case "$vis" in
  '[U] helix'*) ok 'ui_pkg U imprime estado actualiza' ;;
  *) bad "ui_pkg U inicio inesperado [$vis]" ;;
esac

ui_pkg R helix 25.07.1 '' > "$T/t.out"
vis=$(strip < "$T/t.out")
case "$vis" in
  '[R] helix'*) ok 'ui_pkg R imprime estado elimina' ;;
  *) bad "ui_pkg R inicio inesperado [$vis]" ;;
esac

ui_pkg K helix 25.07.1 '' > "$T/t.out"
vis=$(strip < "$T/t.out")
case "$vis" in
  '[K] helix'*) ok 'ui_pkg K imprime estado sin cambios' ;;
  *) bad "ui_pkg K inicio inesperado [$vis]" ;;
esac

# estado vacio deja hueco de 4 espacios para alinear con las lineas con estado
ui_pkg '' helix 25.07.1 '' > "$T/t.out"
vis=$(strip < "$T/t.out")
case "$vis" in
  '    helix'*) ok 'ui_pkg sin estado deja hueco alineado' ;;
  *) bad "ui_pkg estado vacio inesperado [$vis]" ;;
esac

# sin version ni detalle: nombre sin relleno de 20 columnas
ui_pkg N helix '' '' > "$T/t.out"
vis=$(strip < "$T/t.out")
[ "$vis" = '[N] helix' ] \
  && ok 'ui_pkg sin version imprime nombre sin padding' \
  || bad "ui_pkg sin version inesperado [$vis]"

# ui_total omite los contadores en cero
ui_total 0 0 0 0 > "$T/t.out"
vis=$(strip < "$T/t.out")
[ "$vis" = ' * Total: sin cambios' ] \
  && ok 'ui_total todo cero muestra sin cambios' \
  || bad "ui_total cero inesperado [$vis]"

ui_total 1 2 0 3 > "$T/t.out"
vis=$(strip < "$T/t.out")
[ "$vis" = ' * Total: [N] 1  [U] 2  [K] 3' ] \
  && ok 'ui_total omite ceros' \
  || bad "ui_total mixto inesperado [$vis]"

# ui_head y ui_legend
ui_head 'ESTADOS' > "$T/t.out"
vis=$(strip < "$T/t.out")
[ "$vis" = 'ESTADOS' ] \
  && ok 'ui_head imprime titulo' \
  || bad "ui_head inesperado [$vis]"

ui_legend > "$T/t.out" 2>&1
l1=$(sed -n '1p' "$T/t.out")
l2=$(sed -n '2p' "$T/t.out")
[ "$l1" = 'ESTADOS' ] \
  && ok 'ui_legend: titulo ESTADOS' \
  || bad "ui_legend linea 1 inesperada [$l1]"
[ "$l2" = '  [N] nuevo   [U] actualiza   [R] elimina   [K] sin cambios' ] \
  && ok 'ui_legend: lista de estados' \
  || bad "ui_legend linea 2 inesperada [$l2]"

printf '\n%d pruebas, %d fallos\n' "$PASS" "$FAIL"
[ "$FAIL" -eq 0 ]
