#!/bin/sh
# A stand-in for scripts/backup.sh: copies of the databases, their digests and an archive.
set -e
[ "$FAKE_BACKUP" = "fails" ] && { echo "backup: broken" >&2; exit 1; }
mkdir -p "$BACKUP_DIR"
work=$(mktemp -d)
set_dir=$work/backup_1
mkdir -p "$set_dir"
n=0
for f in "$MEMORY_DB_PATH/memory.db" "$MEMORY_DB_PATH/campaigns.db" "$STRADA_HOME/hub-owners.db"; do
  n=$((n + 1))
  cp "$f" "$set_dir/$n.db"
  printf '%s\t%s\n' "$n.db" "$f" >> "$set_dir/files.tsv"
  cksum < "$f" >> "$set_dir/sums"
  echo "Database backed up: $f"
done
[ "$FAKE_BACKUP" = "no-manifest" ] || echo '{"databases":[{"backup":"1.db"}]}' > "$set_dir/databases.manifest.json"
tar -czf "$BACKUP_DIR/backup_1.tar.gz" -C "$work" backup_1
[ "$FAKE_BACKUP" = "two" ] && cp "$BACKUP_DIR/backup_1.tar.gz" "$BACKUP_DIR/backup_2.tar.gz"
rm -rf "$work"
