.PHONY: dev build test test-rust test-desktop smoke format

build:
	cargo build --release -p ea-daemon
	cd apps/desktop && npm run build

dev:
	./scripts/dev.sh

test-rust:
	cargo test --workspace

test-desktop:
	cd apps/desktop && npm test

test: test-rust test-desktop

smoke: build
	cd apps/desktop && npm run smoke

format:
	cd apps/desktop && npm run format
