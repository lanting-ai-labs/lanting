#!/usr/bin/env bash
set -euo pipefail

env_file="${LANTING_ENV_FILE:-deploy/selfhost.env}"
out_dir="${1:-backups/$(date -u +%Y%m%dT%H%M%SZ)}"
mkdir -p "$out_dir"

set -a
# shellcheck disable=SC1090
source "$env_file"
set +a

docker compose --env-file "$env_file" -f deploy/compose.yaml exec -T postgres \
  pg_dump -U postgres -Fc lanting >"$out_dir/postgres.dump"
docker compose --env-file "$env_file" -f deploy/compose.yaml exec -T minio \
  tar -C /data -cf - . >"$out_dir/minio-data.tar"
echo "backup written to $out_dir"
