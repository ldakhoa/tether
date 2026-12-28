# syntax=docker/dockerfile:1
#
# The fleet hub as a container image: `tether-hub` and the browser page it serves, on a base
# with no shell and no package manager, run by a user without privileges, with its state in one
# volume. Build it from the root of a checkout (Dockerfile.dockerignore beside this file keeps
# the build context to the sources it needs):
#
#   docker build -f Tools/tether-distribution/hub/Dockerfile -t tether-hub .
#
# docs/fleet-hub.md says how to run it behind a proxy that serves HTTPS.

ARG RUST_VERSION=1.100.0
ARG NODE_VERSION=24

# Rust, with what the browser client's WebAssembly needs besides: ring compiles C for wasm32
# with clang and archives it with llvm-ar. Any clang of the base's Debian release will do, so
# its version is not pinned (a pinned one disappears from the mirrors with the next update).
FROM rust:${RUST_VERSION} AS rust
# hadolint ignore=DL3008
RUN apt-get update \
 && apt-get install --yes --no-install-recommends clang llvm \
 && rm -rf /var/lib/apt/lists/* \
 && rustup target add wasm32-unknown-unknown
WORKDIR /src

FROM node:${NODE_VERSION}-slim AS node

# Each build stage has a separate Cargo package lock outside the mounted registry.
# Serialize registry writers so two stages cannot unpack the same crate concurrently.
# The hub, and its state folder for the user the image runs as (distroless's `nonroot`).
# The two arguments let a check that throws the image away build it with less work.
FROM rust AS hub
ARG CARGO_PROFILE_RELEASE_LTO=thin
ARG CARGO_PROFILE_RELEASE_CODEGEN_UNITS=4
COPY Core Core
RUN --mount=type=cache,target=/usr/local/cargo/registry,sharing=locked \
    --mount=type=cache,target=/src/Core/target,id=tether-hub-target \
    CARGO_PROFILE_RELEASE_STRIP=symbols \
    cargo build --manifest-path Core/Cargo.toml --locked --release -p tether-hub --bin tether-hub \
 && install -D -m 0755 Core/target/release/tether-hub /out/tether-hub \
 && install -d -m 0700 /out/state

# The notices of the Rust crates in the hub and in the page's WebAssembly.
FROM rust AS notices
COPY --from=node /usr/local/bin/node /usr/local/bin/node
COPY Core Core
COPY Tools/tether-distribution/rust-notices.mjs /tmp/rust-notices.mjs
RUN --mount=type=cache,target=/usr/local/cargo/registry,sharing=locked \
    mkdir /out \
 && node /tmp/rust-notices.mjs Core/Cargo.toml hub "$(rustc -vV | sed -n 's/^host: //p')" \
      > /out/RUST-NOTICES.txt

# The browser client's WebAssembly, made with the wasm-bindgen tool at the exact version the
# tether-remote-wasm crate pins (as Scripts/build-remote-core.sh does).
FROM rust AS wasm
COPY Core/crates/tether-remote-wasm/Cargo.toml /tmp/tether-remote-wasm.toml
RUN --mount=type=cache,target=/usr/local/cargo/registry,sharing=locked \
    cargo install wasm-bindgen-cli --locked \
      --version "$(sed -n 's/^wasm-bindgen = "=\(.*\)"$/\1/p' /tmp/tether-remote-wasm.toml)"
COPY Core Core
RUN --mount=type=cache,target=/usr/local/cargo/registry,sharing=locked \
    --mount=type=cache,target=/src/Core/target,id=tether-wasm-target \
    cargo build --manifest-path Core/Cargo.toml --locked --target wasm32-unknown-unknown \
      --profile wasm-release -p tether-remote-wasm -p tether-h264-wasm \
 && wasm-bindgen --target web --remove-name-section --remove-producers-section \
      --out-dir /out/pkg Core/target/wasm32-unknown-unknown/wasm-release/tether_remote_wasm.wasm \
 && wasm-bindgen --target web --remove-name-section --remove-producers-section \
      --out-dir /out/pkg Core/target/wasm32-unknown-unknown/wasm-release/tether_h264_wasm.wasm

# The browser page, built by Vite into Packages/TetherRemote/Sources/TetherRemoteHost/Web.
FROM node AS page
WORKDIR /src/Packages/TetherRemote/Web
RUN corepack enable pnpm
COPY Packages/TetherRemote/Web/package.json Packages/TetherRemote/Web/pnpm-lock.yaml ./
COPY Fleet/Web/package.json Fleet/Web/pnpm-lock.yaml /src/Fleet/Web/
RUN --mount=type=cache,target=/pnpm/store \
    pnpm install --frozen-lockfile --store-dir /pnpm/store \
 && pnpm --dir /src/Fleet/Web install --frozen-lockfile --store-dir /pnpm/store
COPY Packages/TetherWebShared /src/Packages/TetherWebShared
COPY Fleet/Web /src/Fleet/Web
COPY Packages/TetherRemote/Web ./
COPY --from=wasm /out/pkg src/pkg
RUN pnpm run build \
 && cd ../Sources/TetherRemoteHost/Web \
 && test -s index.html && test -s dashboard/ui.js && test -s dashboard/ui.css \
 && test -s dashboard/theme.js && test -s dashboard/selectorReview.js && test -s dashboard/THIRD-PARTY-LICENSES.txt

# glibc and libgcc, and nothing else: no shell, no package manager.
FROM gcr.io/distroless/cc-debian13:nonroot
COPY --from=hub /out/tether-hub /usr/local/bin/tether-hub
COPY --from=page /src/Packages/TetherRemote/Sources/TetherRemoteHost/Web /usr/local/share/tether-hub/web
COPY --from=notices /out/RUST-NOTICES.txt /usr/local/share/tether-hub/RUST-NOTICES.txt
COPY LICENSE /usr/local/share/tether-hub/LICENSE
COPY --from=hub --chown=65532:65532 /out/state /var/lib/tether-hub
# The settings docs/fleet-hub.md lists. TETHER_HUB_PUBLIC_ORIGIN has no default: the hub refuses to
# listen beyond loopback without the https:// address people open.
ENV TETHER_HUB_LISTEN=0.0.0.0:48640 \
    TETHER_HUB_STATE_DIR=/var/lib/tether-hub \
    TETHER_HUB_WEB_ROOT=/usr/local/share/tether-hub/web
USER 65532:65532
VOLUME /var/lib/tether-hub
EXPOSE 48640
HEALTHCHECK --interval=30s --timeout=10s --start-period=10s --retries=3 \
    CMD ["/usr/local/bin/tether-hub", "health"]
ENTRYPOINT ["/usr/local/bin/tether-hub"]
CMD ["serve"]
