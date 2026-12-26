#!/usr/bin/env bash
set -euo pipefail

env_file="${LANTING_ENV_FILE:-deploy/selfhost.env}"
backup_dir="${1:?usage: restore-selfhost.sh BACKUP_DIR}"

test -f "$backup_dir/postgres.dump"
test -f "$backup_dir/minio-data.tar"

docker compose --env-file "$env_file" -f deploy/compose.yaml exec -T postgres \
  pg_restore -U postgres -d lanting --clean --if-exists <"$backup_dir/postgres.dump"
docker compose --env-file "$env_file" -f deploy/compose.yaml exec -T minio \
  tar -C /data -xf - <"$backup_dir/minio-data.tar"
echo "restore complete; restart server and worker"
