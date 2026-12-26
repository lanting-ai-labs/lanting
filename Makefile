CARGO ?= cargo

.PHONY: fmt lint test build check

fmt:
	$(CARGO) fmt --all

lint:
	$(CARGO) clippy --all-targets -- -D warnings

test:
	$(CARGO) test --workspace

build:
	$(CARGO) build --workspace

check:
	$(CARGO) check --workspace --all-targets
