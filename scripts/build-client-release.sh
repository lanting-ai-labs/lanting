#!/usr/bin/env bash
set -euo pipefail

# Build the same NSH source for every supported target. Signing and upload are
# intentionally separate steps so keys never live in the repository.
for target in macos windows linux web ios android; do
  mise x nsh@0.10.0 -- nsh build apps/client --target "$target"
done
