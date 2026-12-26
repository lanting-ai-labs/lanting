#!/usr/bin/env bash
set -euo pipefail

# Build the same NSH source for every supported target. Signing and upload are
# intentionally separate steps so keys never live in the repository.
mkdir -p dist/client
for target in macos windows linux web ios android; do
  mise x nsh@0.10.0 -- nsh build apps/client --target "$target"
done

# Produce a deterministic manifest for release artifacts. If a signing key is
# supplied out-of-band, attach a detached SHA-256 signature as well.
find apps/client -type f \( -name '*.app' -o -name '*.exe' -o -name '*.deb' -o -name '*.ipa' -o -name '*.apk' -o -name '*.nshpkg' \) \
  -print0 | sort -z | xargs -0 sha256sum > dist/client/SHA256SUMS
if [[ -n "${LANTING_RELEASE_SIGNING_KEY:-}" ]]; then
  openssl dgst -sha256 -sign "$LANTING_RELEASE_SIGNING_KEY" \
    -out dist/client/SHA256SUMS.sig dist/client/SHA256SUMS
else
  echo "LANTING_RELEASE_SIGNING_KEY is unset; manifest was not signed" >&2
fi
