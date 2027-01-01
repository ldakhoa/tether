# One place to build, run and check Tether. `make` or `make help` lists the commands.
#
# Every build and test run here goes through Scripts/heavy.sh (one at a time on this Mac, at low
# priority) with at most JOBS parallel jobs, so the commands are safe on a Mac that several people
# or agents share. The scripts in Scripts/ still work on their own; this file only strings them
# together in the right order.
#
# Written for the GNU Make 3.81 that macOS ships.

SHELL := /bin/bash
.SHELLFLAGS := -euo pipefail -c
.DEFAULT_GOAL := help
# The steps of a command run in the order written; parallelism belongs to the tools, through JOBS.
.NOTPARALLEL:

export PATH := /opt/homebrew/bin:$(HOME)/.cargo/bin:$(PATH)

# Parallel jobs given to cargo, swift and xcodebuild.
JOBS ?= 8
PREFIX ?= $(HOME)/.local
# Extra arguments for the commands that take them (release, install-ios, icon, objc-probe).
ARGS ?=

HEAVY := Scripts/heavy.sh
# For the commands that also run on Linux, where heavy.sh does not.
ON_MAC_HEAVY := $(if $(filter Darwin,$(shell uname -s)),$(HEAVY))
WEB := Packages/TetherRemote/Web
PREVIEW_LAYOUT := Tools/tether-preview/layout-mcp
# Skips whole-program optimization of the Rust libraries (see Scripts/lib/rust-bindings.sh).
# `make core RUST_FAST=` builds them the way a release does.
RUST_FAST ?= 1
DERIVED := Derived
WORKSPACE := Tether.xcworkspace
IOS_WORKSPACE := iOS/TetherMobile.xcworkspace
APP := $(DERIVED)/Build/Products/Debug/Tether.app
CORE_FRAMEWORK := Packages/TetherAgent/Frameworks/TetherCoreRust.xcframework
REMOTE_FRAMEWORK := Packages/TetherRemote/Frameworks/TetherRemoteRust.xcframework
# The project signs ad hoc, so the app builds without an Apple developer account. macOS then
# takes every rebuilt app for a new one and asks again for camera access (the live mirror of a
# device on USB) and the other permissions. With TETHER_DEVELOPMENT_TEAM set, the app is signed
# with that team's Apple Development certificate and keeps its permissions across builds.
SIGNING := $(if $(TETHER_DEVELOPMENT_TEAM),CODE_SIGN_IDENTITY="Apple Development" DEVELOPMENT_TEAM=$(TETHER_DEVELOPMENT_TEAM),)

XCODEBUILD := $(HEAVY) xcodebuild -jobs $(JOBS) -workspace $(WORKSPACE) -scheme Tether \
	-destination platform=macOS -derivedDataPath $(DERIVED) $(SIGNING)

# DEBUG=1 builds the Rust code unoptimized, which compiles faster.
BINDINGS_FLAG := $(if $(DEBUG),--debug,)

##@ Start here

.PHONY: help
help: ## List these commands
	@awk 'BEGIN { FS = ":.*## " } \
		/^##@ / { printf "\n%s\n", substr($$0, 5); next } \
		/^[a-z][a-z-]*:.*## / { printf "  make %-16s %s\n", $$1, $$2 }' $(MAKEFILE_LIST)
	@printf '\nOptions: JOBS=<n> (default 8), DEBUG=1 (faster Rust builds), PACKAGE=<name>,\n'
	@printf 'FILTER=<test name>, DEVICE=<name>, ARGS="<arguments passed on>".\n'
	@printf 'Each script in Scripts/ and App/Scripts/ explains itself in the comment at its top.\n'

