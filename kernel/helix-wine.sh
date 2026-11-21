#!/bin/sh
# W2 (docs/ampliacion.md): a program of Windows, on Wine, for the person who runs it. It is what the
# .desktop files of Inicio run (/usr/bin/helix-wine on the sealed disk; BusyBox's sh and tools).
#
#   helix-wine PROGRAM [ARGUMENTS...]
#
# - The prefix (Wine's drive C: and registry) is the person's, ~/.wine. The first time, or when the
#   template is another one, it is made from the template of the sealed disk
#   (/usr/lib/helix/wine-prefix, made once by Wine's wineboot, lab/wine/prefix.sh): dosdevices (c:
#   and z:), the folders of drive_c for real and each of its files a link to the template's (Wine
#   reads them, and maps their code, from the sealed disk), and the registry copied, with the
#   template's user changed for the person. Windows' Documents is a link to ~/Documentos. A new
#   template makes the links again, and keeps the person's registry and files.
# - The program runs in ~/Documentos (Wine 9.0's "Save as" starts in the current folder), with
#   WINEPREFIX and WINEDEBUG=-all; what it and Wine write goes to
#   $XDG_RUNTIME_DIR/helix-wine-NAME.log, and a last line says how it ended.
set -u
TEMPLATE=/usr/lib/helix/wine-prefix
WINE=/usr/lib/wine/wine64
bb() { busybox "$@"; }

if [ $# -lt 1 ]; then
  echo "usage: helix-wine PROGRAM [ARGUMENTS...]" >&2
  exit 2
fi
if [ -z "${HOME:-}" ] || [ ! -d "$HOME" ]; then
  echo "helix-wine: no home" >&2
  exit 2
fi
me=$(bb id -un 2> /dev/null)
case "$me" in
  '' | *[!a-z0-9_-]*)
    echo "helix-wine: not a name Wine can use: $me" >&2
    exit 2
    ;;
esac
PFX=$HOME/.wine
DOCS=$HOME/Documentos

# The template's version and its user, one line: "VERSION USER".
want=$(bb cat "$TEMPLATE/.helix-template" 2> /dev/null) || {
  echo "helix-wine: no template at $TEMPLATE" >&2
  exit 2
}
template_user=${want#* }
have=$(bb cat "$PFX/.helix-template" 2> /dev/null)

make_prefix() {
  bb mkdir -p "$PFX/dosdevices" "$DOCS" || return 1
  bb ln -sfn ../drive_c "$PFX/dosdevices/c:" && bb ln -sfn / "$PFX/dosdevices/z:" || return 1
  # The links into another template go; the folders and what the person wrote stay.
  if [ -d "$PFX/drive_c" ]; then
    bb find "$PFX/drive_c" -type l | while read -r link; do
      case "$(bb readlink "$link")" in
        "$TEMPLATE"/*) bb rm -f "$link" ;;
      esac
    done
  fi
  bb cp -Rsf "$TEMPLATE/drive_c" "$PFX/" || return 1
  # The folders come with the template's permissions: the person writes in their own.
  bb find "$PFX/drive_c" -type d -exec busybox chmod u+w {} + || return 1
  users=$PFX/drive_c/users
  if [ "$me" != "$template_user" ] && [ -d "$users/$template_user" ]; then
    if [ -d "$users/$me" ]; then
      bb rm -rf "$users/$template_user"
    else
      bb mv "$users/$template_user" "$users/$me" || return 1
    fi
  fi
  bb mkdir -p "$users/$me"
  if [ ! -L "$users/$me/Documents" ]; then
    bb rmdir "$users/$me/Documents" 2> /dev/null
    bb ln -s "$DOCS" "$users/$me/Documents" || return 1
  fi
  # The registry: the person's from the first time on; the template's user is the person.
  for reg in system.reg user.reg userdef.reg; do
    [ -n "$have" ] && [ -f "$PFX/$reg" ] && continue
    bb sed -e 's/\\\\users\\\\'"$template_user"'\\\\/\\\\users\\\\'"$me"'\\\\/g' \
      -e 's/\\\\users\\\\'"$template_user"'"/\\\\users\\\\'"$me"'"/g' "$TEMPLATE/$reg" > "$PFX/$reg.new" \
      && bb mv "$PFX/$reg.new" "$PFX/$reg" || return 1
  done
  bb cp "$TEMPLATE/.update-timestamp" "$PFX/.update-timestamp" || return 1
  echo "$want" > "$PFX/.helix-template"
}

if [ "$have" != "$want" ]; then
  make_prefix || {
    echo "helix-wine: could not make the prefix $PFX" >&2
    exit 2
  }
fi

name=$(bb basename "$1" .exe)
log=${XDG_RUNTIME_DIR:-/tmp}/helix-wine-$name.log
bb mkdir -p "$DOCS"
cd "$DOCS" || exit 2
export WINEPREFIX="$PFX" WINEDEBUG=-all
"$WINE" "$@" > "$log" 2>&1 < /dev/null
code=$?
echo "helix-wine: $name ended with $code" >> "$log"
exit $code
