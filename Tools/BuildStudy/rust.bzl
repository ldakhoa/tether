"""Keep the workspace lock, build scripts and UniFFI generator under one Cargo invocation."""

load("@rules_cc//cc:objc_import.bzl", "objc_import")

def rust_targets():
    # Include embedded CLI guides, SQL and web assets as well as manifests and Rust sources.
    inputs = native.glob(["Core/crates/**"]) + ["Core/Cargo.toml", "Core/Cargo.lock", "docs/flows.md"]
    for platform, files in {
        "native": [
            "tether",
            "tether-mcp",
            "tether-hub",
            "tether-fleet",
            "uniffi-bindgen-swift",
            "libtether_ffi.a",
            "libtether_remote_ffi.a",
            "TetherCoreRust.h",
            "TetherRemoteRust.h",
            "TetherCoreFFI.swift",
            "TetherRemoteFFI.swift",
        ],
        "wasm": ["tether_remote_wasm.wasm", "tether_h264_wasm.wasm"],
    }.items():
        native.genrule(
            name = "rust_" + platform,
            srcs = inputs + ["Tools/BuildStudy/rust.sh"],
            outs = ["rust/" + f for f in files],
            cmd = "bash $(location Tools/BuildStudy/rust.sh) $(@D)/rust " + platform,
            tags = ["no-remote-exec"],
        )
    for module, archive in {
        "TetherCoreRust": "libtether_ffi.a",
        "TetherRemoteRust": "libtether_remote_ffi.a",
    }.items():
        objc_import(
            name = module,
            archives = ["rust/" + archive],
            hdrs = ["rust/" + module + ".h"],
        )