.PHONY: doctor
doctor: ## Check Xcode, Tuist, Rust and the browser build tools
	@ok=1; \
	need() { \
		if command -v "$$1" >/dev/null; then printf '  ok       %s\n' "$$1"; \
		else printf '  missing  %s: %s\n' "$$1" "$$2"; ok=0; fi; \
	}; \
	need xcodebuild "install Xcode and run: sudo xcode-select -s /Applications/Xcode.app"; \
	need tuist "see https://tuist.dev"; \
	need cargo "install Rust from https://rustup.rs"; \
	need node "install Node.js 22.18 or later"; \
	need pnpm "brew install pnpm"; \
	if command -v rustup >/dev/null; then \
		source Scripts/lib/rust-bindings.sh; \
		installed="$$(rustup target list --installed)"; \
		for target in "$$MAC_TARGET" aarch64-apple-ios "$$SIM_TARGET" wasm32-unknown-unknown; do \
			if grep -qx "$$target" <<<"$$installed"; then printf '  ok       %s\n' "$$target"; \
			else \
				printf '  missing  %s: rustup target add %s\n' "$$target" "$$target"; ok=0; \
			fi; \
		done; \
	fi; \
	[[ $$ok == 1 ]] || { echo "Install what is missing, then run make setup again."; exit 1; }

.PHONY: setup
setup: doctor bindings generate ## Prepare a fresh checkout: Rust bindings, then the Xcode workspace
	@echo "Ready. Next: make run, or open $(WORKSPACE)."

##@ Build and run

.PHONY: build
build: remote-core $(WORKSPACE) ## Build the Mac app (Debug, "Tether Debug")
	$(XCODEBUILD) build

.PHONY: nightly
nightly: remote-core generate ## Build Tether Nightly.app alongside Debug and Release
	$(XCODEBUILD) -configuration Nightly ARCHS=arm64 build

.PHONY: run
run: build ## Build the Mac app and open it
	open $(APP)

.PHONY: generate
generate: $(CORE_FRAMEWORK) $(REMOTE_FRAMEWORK) ## Write the Xcode workspace again (after editing Project.swift)
	$(HEAVY) tuist generate --no-open

.PHONY: bindings
bindings: core remote-core ## Build both Rust libraries and their Swift bindings

.PHONY: core
core: ## Build the Rust core, tether-mcp, the tether command and their Swift bindings
	TETHER_RUST_FAST=$(RUST_FAST) $(HEAVY) Scripts/build-core.sh $(BINDINGS_FLAG)

.PHONY: remote-core
remote-core: ## Build the remote protocol, Swift bindings and browser client
	TETHER_RUST_FAST=$(RUST_FAST) $(HEAVY) Scripts/build-remote-core.sh $(BINDINGS_FLAG)

.PHONY: standalone standalone-cli standalone-web web-demo install-cli
standalone: ## Build the standalone CLI and browser assets
	JOBS=$(JOBS) $(ON_MAC_HEAVY) Scripts/build-standalone.sh $(BINDINGS_FLAG)

standalone-cli: ## Build only the standalone daemon and command-line tools
	JOBS=$(JOBS) $(ON_MAC_HEAVY) Scripts/build-standalone.sh --cli-only $(BINDINGS_FLAG)

standalone-web: ## Build only the standalone browser assets
	$(ON_MAC_HEAVY) Scripts/build-standalone.sh --web-only

.PHONY: web-client
web-client: ## Build the browser pages and WebAssembly without the Swift bindings
	$(HEAVY) Scripts/build-remote-core.sh --web-only

web-demo: web-client ## Build the browser page's demo (made-up devices) into build/web-demo
	$(HEAVY) pnpm --dir $(WEB) run build:demo

.PHONY: web-preview test-web-preview test-preview-layout
web-preview: ## Package the browser-only app preview as build/tether-preview
	$(FLEET_HEAVY) pnpm --dir $(WEB) install --frozen-lockfile
	$(FLEET_HEAVY) pnpm --dir $(WEB) run build:preview

test-web-preview: web-preview ## Check the preview adapter without a device or a Swift compiler
	$(FLEET_HEAVY) node --test --test-concurrency=4 Packages/TetherRemote/Tests/Web/web-preview.test.ts
	$(FLEET_HEAVY) python3 -B -m unittest discover -s Tools/tether-preview -v
	$(FLEET_HEAVY) python3 -B -m unittest discover -s Tools/tether-preview/swiftui -v
	$(FLEET_HEAVY) node --test --test-concurrency=4 Tools/tether-preview/swiftui/viewer.test.mjs

