import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import threading
import unittest
from http.server import BaseHTTPRequestHandler, HTTPServer
from urllib.parse import parse_qs, urlsplit


CLIENT = Path(sys.argv.pop(1)).resolve(strict=True)
SCRIPT = Path(__file__).resolve().with_name('run.sh')
RUN = '00000000-0000-4000-8000-00000000a001'
WRITER = 'test-only-writer'
CONTROL = 'test-only-control'


class Hub(BaseHTTPRequestHandler):
    def log_message(self, *args):
        pass

    def reply(self, status, body):
        payload = json.dumps(body).encode()
        self.send_response(status)
        self.send_header('Content-Length', str(len(payload)))
        self.end_headers()
        self.wfile.write(payload)

    def do_GET(self):
        url = urlsplit(self.path)
        self.server.calls.append((url.path, self.headers['Authorization']))
        build = dict(id=42, app_id=7, platform='ios', version_label='release/main',
                     bundle_id='com.example.notes', bytes=500, status_label=None)
        if url.path == '/api/v1/builds/42':
            self.reply(200, build)
        elif url.path == '/api/v1/builds':
            query = parse_qs(url.query)
            if query.get('page') == ['0']:
                items = [dict(build, id=number, version_label='release/main-2') for number in range(142, 42, -1)]
            else:
                items = [build]
            self.reply(200, dict(items=items, total=101))
        else:
            self.reply(404, {})

    def do_POST(self):
        self.server.calls.append((self.path, self.headers['Authorization']))
        data = self.rfile.read(int(self.headers['Content-Length']))
        if self.path == '/api/v1/builds':
            if b'release/main' in data and b'fake archive' in data:
                self.reply(201, dict(id=42, app_id=7))
            else:
                self.reply(400, dict(error='private server response'))
        elif self.path == '/api/v1/runs':
            self.reply(201, dict(id=RUN))
        else:
            self.reply(200, dict(ok=True))


class Action(unittest.TestCase):
    def setUp(self):
        temporary = tempfile.TemporaryDirectory()
        self.addCleanup(temporary.cleanup)
        self.root = Path(temporary.name)
        (self.root / '-suite.yml').write_text('steps: [{launch: com.example.other}]')
        (self.root / 'App.app.zip').write_bytes(b'fake archive')
        self.server = HTTPServer(('127.0.0.1', 0), Hub)
        self.server.calls = []
        self.addCleanup(self.server.server_close)
        threading.Thread(target=self.server.serve_forever, args=(0.02,), daemon=True).start()
        self.addCleanup(self.server.shutdown)

    def invoke(self, expected=2, **inputs):
        origin = f'http://127.0.0.1:{self.server.server_port}'
        output = self.root / 'output'
        output.write_text('')
        summary = self.root / 'summary'
        summary.write_text('')
        env = dict(PATH=os.environ['PATH'], CLIENT=CLIENT, HOME=self.root, RUNNER_TEMP=self.root,
                   GITHUB_OUTPUT=output, GITHUB_STEP_SUMMARY=summary, GITHUB_SHA='abc123',
                   FLEET_ORIGIN=origin, WRITER_TOKEN=WRITER, CONTROL_TOKEN=CONTROL,
                   BUILD='', LABEL='', PLATFORM='', APP_ID='', UPLOAD='', FLOWS='-suite.yml',
                   PARALLEL='1', RETRIES='0', DASHBOARD_ORIGIN='')
        env.update(inputs)
        result = subprocess.run(['bash', SCRIPT], cwd=self.root, env=env, capture_output=True,
                                text=True, timeout=15)
        public = result.stdout + result.stderr + summary.read_text() + output.read_text()
        for private in [origin, WRITER, CONTROL, '-suite.yml', 'private server response']:
            self.assertNotIn(private, public)
        self.assertEqual(result.returncode, expected, public)
        for route, auth in self.server.calls:
            token = CONTROL if route == '/api/v1/builds/42' else WRITER
            self.assertEqual(auth, 'Bearer ' + token)
        return dict(line.split('=', 1) for line in output.read_text().splitlines())

    def test_skipped_suite_keeps_reports_and_exit_status_for_each_build_source(self):
        for inputs, requests in [
            (dict(BUILD='42', RETRIES='3'), 0),
            (dict(BUILD='latest', APP_ID='7', PLATFORM='ios', LABEL='release/main'), 2),
            (dict(UPLOAD='App.app.zip', LABEL='release/main'), 1),
        ]:
            with self.subTest(inputs=inputs):
                self.server.calls.clear()
                outputs = self.invoke(**inputs, DASHBOARD_ORIGIN='https://review.example.com')
                self.assertEqual(outputs['build-id'], '42')
                self.assertEqual(outputs['run-id'], RUN)
                self.assertEqual(outputs['exit-code'], '2')
                self.assertIn('<skipped', Path(outputs['junit']).read_text())
                self.assertEqual(json.loads(Path(outputs['results']).read_text())['exit_code'], 2)
                self.assertIn('https://review.example.com/?run=' + RUN, (self.root / 'summary').read_text())
                self.assertEqual(sum(route == '/api/v1/builds' for route, _ in self.server.calls), requests)

    def test_bad_combinations_stop_before_any_request(self):
        for inputs in [dict(BUILD='latest'), dict(BUILD='42', LABEL='branch'),
                       dict(UPLOAD='App.app.zip', RETRIES='4'), dict(BUILD='42', RETRIES='1 --no-record'),
                       dict(UPLOAD='App.app.zip', BUILD='42'), dict(BUILD='42', PARALLEL='17'),
                       dict(BUILD='42', CONTROL_TOKEN=WRITER), dict(BUILD='42\nother=1')]:
            self.assertEqual(self.invoke(**inputs), {})
            self.assertEqual(self.server.calls, [])

    def test_upload_failure_never_retries_or_runs(self):
        self.assertEqual(self.invoke(UPLOAD='App.app.zip', LABEL='$(touch injected)'), {})
        self.assertFalse((self.root / 'injected').exists())
        self.assertEqual(len(self.server.calls), 1)

    def test_local_outcomes_survive_optional_reporting_failure(self):
        client = self.root / 'stand-in'
        client.write_text('''#!/usr/bin/env bash
set -eu
[[ $1 == flow && $2 == run && $3 == ./-suite.yml && $4 == --build && $5 == 42 ]]
[[ ${@: -2:1} == --retries && ${@: -1} == 2 ]]
[[ $TETHER_HUB_API_TOKEN == test-only-control && $TETHER_HUB_RUN_TOKEN == test-only-writer ]]
[[ -z ${WRITER_TOKEN+x} && -z ${CONTROL_TOKEN+x} ]]
printf '%s' "$TETHER_HUB_RUN_TOKEN" >&2
printf '{"exit_code":%s,"flows":[{"name":"-suite.yml"}]}' "$STATUS"
exit "$STATUS"
''')
        client.chmod(0o700)
        for status in (0, 1, 130, 143):
            result = self.invoke(expected=status, CLIENT=client, BUILD='42', STATUS=str(status), RETRIES='2')
            self.assertEqual(result['exit-code'], str(status))
            self.assertNotIn('run-id', result)
            self.assertTrue(Path(result['results']).is_file())


if __name__ == '__main__':
    unittest.main()
