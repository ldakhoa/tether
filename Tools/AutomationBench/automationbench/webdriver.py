"""A small WebDriver client for an existing WebDriverAgent or Appium session.

It needs the loopback session URL (`http://127.0.0.1:<port>/session/<id>`) and leaves the session
open. Work that Tether does in one call (return the full UI, a verified tap) takes several
requests here; the workloads' `driver` entries say which requests make an equivalent.
"""

import http.client
import json
import re
import time
import xml.etree.ElementTree as ET
from urllib.parse import urlsplit

ELEMENT = "element-6066-11e4-a52e-4f735466cecf"


class DriverError(RuntimeError):
    pass


def parse_session_url(url):
    session = urlsplit(url)
    if (session.scheme != "http" or session.hostname not in ("localhost", "127.0.0.1", "::1")
            or not re.fullmatch(r"/session/[a-zA-Z0-9-]+", session.path)):
        raise ValueError("Use a loopback http://host:port/session/<id> URL")
    return session.hostname, session.port, session.path


def elements_from_source(source):
    """Normalize WebDriverAgent or UiAutomator2 page source to the fields Tether's UI uses."""
    root = ET.fromstring(source)
    elements = []
    for node in root.iter():
        a = node.attrib
        if "type" not in a and "class" not in a:
            continue
        # UiAutomator2 gives a view's id whole (`package:id/name`), as Tether does; an app's
        # `identifier_prefix` in apps.json qualifies the fixture's names the same way for both.
        identifier = a.get("name") or a.get("resource-id") or ""
        label = a.get("label") or a.get("text") or a.get("content-desc") or a.get("name") or ""
        elements.append({
            "identifier": identifier, "label": label, "value": a.get("value", a.get("checked", "")),
            "role": a.get("type") or a.get("class"), "enabled": a.get("enabled", "true") == "true",
        })
    return elements


class WebDriverClient:
    def __init__(self, url, strategy="accessibility id", timeout=30):
        host, port, self.path = parse_session_url(url)
        self.connection = http.client.HTTPConnection(host, port, timeout=timeout)
        self.strategy = strategy

    def close(self):
        self.connection.close()

    def call(self, route, arguments=None):
        body = None if arguments is None else json.dumps(arguments)
        try:
            self.connection.request("GET" if body is None else "POST", self.path + route, body,
                                    {"Content-Type": "application/json"})
            response = self.connection.getresponse()
            value = json.loads(response.read())["value"]
        except (OSError, ValueError, http.client.HTTPException, KeyError) as error:
            raise DriverError(str(error)) from error
        if response.status >= 400:
            raise DriverError(str(value)[:300])
        return value

    def find(self, locator):
        result = self.call("/element", {"using": self.strategy, "value": locator})
        return "/element/" + (result.get(ELEMENT) or result["ELEMENT"])

    def click(self, handle):
        return self.call(handle + "/click", {})

    def attribute(self, handle, name):
        return self.call(handle + "/attribute/" + name)

    def source(self):
        return self.call("/source")

    def tap_point(self, x, y, mobile_tap=False):
        if mobile_tap:
            return self.call("/execute/sync", {"script": "mobile: tap", "args": [{"x": x, "y": y}]})
        return self.call("/wda/tap", {"x": x, "y": y})

    def wait_attribute(self, handle, name, expected, timeout=3.0, poll=0.008):
        deadline = time.monotonic() + timeout
        while True:
            if self.attribute(handle, name) == expected:
                return True
            if time.monotonic() >= deadline:
                return False
            time.sleep(poll)