test-preview-layout: ## Check the preview's layout server against the browser client
	$(FLEET_HEAVY) npm --prefix $(PREVIEW_LAYOUT) ci --ignore-scripts --no-audit --no-fund
	$(FLEET_HEAVY) npm --prefix $(PREVIEW_LAYOUT) test
	WRANGLER_SEND_METRICS=false $(FLEET_HEAVY) npm --prefix $(PREVIEW_LAYOUT) run check:worker

install-cli: standalone-cli ## Install the CLI and MCP tools into PREFIX (default ~/.local)
	$(HEAVY) Scripts/install-standalone.sh --prefix "$(PREFIX)"

FLEET_HEAVY := $(ON_MAC_HEAVY)
ifeq ($(origin FLEET_TARGET),command line)
FLEET_TARGET_ARG := --target "$(FLEET_TARGET)"
FLEET_TARGET_PATH := $(FLEET_TARGET)/
FLEET_OUT := build/fleet/$(FLEET_TARGET)
else
FLEET_TARGET = $(shell rustc -vV | awk '/^host:/ {print $$2}')
FLEET_OUT := build/fleet
endif
.PHONY: fleet-cli install-fleet-cli package-fleet-cli
fleet-cli: ## Build just the remote Fleet client (macOS or Linux)
	RUSTFLAGS="$${RUSTFLAGS:-} --remap-path-prefix=$${CARGO_HOME:-$$HOME/.cargo}=/cargo --remap-path-prefix=$${RUSTUP_HOME:-$$HOME/.rustup}=/rustup" \
		$(FLEET_HEAVY) cargo build --manifest-path Core/Cargo.toml --target-dir Core/target --locked -j $(JOBS) -p tether-fleet $(FLEET_TARGET_ARG) $(if $(DEBUG),,--release)
	mkdir -p "$(FLEET_OUT)/bin"
	install -m 755 "Core/target/$(FLEET_TARGET_PATH)$(if $(DEBUG),debug,release)/tether-fleet" "$(FLEET_OUT)/bin/tether-fleet"

install-fleet-cli: fleet-cli ## Install only tether-fleet into PREFIX (default ~/.local)
	mkdir -p "$(PREFIX)/bin"
	install -m 755 "$(FLEET_OUT)/bin/tether-fleet" "$(PREFIX)/bin/tether-fleet"

package-fleet-cli: fleet-cli ## Package the Fleet client for this host or FLEET_TARGET, with license and Rust notices
	$(FLEET_HEAVY) node Tools/tether-distribution/rust-notices.mjs Core/Cargo.toml fleet "$(FLEET_TARGET)" > "$(FLEET_OUT)/RUST-NOTICES.txt"
	cp LICENSE "$(FLEET_OUT)/"
	COPYFILE_DISABLE=1 tar -czf "build/tether-fleet-$(FLEET_TARGET).tar.gz" -C "$(FLEET_OUT)" bin/tether-fleet LICENSE RUST-NOTICES.txt

.PHONY: clean
clean: ## Delete local build products and keep Cargo's cache
	rm -rf $(DERIVED) Core/build $(CORE_FRAMEWORK) $(REMOTE_FRAMEWORK) \
		Packages/TetherSimulator/SimCamera/build Packages/TetherSimulator/SimSandbox/build \
		Packages/TetherViewProbe/Probe/build \
		Packages/TetherAndroid/Agent/build

##@ Check

.PHONY: check
check: bindings test-core lint test-packages test-web test-flow-fleet generate test-app ## Everything a commit must pass

.PHONY: test
test: test-core test-packages test-web test-flow-fleet test-app ## All tests: Rust, Swift packages, browser, fleet and Mac apps

.PHONY: test-core
test-core: ## Rust tests
	cd Core && ../$(HEAVY) cargo test -j $(JOBS) --workspace

.PHONY: test-flow-fleet test-flow-ios test-flow-keyboard test-flow-flutter test-flow-flutter-android test-flow-react-native test-flow-react-native-android test-flow-services test-flow-android test-android-network test-android-display test-android-clipboard
test-flow-fleet: standalone-cli fleet-cli ## Exercise both CLIs and the hub with isolated demo hosts
	$(HEAVY) /usr/bin/python3 -B Scripts/fixtures/test_flow_simulator.py
	$(HEAVY) node --test Scripts/fixtures/*.test.mjs Scripts/fixtures/*/*.test.mjs Scripts/test-flow-fleet.mjs

