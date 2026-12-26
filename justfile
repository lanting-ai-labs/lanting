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
