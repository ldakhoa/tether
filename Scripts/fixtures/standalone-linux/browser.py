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
                script("""
                  const transfer = new DataTransfer();
                  const data = Uint8Array.from(atob(arguments[0]), x => x.charCodeAt(0));
                  transfer.items.add(new File([data], 'LakesideDemo.apk'));
                  document.querySelector('#stage').dispatchEvent(new DragEvent('drop',
                    {bubbles:true, cancelable:true, dataTransfer:transfer}));
                """, base64.b64encode(apk.read_bytes()).decode())
                wait_for("browser install", "return document.body.innerText.includes('Installed LakesideDemo.apk on ')")
    finally:
        request(base, method="DELETE")