test-flow-ios: bindings ## Exercise the CLI on a disposable iPhone simulator (FLOW_IOS=26-3)
	JOBS=$(JOBS) bash Scripts/test-flow-live.sh ios

test-flow-keyboard: ## Check replay keyboard reset on a disposable iPhone simulator (FLOW_IOS=26-3)
	JOBS=$(JOBS) bash Scripts/test-flow-live.sh keyboard

test-flow-flutter: ## Check direct typing on an iPhone simulator with the Flutter SDK on PATH
	JOBS=$(JOBS) bash Scripts/test-flow-live.sh flutter

test-flow-flutter-android: ## Check Flutter field replacement on a disposable Android emulator
	JOBS=$(JOBS) bash Scripts/test-flow-live.sh flutter-android

test-flow-react-native: ## Check React Native fields on a disposable iPhone simulator
	JOBS=$(JOBS) bash Scripts/test-flow-live.sh react-native

test-flow-react-native-android: ## Check React Native fields on a disposable Android emulator
	JOBS=$(JOBS) bash Scripts/test-flow-live.sh react-native-android

test-flow-services: ## Check simulator service tiers on a disposable simulator (FLOW_IOS=26-3)
	JOBS=$(JOBS) bash Scripts/test-flow-live.sh services

test-flow-android: bindings ## Exercise the CLI on a disposable Android emulator (FLOW_ANDROID_API=35)
	JOBS=$(JOBS) bash Scripts/test-flow-live.sh android

test-android-clipboard: bindings ## Check clipboard isolation across disposable Android workers (FLOW_ANDROID_API=35)
	JOBS=$(JOBS) bash Scripts/test-flow-live.sh android-clipboard

test-android-network: bindings ## Check browser replay on a disposable offline Android emulator (FLOW_ANDROID_API=35)
	JOBS=$(JOBS) bash Scripts/test-flow-live.sh network

test-android-display: ## Exercise gRPC recovery and H.264 on a disposable emulator (FLOW_ANDROID_API=35)
	JOBS=$(JOBS) bash Scripts/test-flow-live.sh display

