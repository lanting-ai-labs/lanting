default: check

fmt:
    cargo fmt --all

lint:
    cargo clippy --all-targets -- -D warnings

test:
    cargo test --workspace

build:
    cargo build --workspace

check: fmt lint test

nsh-check:
    PATH="$HOME/.local/bin:$PATH" mise x nsh@0.11.1 -- nsh check apps/client

nsh-test:
    PATH="$HOME/.local/bin:$PATH" mise x nsh@0.11.1 -- nsh test apps/client

perf:
    scripts/perf-baseline.sh

release *targets:
    scripts/build-client-release.sh {{targets}}
