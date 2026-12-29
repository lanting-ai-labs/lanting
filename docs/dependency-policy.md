# Dependency and NSH upgrade policy

- Rust dependency upgrades and NSH runtime upgrades land in dedicated pull
  requests; feature work does not silently mix lockfile or runtime bumps.
- `nsh` is pinned to `0.11.1` in scripts and CI. Upgrade it only after
  `nsh check`, `nsh test` and `nsh compat`/package validation pass on all
  available hosts.
- New crates must be available in the approved registry/cache, pass
  `cargo deny check licenses`, and not introduce GPL/AGPL/SSPL dependencies.
- Native nshm changes (`apps/client/ext/client-native`) require rebuilding the
  desktop/mobile shell; TSX-only changes remain eligible for signed OTA.
- Security advisories are handled as focused patches and can bypass the normal
  upgrade cadence.
