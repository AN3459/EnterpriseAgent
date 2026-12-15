.PHONY: dev dev-win build test test-rust test-desktop smoke format rust-cache-report rust-test-case rust-test-related rust-test-workspace

build:
	cargo build --release -p ea-daemon
	cd apps/desktop && npm run build

dev:
	./scripts/dev.sh

dev-win:
	powershell -NoProfile -ExecutionPolicy Bypass -File scripts/dev.ps1

rust-cache-report:
	python3 scripts/rust-cache-report.py

rust-test-case:
	python3 scripts/rust-test.py --scope case --jobs 4 $(ARGS)

rust-test-related:
	python3 scripts/rust-test.py --scope related --jobs 4 $(ARGS)

rust-test-workspace:
	python3 scripts/rust-test.py --scope workspace --jobs 4 --no-fail-fast $(ARGS)

test-rust:
	python3 scripts/rust-test.py --scope workspace --jobs 4 --no-fail-fast

test-desktop:
	cd apps/desktop && npm test

test: test-rust test-desktop

smoke: build
	cd apps/desktop && npm run smoke

format:
	cd apps/desktop && npm run format
