"""Hosted checkout only. Drive a fresh Chrome profile on the runner's loopback."""
import base64
import json
import os
from pathlib import Path
import subprocess
import time


def check_page(message, target, apk):
    if os.environ.get("GITHUB_ACTIONS") != "true":
        raise RuntimeError("Use the disposable hosted job")
    if message["url"] != "http://localhost:48632/":
        raise RuntimeError("Unexpected browser address")
    client = "curl.exe" if os.getenv("WINDOWS_BROWSER") else "curl"

    def request(path, body=None, method="POST"):
        # The code and app bytes only go over stdin. No driver traces or unfiltered output.
        command = [client, "--silent", "--noproxy", "*", "--max-time", "45", "-X", method,
                   "-H", "Content-Type: application/json", "--data-binary", "@-",
                   "http://127.0.0.1:48642/session" + path]
        reply = subprocess.run(command, input=json.dumps(body or {}).encode(), capture_output=True,
                               timeout=50, check=True)
        value = json.loads(reply.stdout)["value"]
        if isinstance(value, dict) and value.get("error"):
            raise RuntimeError("Hosted browser command failed")
        return value

    options = {"args": ["--headless=new", "--window-size=1500,1000", "--disable-background-networking",
                        "--disable-default-apps", "--no-first-run", "--no-proxy-server"]}
    session = request("", {"capabilities": {"alwaysMatch": {"browserName": "chrome",
                                                             "goog:chromeOptions": options}}})
    base = "/" + session["sessionId"]

    def script(source, *args):
        return request(base + "/execute/sync", {"script": source, "args": args})

    def wait_for(stage, source, *args):
        for _ in range(180):
            if script(source, *args):
                return
            time.sleep(0.5)
        raise TimeoutError(stage)

    try:
        request(base + "/url", {"url": message["url"]})
        wait_for("pairing page", "return !!document.querySelector('#pair-code')")
        code = Path(message["code_file"]).read_text().strip()
        script("""
          const field = document.querySelector('#pair-code');
          Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, 'value').set.call(field, arguments[0]);
          field.dispatchEvent(new Event('input', {bubbles:true}));
        """, code)
        wait_for("pair button", """
          const submit = document.querySelector('#pair-code')?.form.querySelector('button[type=submit]');
          if (!submit || submit.disabled) return false;
          submit.click();
          return true;
        """)
        for attempt in range(2):
            if attempt:
                request(base + "/refresh", {})
            wait_for("only the selected row", """
              const row = [...document.querySelectorAll('button[data-device-id]')].find(b =>
                b.dataset.deviceId === arguments[0] && b.dataset.state === 'booted');
              if (row) row.click();
              return !!row;
            """, target)
            wait_for("a decoded live frame", """
              return !!document.querySelector('#stage[data-live=true]:not([hidden]) #screen:not([hidden])');
            """)
            if not attempt:
                if not script("""
                  const stage = document.querySelector('#stage[data-live=true]:not([hidden])');
                  const row = document.querySelector('button[data-device-id][aria-current=true]');
                  if (!stage || row?.dataset.deviceId !== arguments[1]) return false;
                  if (document.querySelector('#app-install-notice')) return false;
                  // The page dismisses success after six seconds. Record the result in
                  // Chrome before the next driver request crosses from WSL to Windows.
                  window.tetherApkResult = 'waiting for drop';
                  const observer = new MutationObserver(() => {
                    const notice = document.querySelector('#app-install-notice p');
                    if (!notice) return;
                    const text = notice.textContent;
                    if (notice.getAttribute('role') === 'alert') {
                      // Keep page text, device names and host errors out of the logs.
                      const reasons = [
                        ['current operation', 'recipient busy'],
                        ['select a running device', 'no selection'],
                        ['open the receiving emulator', 'stream stopped'],
                        ['turned off', 'installation unavailable'],
                        ['install was refused', 'host refused or Android failed'],
                        ['complete apk', 'upload chunks rejected'],
                        ['valid app id', 'invalid manifest'],
                        ['connection to tether was lost', 'disconnected']
                      ];
                      window.tetherApkResult = reasons.find(([word]) => text.toLowerCase().includes(word))?.[1]
                        ?? 'upload refused';
                    } else if (text.startsWith('Installed LakesideDemo.apk on ')) {
                      window.tetherApkResult = 'installed';
                    } else {
                      window.tetherApkResult = text.startsWith('Installing ') ? 'installing' : 'uploading';
                      return;
                    }
                    observer.disconnect();
                  });
                  observer.observe(document.body, {subtree:true, childList:true, characterData:true});
                  const transfer = new DataTransfer();
                  const data = Uint8Array.from(atob(arguments[0]), x => x.charCodeAt(0));
                  transfer.items.add(new File([data], 'LakesideDemo.apk'));
                  return !stage.dispatchEvent(new DragEvent('drop',
                    {bubbles:true, cancelable:true, dataTransfer:transfer}));
                """, base64.b64encode(apk.read_bytes()).decode(), target):
                    raise RuntimeError("Browser did not accept the drop on the selected live device")
                for _ in range(180):
                    result = script("return window.tetherApkResult")
                    if result == "installed":
                        break
                    if result not in ("waiting for drop", "uploading", "installing"):
                        raise RuntimeError(f"Browser install failed ({result})")
                    time.sleep(0.5)
                else:
                    raise TimeoutError(f"Browser install timed out ({result})")
        # Let pagehide send Goodbye before ChromeDriver tears down the session.
        request(base + "/url", {"url": "about:blank"})
    finally:
        request(base, method="DELETE")
