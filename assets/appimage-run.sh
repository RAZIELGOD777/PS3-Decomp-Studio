#!/bin/sh
# Starts the game inside this AppImage. Made by the PS3 Decomp Studio.
#   --window            in a window instead of full screen
#   --game FOLDER       use this game folder (the one with PS3_GAME) and remember it
#   --installfw FILE    install the PS3 system software (PS3UPDAT.PUP)
HERE="$(dirname "$(readlink -f "$0")")"
. "$HERE/game.conf"   # TITLE, KEY, BOOT

DATA="${XDG_DATA_HOME:-$HOME/.local/share}/ps3-appimage/$KEY"
say() {
  if command -v zenity >/dev/null 2>&1; then zenity --error --no-markup --title="$TITLE" --text="$1" 2>/dev/null
  elif command -v kdialog >/dev/null 2>&1; then kdialog --title "$TITLE" --error "$1" 2>/dev/null
  else command -v notify-send >/dev/null 2>&1 && notify-send "$TITLE" "$1"; fi
  echo "$1" >&2
}
# prints the EBOOT.BIN of a game folder
boot_of() {
  for f in "$1/PS3_GAME/USRDIR/EBOOT.BIN" "$1/USRDIR/EBOOT.BIN" "$1/EBOOT.BIN"; do
    [ -f "$f" ] && { printf '%s\n' "$f"; return 0; }
  done
  return 1
}

FS=--fullscreen; PUP=; PICK=
while [ $# -gt 0 ]; do
  case "$1" in
    --window) FS= ;;
    --game) PICK="$2"; [ $# -gt 1 ] && shift ;;
    --installfw) PUP="$2"; [ $# -gt 1 ] && shift ;;
    *) echo "unknown option: $1 (known: --window, --game FOLDER, --installfw FILE)" >&2; exit 2 ;;
  esac
  shift
done

mkdir -p "$DATA/rpcs3" "$DATA/cache" || { say "Can't write to $DATA"; exit 1; }
[ -f "$DATA/rpcs3/config.yml" ] || cp "$HERE/config.yml" "$DATA/rpcs3/config.yml"
# no RPCS3 welcome window over the game
[ -f "$DATA/rpcs3/GuiConfigs/CurrentSettings.ini" ] || { mkdir -p "$DATA/rpcs3/GuiConfigs" && printf '[main_window]\ninfoBoxEnabledWelcome=false\n' > "$DATA/rpcs3/GuiConfigs/CurrentSettings.ini"; }
# RPCS3 has to be able to write to its folders, so the system software is copied out once
if [ ! -e "$DATA/rpcs3/dev_flash/sys/external/liblv2.sprx" ] && [ -d "$HERE/dev_flash" ]; then
  rm -rf "$DATA/rpcs3/dev_flash.part"
  cp -r "$HERE/dev_flash" "$DATA/rpcs3/dev_flash.part" && chmod -R u+rwX "$DATA/rpcs3/dev_flash.part" \
    && rm -rf "$DATA/rpcs3/dev_flash" && mv "$DATA/rpcs3/dev_flash.part" "$DATA/rpcs3/dev_flash" \
    || { say "Not enough space for the PS3 system software in $DATA"; exit 1; }
fi

# its own settings and saves: an installed RPCS3 is never touched.
# APPIMAGE is unset so that RPCS3's updater can't take this file for its own.
export XDG_CONFIG_HOME="$DATA" XDG_CACHE_HOME="$DATA/cache"
unset APPIMAGE
if [ -n "$PUP" ]; then exec "$HERE/rpcs3/AppRun" --headless --installfw "$PUP"; fi
if [ ! -e "$DATA/rpcs3/dev_flash/sys/external/liblv2.sprx" ]; then
  say "The PS3 system software is missing. Download PS3UPDAT.PUP from PlayStation's site, then run this AppImage once in a terminal with: --installfw PS3UPDAT.PUP"
  exit 1
fi

if [ -n "$BOOT" ]; then
  GAME="$HERE/$BOOT"
else
  ASKED="$PICK"
  [ -n "$PICK" ] || PICK="$(cat "$DATA/game-folder" 2>/dev/null)"
  GAME="$(boot_of "$PICK")"
  [ -n "$GAME" ] || [ -z "$ASKED" ] || { say "No PS3 game in this folder: $PICK"; exit 1; }
  if [ -z "$GAME" ]; then
    ASK="$TITLE: pick the game folder (the one with PS3_GAME)"
    if command -v zenity >/dev/null 2>&1; then PICK="$(zenity --file-selection --directory --title="$ASK" 2>/dev/null)"
    elif command -v kdialog >/dev/null 2>&1; then PICK="$(kdialog --title "$ASK" --getexistingdirectory "$HOME" 2>/dev/null)"
    else say "Start this AppImage once with: --game FOLDER (the folder with PS3_GAME)"; exit 1; fi
    [ -n "$PICK" ] || exit 1
    GAME="$(boot_of "$PICK")"
  fi
  [ -n "$GAME" ] || { say "No PS3 game in this folder: $PICK"; exit 1; }
  (cd "$PICK" && pwd) > "$DATA/game-folder"
  case "$GAME" in /*) ;; *) GAME="$(pwd)/$GAME" ;; esac
fi
exec "$HERE/rpcs3/AppRun" --no-gui $FS "$GAME"
