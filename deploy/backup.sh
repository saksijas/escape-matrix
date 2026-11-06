#!/usr/bin/env bash
# Room backup (v0 Task 14): room.db through SQLite's online backup (safe
# under WAL while the room runs) plus a tarball of exports/, kept 14 days.
# Installed as /usr/local/bin/room-backup.sh; run by room-backup.timer.
#
# Refuses, writing nothing, when the secrets file /etc/room/room.env is
# readable or writable by anyone but its owner (looser than 0600) or is not
# owned by `room`. It never reads the file's contents.
#
# Test-only overrides (production uses the defaults):
#   ROOM_ENV_FILE    the secrets file to check   (/etc/room/room.env)
#   ROOM_ENV_OWNER   the owner it must have      (room)
#   ROOM_DATA_DIR    holds room.db and exports/  (/var/lib/room)
#   ROOM_BACKUP_DIR  where backups go            (/var/backups/room)
set -euo pipefail
umask 077

env_file="${ROOM_ENV_FILE:-/etc/room/room.env}"
env_owner="${ROOM_ENV_OWNER:-room}"
data_dir="${ROOM_DATA_DIR:-/var/lib/room}"
backup_dir="${ROOM_BACKUP_DIR:-/var/backups/room}"
keep_days=14

die() {
  echo "room-backup: $*" >&2
  exit 1
}

[[ -f "$env_file" ]] || die "no secrets file at $env_file"

# GNU stat (Linux) first, BSD stat (macOS, for the tests) second.
if ! meta="$(stat -c '%a %U' "$env_file" 2>/dev/null)"; then
  meta="$(stat -f '%Lp %Su' "$env_file")" || die "cannot stat $env_file"
fi
mode="${meta%% *}"
owner="${meta#* }"
if (( (8#$mode & 8#177) != 0 )); then
  die "$env_file has mode $mode, looser than 0600; run: chmod 0600 $env_file"
fi
if [[ "$owner" != "$env_owner" ]]; then
  die "$env_file is owned by $owner, not $env_owner; run: chown $env_owner $env_file"
fi

# The `.backup` dot-command below quotes its target in single quotes.
case "$backup_dir" in
  *"'"*) die "backup dir $backup_dir contains a single quote; refusing" ;;
esac

command -v sqlite3 >/dev/null || die "sqlite3 is not installed (apt install sqlite3)"
db="$data_dir/room.db"
[[ -f "$db" ]] || die "no room.db in $data_dir"

mkdir -p "$backup_dir"
stamp="$(date -u +%Y%m%dT%H%M%SZ)"
db_out="$backup_dir/room-$stamp.db"
tmp="$backup_dir/.room-$stamp.db.partial"
trap 'rm -f "$tmp" "$backup_dir/.exports-$stamp.tar.gz.partial"' EXIT

# The online backup API copies a consistent snapshot, WAL included.
sqlite3 "$db" ".backup '$tmp'"
check="$(sqlite3 "$tmp" 'PRAGMA integrity_check;')"
[[ "$check" == "ok" ]] || die "backup failed its integrity check: $check"
mv "$tmp" "$db_out"

if [[ -d "$data_dir/exports" ]]; then
  tar_tmp="$backup_dir/.exports-$stamp.tar.gz.partial"
  tar -C "$data_dir" -czf "$tar_tmp" exports
  mv "$tar_tmp" "$backup_dir/exports-$stamp.tar.gz"
fi

# Keep 14 days: delete backups 14 days old or older.
find "$backup_dir" -maxdepth 1 -type f \( -name 'room-*.db' -o -name 'exports-*.tar.gz' \) \
  -mtime +$((keep_days - 1)) -delete

echo "room-backup: $db_out"