.PHONY: test-packages
# Keep frame timers, video encoders and remote sockets from competing within each test run.
# Inspector layouts also occupy the main actor while model tests wait for updates.
test-packages: bindings ## Swift package tests (one package: PACKAGE=TetherCore, one test: FILTER=...)
	@failed=(); \
	for tests in Packages/$(if $(PACKAGE),$(PACKAGE),*)/Tests; do \
		[[ -d $$tests ]] || { echo "error: no package with tests at $$(dirname "$$tests")" >&2; exit 1; }; \
		package="$$(dirname "$$tests")"; \
		echo "==> $$package"; \
		options=(); \
		if [[ -n "$${TETHER_CI_SWIFT_SCRATCH:-}" ]]; then options+=(--scratch-path "$$TETHER_CI_SWIFT_SCRATCH"); fi; \
		case "$$package" in Packages/TetherCore|Packages/TetherInspector|Packages/TetherRecording|Packages/TetherRemote) options+=(--no-parallel) ;; esac; \
		(cd "$$package" && $(if $(GITHUB_ACTIONS),../../Scripts/report-stuck.py --after 600) ../../$(HEAVY) swift test -j $(JOBS) "$${options[@]}" -Xswiftc -warnings-as-errors \
			$(if $(FILTER),--filter '$(FILTER)',)) || failed+=("$$(basename "$$package")"); \
	done; \
	if (( $${#failed[@]} )); then echo "error: tests failed in: $${failed[*]}" >&2; exit 1; fi

.PHONY: fleet-web fleet-docs test-fleet-web test-web test-web-dependencies
fleet-web: ## Build only the Fleet dashboard
	$(FLEET_HEAVY) pnpm --dir Fleet/Web install --frozen-lockfile
	$(FLEET_HEAVY) pnpm --dir Fleet/Web run build

fleet-docs: ## Build the Fleet guides with VitePress
	$(FLEET_HEAVY) pnpm --dir Tools/fleet-docs install --frozen-lockfile
	$(FLEET_HEAVY) pnpm --dir Tools/fleet-docs run build

test-web-dependencies: ## Check browser dependencies across branch switches
	$(FLEET_HEAVY) bash Scripts/fixtures/web-dependencies.test.sh

test-fleet-web: fleet-web test-web-dependencies ## Check the dashboard without a device or WebAssembly
	$(FLEET_HEAVY) pnpm --dir Fleet/Web run test

test-web: web-client test-web-dependencies ## Build and test both browser clients
	$(HEAVY) pnpm --dir $(WEB) run test
	$(HEAVY) pnpm --dir Fleet/Web run test
	$(HEAVY) node --test 'Tools/tether-middleware/test/*.test.mjs'

.PHONY: bench-web
bench-web: ## Measure how smoothly the browser page shows video (headless; ARGS="--help" lists options)
	Scripts/bench-web.sh $(ARGS)

.PHONY: test-app
test-app: $(WORKSPACE) ## The Mac app's unit and snapshot tests
	$(XCODEBUILD) $(if $(TETHER_CI_BINDINGS),TETHER_CI_BINDINGS="$(TETHER_CI_BINDINGS)") \
		SWIFT_SUPPRESS_WARNINGS=NO SWIFT_TREAT_WARNINGS_AS_ERRORS=YES test

.PHONY: lint
lint: ## Clippy with warnings as errors, the Rust formatting check, the links in the guides and the repository's rules
	cd Core && ../$(HEAVY) cargo clippy -j $(JOBS) --workspace --all-targets -- -D warnings
	cd Core && cargo fmt --all --check
	node Scripts/check-doc-links.mjs
	node Scripts/check-rules.mjs

.PHONY: fmt
fmt: ## Format the Rust code
	cd Core && cargo fmt --all
	cd Linux && cargo fmt

##@ iOS app, release and tools

# heavy.sh serializes work on a Mac and needs its lockf, so nothing here goes through it.
.PHONY: linux-window
linux-window: ## On Linux: build Tether's window and its host, then test and lint the window
	cd Core && cargo build --release --locked -j $(JOBS) -p tether-linux-host
	cd Linux && cargo build --release --locked -j $(JOBS)
	cd Linux && cargo test --locked -j $(JOBS)
	cd Linux && cargo clippy --locked -j $(JOBS) --all-targets -- -D warnings
	cd Linux && cargo fmt --check

.PHONY: ios
ios: $(REMOTE_FRAMEWORK) ## Write the iOS app's Xcode workspace
	$(HEAVY) tuist generate --path iOS --no-open
	@echo "Open $(IOS_WORKSPACE), or: make install-ios DEVICE=\"<device name>\""

.PHONY: install-ios
install-ios: ## Build the iOS app and install it (DEVICE="<name>", needs TETHER_DEVELOPMENT_TEAM)
	@[[ -n "$(DEVICE)" ]] || { echo 'usage: make install-ios DEVICE="<device name or identifier>" [ARGS=--launch]' >&2; exit 64; }
	Scripts/install-ios-app.sh "$(DEVICE)" $(ARGS)

.PHONY: release
release: ## Signed, notarized disk image in build/release (ARGS=--skip-notarize to only package)
	Scripts/release-mac.sh $(ARGS)

.PHONY: icon
icon: ## Draw the app icon (ARGS as in the comment at the top of Tools/make-icon.swift)
	swift Tools/make-icon.swift $(ARGS)

.PHONY: objc-probe
objc-probe: ## Dump private framework classes (ARGS="class SimDevice"; see Tools/objc-probe)
	@mkdir -p .build
	swiftc -O Tools/objc-probe/probe.swift -o .build/objc-probe
	.build/objc-probe $(ARGS)

# What the commands above need but do not rebuild every time: made only when missing.

$(CORE_FRAMEWORK):
	TETHER_RUST_FAST=$(RUST_FAST) $(HEAVY) Scripts/build-core.sh $(BINDINGS_FLAG)

$(REMOTE_FRAMEWORK):
	TETHER_RUST_FAST=$(RUST_FAST) $(HEAVY) Scripts/build-remote-core.sh $(BINDINGS_FLAG)

$(WORKSPACE): | $(CORE_FRAMEWORK) $(REMOTE_FRAMEWORK)
	$(HEAVY) tuist generate --no-open
