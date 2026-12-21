"""Declare the directory of content-hashed files used by the Swift browser host."""

def _web_impl(ctx):
    bundle = ctx.actions.declare_directory("TetherRemote_TetherRemoteHost.bundle")
    ctx.actions.run_shell(
        inputs = ctx.files.srcs + [ctx.file.script, ctx.file.protocol, ctx.file.video],
        outputs = [bundle],
        command = 'bash "$1" "$2" "$3" "$4"',
        arguments = [ctx.file.script.path, bundle.path, ctx.file.protocol.path, ctx.file.video.path],
        mnemonic = "RemoteWebBundle",
        env = {
            "NODE_BIN": ctx.var.get("TETHER_NODE_BIN", "/opt/homebrew/bin"),
            "BINDGEN": ctx.var.get("TETHER_BINDGEN", "wasm-bindgen"),
            "WEB_TOOLCHAIN": ctx.var.get("TETHER_WEB_TOOLS", ""),
        },
        execution_requirements = {"no-remote-exec": "1", "requires-network": "1"},
    )
    return [DefaultInfo(files = depset([bundle]), runfiles = ctx.runfiles(files = [bundle]))]

remote_web = rule(
    implementation = _web_impl,
    attrs = {
        "srcs": attr.label_list(allow_files = True),
        "script": attr.label(allow_single_file = True),
        "protocol": attr.label(allow_single_file = True),
        "video": attr.label(allow_single_file = True),
    },
)
