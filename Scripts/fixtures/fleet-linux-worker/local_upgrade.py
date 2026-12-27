"""Exercise a local upgrade on a disposable runner without a tag, remote release or upload."""

import hashlib
import http.server
import json
import os
from pathlib import Path
import shutil
import ssl
import subprocess
import sys
import tarfile
import tempfile
import threading

from subprocess import run


def serve(folder, root, port=0):
    cert = folder / "server.pem"
    private = folder / "server.key"
    run(["openssl", "req", "-x509", "-newkey", "rsa:2048", "-nodes", "-days", "1",
         "-subj", "/CN=localhost", "-addext", "subjectAltName=IP:127.0.0.1",
         "-keyout", private, "-out", cert], check=True, stderr=subprocess.PIPE)
    tls = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
    tls.load_cert_chain(cert, private)

    class FileServer(http.server.SimpleHTTPRequestHandler):
        def __init__(self, *args, **kwargs):
            super().__init__(*args, directory=str(root), **kwargs)

        def do_GET(self):
            if self.path.endswith("/SHA256SUMS"):
                with self.server.change:
                    if self.server.reject:
                        self.server.reject = False
                        # A syntactically valid manifest naming the right asset,
                        # but with a checksum that does not match its bytes.
                        original = next(root.rglob("SHA256SUMS")).read_bytes()
                        data = b"0" * 64 + original[64:]
                        self.send_response(200)
                        self.send_header("Content-Length", str(len(data)))
                        self.end_headers()
                        self.wfile.write(data)
                        return
            super().do_GET()

    server = http.server.ThreadingHTTPServer(("127.0.0.1", port), FileServer)
    server.change = threading.Lock()
    server.reject = True
    server.socket = tls.wrap_socket(server.socket, server_side=True)
    return server


def change(path, old, new):
    src = path.read_text()
    assert src.count(old) == 1
    path.write_text(src.replace(old, new))


def check():
    assert os.environ["RUNNER_ENVIRONMENT"] == "github-hosted"
    assert os.environ["GITHUB_EVENT_NAME"] == "workflow_dispatch"
    assert os.environ["PART"] == "account" and os.getuid() != 0
    installed = Path.home() / ".local/bin/tether-fleet"
    assert installed == Path(os.environ["CHECK_FLEET"])
    assert not installed.is_symlink() and installed.is_file()
    with tempfile.TemporaryDirectory() as td:
        folder = Path(td)
        source = folder / "source"
        source.mkdir()
        with subprocess.Popen(["git", "archive", "HEAD"], stdout=subprocess.PIPE) as archive:
            run(["tar", "-xf", "-", "-C", source], stdin=archive.stdout, check=True)
            assert archive.wait() == 0
        core = source / "Core"
        target = folder / "target"
        binary = target / "debug/tether-fleet"

        def build(version, locked):
            run(["cargo", "build", "--offline", *locked, "-j", "4", "-p", "tether-fleet",
                 *([] if locked else ["-p", "tether-hub"]), "--bins", "--target-dir", target], cwd=core, check=True)
            name = subprocess.check_output([binary, "--version"], text=True).strip()
            assert name == "tether-fleet " + version, name

        # The candidate differs only by its workspace version. Serve the exact
        # release file layout from a private loopback socket on this runner.
        version = "0.8.1"
        change(core / "Cargo.toml", 'version = "0.8.0"\n', f'version = "{version}"\n')
        build(version, [])
        # A hub can only request updates up to its own version.
        hub = folder / "tether-hub"
        shutil.copy2(target / "debug/tether-hub", hub)
        assert subprocess.check_output([hub, "--version"], text=True).strip() == "tether-hub " + version
        root = folder / "files"
        release = root / "releases/download" / ("v" + version)
        release.mkdir(parents=True)
        item = release / f"tether-fleet-{version}-x86_64-unknown-linux-musl.tar.gz"
        with tarfile.open(item, mode="w:gz", format=tarfile.GNU_FORMAT, compresslevel=2) as bundle:
            bundle.add(binary, arcname="bin/tether-fleet")
        (release / "SHA256SUMS").write_text(hashlib.sha256(item.read_bytes()).hexdigest() + "  " + item.name + "\n")
        expected = hashlib.sha256(binary.read_bytes()).digest()
        with serve(root=root, folder=folder) as server:
            # Only the old test executable uses this reply source and its own
            # test CA. The system trust store and the checkout stay untouched.
            for name in ["Cargo.toml", "Cargo.lock"]:
                shutil.copyfile(Path("Core") / name, core / name)
            updater = core / "crates/tether-update/src"
            change(updater / "package/release.rs",
                   '"https://github.com/ldakhoa/tether/releases"',
                   f'"https://127.0.0.1:{server.server_port}/releases"')
            change(updater / "package.rs", '"--disable",\n            "--proto",',
                   '"--disable", "--cacert", ' + json.dumps(str(folder / "server.pem")) + ', "--proto",')
            build("0.8.0", ["--locked"])
            shutil.copyfile(binary, installed)
            assert hashlib.sha256(installed.read_bytes()).digest() != expected
            thread = threading.Thread(target=server.serve_forever, daemon=True)
            thread.start()
            try:
                result = run(["Scripts/fixtures/fleet-linux-worker/run.sh", "account"],
                             env={**os.environ, "CHECK_LOCAL_UPGRADE": version, "CHECK_HUB": str(hub)})
            finally:
                server.shutdown()
                thread.join()
            assert hashlib.sha256(installed.read_bytes()).digest() == expected
            print("Installed executable matches the locally built candidate byte for byte.")
            sys.exit(result.returncode)


if __name__ == "__main__":
    check()
