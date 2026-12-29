import functools
import hashlib
import io
import json
import os
from pathlib import Path
import subprocess
import sys
import tarfile
import tempfile
import textwrap
import threading
import unittest
from http.server import BaseHTTPRequestHandler, HTTPServer, SimpleHTTPRequestHandler
from urllib.parse import parse_qs, urlsplit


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
        if url.path.startswith('/api/v1/devices/'):
            self.server.claims.append((url.path, parse_qs(url.query)))
        build = dict(id=42, app_id=7, platform='ios', version_label='release/main',
                     bundle_id='com.example.notes', bytes=500, status_label=None)
        refused = self.server.refuse.get(('GET', url.path))
        if refused:
            self.reply(refused, dict(error='private server response'))
        elif url.path == '/api/v1/builds/42':
            self.reply(200, build)
        elif url.path == '/api/v1/devices':
            self.reply(200, dict(items=self.server.devices))
            if self.server.arrival:
                self.server.devices = [*self.server.devices, self.server.arrival]
                self.server.arrival = None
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
        refused = self.server.refuse.get(('POST', self.path))
        if refused:
            self.reply(refused, dict(error='private server response'))
        elif self.path == '/api/v1/builds':
            if b'release/main' in data and b'fake archive' in data:
                self.reply(201, dict(id=42, app_id=7))
            else:
                self.reply(400, dict(error='private server response'))
        elif self.path == '/api/v1/runs':
            self.server.run = json.loads(data)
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
        self.server.devices = []
        self.server.claims = []
        self.server.arrival = None
        self.server.refuse = {}
        self.addCleanup(self.server.server_close)
        threading.Thread(target=self.server.serve_forever, args=(0.02,), daemon=True).start()
        self.addCleanup(self.server.shutdown)

    def invoke(self, expected=2, check=False, **inputs):
        origin = f'http://127.0.0.1:{self.server.server_port}'
        output = self.root / 'output'
        output.write_text('')
        summary = self.root / 'summary'
        summary.write_text('')
        env = dict(PATH=os.environ['PATH'], CLIENT=CLIENT, HOME=self.root, RUNNER_TEMP=self.root,
                   GITHUB_OUTPUT=output, GITHUB_STEP_SUMMARY=summary, GITHUB_SHA='abc123',
                   GITHUB_SERVER_URL='https://github.example.com', GITHUB_RUN_ID='98765',
                   GITHUB_REPOSITORY='example/private-repo', LINK_WORKFLOW='false',
                   FLEET_ORIGIN=origin, WRITER_TOKEN=WRITER, CONTROL_TOKEN=CONTROL,
                   BUILD='', LABEL='', PLATFORM='', APP_ID='', UPLOAD='', FLOWS='-suite.yml',
                   PARALLEL='1', RETRIES='0', DASHBOARD_ORIGIN='')
        env.update(inputs)
        if check:
            del env['CLIENT']  # the action checks its inputs before there is a client
        result = subprocess.run(['bash', SCRIPT, *(['check'] if check else [])], cwd=self.root, env=env, capture_output=True,
                                text=True, timeout=15)
        public = result.stdout + result.stderr + summary.read_text() + output.read_text()
        self.public = public
        self.annotations = result.stdout
        for private in [origin, WRITER, CONTROL, '-suite.yml', 'private server response', 'private-repo']:
            self.assertNotIn(private, public)
        self.assertEqual(result.returncode, expected, public)
        for route, auth in self.server.calls:
            reads = ('/api/v1/builds/42', '/api/v1/launch-defaults')
            token = CONTROL if route in reads or route.startswith('/api/v1/devices') else WRITER
            self.assertEqual(auth, 'Bearer ' + token, route)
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
                self.assertEqual(outputs['run-url'], f'https://review.example.com/?run={RUN}#runs')
                self.assertNotIn('first-failure-url', outputs)
                self.assertNotIn('jobUrl', self.server.run['ci'])
                self.assertEqual(outputs['exit-code'], '2')
                self.assertIn('<skipped', Path(outputs['junit']).read_text())
                self.assertEqual(json.loads(Path(outputs['results']).read_text())['exit_code'], 2)
                self.assertIn('https://review.example.com/?run=' + RUN, (self.root / 'summary').read_text())
                self.assertEqual(sum(route == '/api/v1/builds' for route, _ in self.server.calls), requests)

    def test_invalid_worker_options_fail_before_upload(self):
        for field, values in [
            ('WORKER_POLICY', ['', 'shared', 'single-use', 'single_use --no-record', 'agents_only\n']),
            ('QUEUE_SECONDS', ['', '-1', '01', '301', '1.0', '2 --no-record', '1\n']),
        ]:
            for value in values:
                with self.subTest(field=field, value=value):
                    self.assertEqual(self.invoke(UPLOAD='App.app.zip', LABEL='release/main', **{field: value}), {})
                    self.assertEqual(self.server.calls, [])

    def test_worker_policy_never_falls_back_to_shared_or_unversioned_devices(self):
        (self.root / '-suite.yml').write_text('steps: [{launch: com.example.notes}]')
        shared = dict(name='Phone', displayName='Phone', sessionId='a' * 43, revision='b' * 43,
                      platform='iOS', kind='simulator', busy=False, hidden=False, state='booted')
        for policy in ('agents_only', 'single_use'):
            with self.subTest(policy=policy):
                self.server.calls.clear()
                self.server.devices = [shared, dict(shared, sessionId='c' * 43, revision=None,
                                                   capabilities=['agents_only', 'single_use'])]
                if policy == 'single_use':
                    self.server.devices.append(dict(shared, sessionId='d' * 43, capabilities=['agents_only']))
                outputs = self.invoke(BUILD='42', WORKER_POLICY=policy)
                self.assertEqual(outputs['run-id'], RUN)
                self.assertIn('no matching fleet device available', Path(outputs['results']).read_text())
                self.assertEqual([path for path, _ in self.server.calls if 'devices' in path], ['/api/v1/devices'])

    def test_only_eligible_devices_receive_a_claim(self):
        # This HTTP fixture stops at the WebSocket upgrade. The CLI must report
        # the failed connection without trying the adjacent shared device.
        (self.root / '-suite.yml').write_text('steps: [{launch: com.example.notes}]')
        shared = dict(name='Phone', displayName='Phone', sessionId='a' * 43, revision='b' * 43,
                      platform='iOS', kind='simulator', busy=False, hidden=False, state='booted')
        for policy, features, queued in [('any', [], False), ('agents_only', ['agents_only'], False),
                                         ('single_use', ['agents_only', 'single_use'], False),
                                         ('single_use', ['agents_only', 'single_use'], True)]:
            with self.subTest(policy=policy):
                self.server.calls.clear()
                self.server.claims.clear()
                self.server.devices = [shared]
                eligible = dict(shared, sessionId='e' * 43, revision='f' * 43, capabilities=features)
                if queued:
                    self.server.arrival = eligible
                elif features:
                    self.server.devices.append(eligible)
                outputs = self.invoke(BUILD='42', WORKER_POLICY=policy, QUEUE_SECONDS='3' if queued else '0')
                self.assertEqual(outputs['exit-code'], '2')
                routes = [path for path, _ in self.server.calls]
                self.assertEqual(routes.count('/api/v1/devices'), 2 if queued else 1)
                self.assertEqual(len(self.server.claims), 1)
                path, query = self.server.claims[0]
                if queued:
                    self.assertEqual(path, '/api/v1/devices/any')
                    self.assertEqual(query['candidate'], [eligible['sessionId'] + '.' + eligible['revision']])
                    self.assertIn(query['wait'], [['1'], ['2'], ['3']])
                else:
                    selected = eligible if features else shared
                    self.assertEqual(path, '/api/v1/devices/' + selected['sessionId'])
                    self.assertEqual(query, {'revision': [selected['revision']]})

    def test_queue_expiry_does_not_relax_worker_policy(self):
        (self.root / '-suite.yml').write_text('steps: [{launch: com.example.notes}]')
        self.server.devices = [dict(name='Shared', displayName='Shared', sessionId='a' * 43, revision='b' * 43,
                                    platform='iOS', kind='simulator', busy=False, hidden=False, state='booted')]
        outputs = self.invoke(BUILD='42', WORKER_POLICY='single_use', QUEUE_SECONDS='2')
        self.assertEqual(outputs['run-id'], RUN)
        self.assertIn('fleet admission timed out', Path(outputs['results']).read_text().lower())
        routes = [path for path, _ in self.server.calls if 'devices' in path]
        self.assertGreaterEqual(len(routes), 2)
        self.assertEqual(set(routes), {'/api/v1/devices'})

    def test_workflow_link_and_public_dashboard_are_independent(self):
        outputs = self.invoke(BUILD='42', LINK_WORKFLOW='true', GITHUB_SERVER_URL='https://github.example.com:8443/')
        self.assertEqual(self.server.run['ci']['jobUrl'],
                         'https://github.example.com:8443/example/private-repo/actions/runs/98765')
        self.assertNotIn('run-url', outputs)
        self.assertNotIn('first-failure-url', outputs)
        self.assertNotIn('https://', (self.root / 'summary').read_text())
        self.assertNotIn('run_url', json.loads(Path(outputs['results']).read_text()))
        outputs = self.invoke(BUILD='42', DASHBOARD_ORIGIN='https://Review.example.com:443/')
        self.assertEqual(outputs['run-url'], f'https://review.example.com/?run={RUN}#runs')
        self.assertNotIn('jobUrl', self.server.run['ci'])

    def test_link_outputs_only_accept_the_configured_origin_and_current_run(self):
        client = self.root / 'fixture'
        client.write_text('''#!/usr/bin/env bash
printf '%s' "$REPORT"
exit 1
''')
        client.chmod(0o700)
        base = f'https://review.example.com:8443/?run={RUN}'
        report = dict(exit_code=1, flows=[dict(status='failed')], run_id=RUN, run_url=base + '#runs')
        def invoke(**fields):
            return self.invoke(expected=1, CLIENT=client, BUILD='42', DASHBOARD_ORIGIN='https://REVIEW.example.com:08443/',
                               REPORT=json.dumps({**report, **fields}))
        for suffix in ['&case=2#runs', '&case=2&step=1#runs']:
            outputs = invoke(first_failure_url=base + suffix)
            self.assertEqual(outputs['first-failure-url'], base + suffix)
            self.assertEqual(outputs['run-url'], base + '#runs')
        for suffix in ['&case=0#runs', '&case=2&step=0#runs', '&case=1#runs\nother=1',
                       '&case=1#runs\n', '&case=2&token=secret#runs', 'x&case=1#runs']:
            outputs = invoke(first_failure_url=base + suffix)
            self.assertNotIn('first-failure-url', outputs)
            self.assertNotIn('other', outputs)
        for fields in [dict(run_url='https://internal.example.com/?run=' + RUN + '#runs'),
                       dict(run_url=base + '#runs\nother=1'), dict(run_id=RUN + '\n'), dict(run_url=None)]:
            outputs = invoke(**fields, first_failure_url=base + '&case=1#runs')
            self.assertNotIn('run-url', outputs)
            self.assertNotIn('first-failure-url', outputs)
            self.assertNotIn('other', outputs)
        outputs = self.invoke(expected=1, CLIENT=client, BUILD='42', REPORT=json.dumps(report))
        self.assertNotIn('run-url', outputs)

    def test_invalid_links_stop_before_upload(self):
        for inputs in [dict(LINK_WORKFLOW='yes'), dict(GITHUB_RUN_ID='0'), dict(GITHUB_REPOSITORY='a/..'),
                       dict(GITHUB_REPOSITORY='a/b\nother=1'), dict(GITHUB_SERVER_URL='http://example.org'),
                       dict(GITHUB_SERVER_URL='https://user@example.org'), dict(GITHUB_SERVER_URL='https://example.org/path'),
                       dict(DASHBOARD_ORIGIN='https://example.org?private'), dict(DASHBOARD_ORIGIN='https://example.org:0'),
                       dict(DASHBOARD_ORIGIN='https://example.org:65536'), dict(DASHBOARD_ORIGIN='https://example.org\nx=1')]:
            with self.subTest(inputs=inputs):
                self.assertEqual(self.invoke(UPLOAD='App.app.zip', **{'LINK_WORKFLOW': 'true', **inputs}), {})
                self.assertEqual(self.server.calls, [])

    def test_bad_combinations_stop_before_any_request(self):
        for inputs in [dict(BUILD='latest'), dict(BUILD='42', LABEL='branch'),
                       dict(UPLOAD='App.app.zip', RETRIES='4'), dict(BUILD='42', RETRIES='1 --no-record'),
                       dict(UPLOAD='App.app.zip', BUILD='42'), dict(BUILD='42', PARALLEL='17'),
                       dict(BUILD='42', CONTROL_TOKEN=WRITER), dict(BUILD='42\nother=1')]:
            self.assertEqual(self.invoke(**inputs), {})
            self.assertEqual(self.server.calls, [])

    def test_the_check_refuses_bad_inputs_without_a_client_or_a_request(self):
        before = {'-suite.yml', 'App.app.zip', 'output', 'summary'}
        for inputs, words in [
            (dict(BUILD='42', CONTROL_TOKEN=WRITER), 'separate control and writer tokens'),
            (dict(BUILD='42', PARALLEL='17'), 'parallel must be'),
            (dict(BUILD='42', WORKER_POLICY='shared'), 'worker-policy must be'),
            (dict(BUILD='42', QUEUE_SECONDS='301'), 'queue-seconds must be'),
            (dict(BUILD='42', RETRIES='4'), 'retries must be'),
            (dict(BUILD='42', REQUIRE_REPORT='yes'), 'require-report must be'),
            (dict(BUILD='latest', APP_ID='x', PLATFORM='ios'), 'Invalid app-id'),
            (dict(BUILD='42', FLOWS='missing.yml'), 'Choose a flow file'),
            (dict(BUILD='42', DASHBOARD_ORIGIN='http://example.org'), 'requires an HTTPS origin'),
            (dict(BUILD='42', LINK_WORKFLOW='yes'), 'link-workflow must be'),
            (dict(UPLOAD='App.app.zip', BUILD='42'), 'Do not combine upload'),
            (dict(UPLOAD='App.app.zip', PLATFORM='ios'), 'Do not combine upload'),
            (dict(UPLOAD='Missing.app.zip'), 'regular build archive'),
            (dict(BUILD='latest'), 'latest needs app-id and platform'),
            (dict(BUILD='42', LABEL='branch'), 'cannot be combined with selection filters'),
            (dict(), 'a positive build ID'),
            (dict(BUILD='42\nother=1'), 'a positive build ID'),
        ]:
            with self.subTest(inputs=inputs):
                self.assertEqual(self.invoke(check=True, **inputs), {})
                self.assertIn(words, self.public)
                self.assertEqual(self.server.calls, [])
                self.assertEqual(set(os.listdir(self.root)), before)

    def test_the_check_passes_good_inputs_and_writes_nothing(self):
        before = {'-suite.yml', 'App.app.zip', 'output', 'summary'}
        for inputs in [dict(BUILD='42'), dict(BUILD='latest', APP_ID='7', PLATFORM='android', LABEL='release/main'),
                       dict(UPLOAD='App.app.zip', APP_ID='7', LABEL='release/main')]:
            with self.subTest(inputs=inputs):
                self.assertEqual(self.invoke(expected=0, check=True, **inputs), {})
                self.assertEqual(self.public, '')
                self.assertEqual(self.server.calls, [])
                self.assertEqual(set(os.listdir(self.root)), before)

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

    def test_a_refused_writer_token_is_never_taken_for_a_recorded_run(self):
        # The real client: the hub refuses to record the run, and the suite's own result stays.
        self.server.refuse[('POST', '/api/v1/runs')] = 401
        outputs = self.invoke(BUILD='42')
        self.assertNotIn('run-id', outputs)
        self.assertEqual(outputs['exit-code'], '2')
        self.assertEqual(json.loads(Path(outputs['results']).read_text())['reporting'], 'token_refused')
        self.assertIn('::warning title=Fleet run not recorded::', self.annotations)
        self.assertIn('did not accept the writer-token input', self.annotations)
        self.assertNotIn('no hub run was created', self.public)

    def test_reporting_problems_warn_or_fail_as_asked_and_keep_the_flows_result_visible(self):
        client = self.root / 'stand-in'
        client.write_text('''#!/usr/bin/env bash
printf '%s' "$REPORT"
exit "$STATUS"
''')
        client.chmod(0o700)
        for status, fields, require, expected, words in [
            (0, dict(reporting='token_refused'), 'false', 0,
             ['::warning', 'did not accept the writer-token input', 'The flows passed;']),
            (0, dict(reporting='token_not_allowed'), 'true', 2,
             ['::error', 'may not record runs', 'The flows passed, but require-report is true']),
            (1, dict(reporting='token_refused'), 'true', 1,
             ['::error', 'At least one flow failed, but require-report is true']),
            (0, dict(), 'true', 2, ['::error', 'gave it no run ID', 'The flows passed']),
            (0, dict(reporting='incomplete', run_id=RUN), 'false', 0, ['::warning', 'is incomplete']),
            (0, dict(reporting='failed'), 'false', 0, ['::warning', 'tether-fleet doctor hub --hub <hub>']),
            (0, dict(reporting='recorded', run_id=RUN), 'true', 0, []),
        ]:
            with self.subTest(fields=fields, require=require):
                report = dict(exit_code=status, flows=[dict(status='passed')], **fields)
                outputs = self.invoke(expected=expected, CLIENT=client, BUILD='42', STATUS=str(status),
                                      REQUIRE_REPORT=require, REPORT=json.dumps(report))
                # The flow command's own code stays in the output whatever the step does.
                self.assertEqual(outputs['exit-code'], str(status))
                self.assertEqual('run-id' in outputs, 'run_id' in fields)
                for word in words:
                    self.assertIn(word, self.annotations)
                if not words:
                    self.assertNotIn('::', self.annotations)
                self.assertIn('Fleet: the flows passed.' if status == 0 else 'At least one flow failed', self.public)
        self.assertEqual(self.invoke(BUILD='42', REQUIRE_REPORT='yes'), {})
        self.assertIn('require-report must be true or false', self.public)

    def test_require_report_fails_when_the_client_does_not_say_the_run_was_recorded(self):
        # A client from before the reporting field (install: false with an older tether-fleet)
        # gives a run ID even when a later report, such as finishing the run, did not reach the
        # hub. With require-report, a run ID alone must not pass for a recorded run.
        client = self.root / 'stand-in'
        client.write_text('''#!/usr/bin/env bash
printf '%s' "$REPORT"
exit 0
''')
        client.chmod(0o700)
        report = dict(exit_code=0, flows=[dict(status='passed')], run_id=RUN)
        outputs = self.invoke(expected=2, CLIENT=client, BUILD='42', REQUIRE_REPORT='true',
                              REPORT=json.dumps(report))
        self.assertEqual(outputs['exit-code'], '0')
        self.assertIn('::error title=Fleet run not recorded::', self.annotations)

    def test_each_refused_request_names_the_input_and_what_to_do(self):
        for refuse, inputs, words in [
            ((('POST', '/api/v1/builds'), 401), dict(UPLOAD='App.app.zip', LABEL='release/main'),
             ['Upload failed. The hub did not accept the writer-token input', 'Settings > Tokens']),
            ((('GET', '/api/v1/builds'), 403), dict(BUILD='latest', APP_ID='7', PLATFORM='ios'),
             ['Cannot list builds. The writer-token input is not allowed', 'Build write token']),
            ((('GET', '/api/v1/builds/42'), 401), dict(BUILD='42'),
             ['could not finish', 'did not accept the control-token input']),
        ]:
            with self.subTest(refuse=refuse):
                self.server.refuse = dict([refuse])
                self.invoke(**inputs)
                for word in words:
                    self.assertIn(word, self.public)
                self.assertNotIn('no hub run was created', self.public)


class Files(SimpleHTTPRequestHandler):
    def log_message(self, *args):
        pass


def action_steps():
    """The action's steps in order, as the text of each."""
    return SCRIPT.with_name('action.yml').read_text().split('\n  steps:\n', 1)[1].split('    - name: ')[1:]


def step_environment(step):
    return step.split('      env:\n', 1)[1].split('      run:', 1)[0].splitlines()


class Steps(unittest.TestCase):
    def test_the_inputs_are_checked_before_the_client_is_built(self):
        check, prepare, run = action_steps()
        self.assertTrue(check.startswith('Check the inputs\n'))
        self.assertIn('run: bash "$GITHUB_ACTION_PATH/run.sh" check\n', check)
        self.assertEqual(step_environment(check), [line for line in step_environment(run) if 'CLIENT:' not in line])
        self.assertIn('cargo install', prepare)

    def test_the_step_that_compiles_is_given_no_token(self):
        compiles = [step for step in action_steps() if 'cargo install' in step]
        self.assertEqual(len(compiles), 1)
        for line in step_environment(compiles[0]):
            self.assertNotRegex(line, '(?i)token')


def prepare_step():
    """The script of the step that prepares the client, as the runner would run it."""
    text = SCRIPT.with_name('action.yml').read_text()
    step = text.split('- name: Prepare Fleet client', 1)[1].split('- name: Run flows', 1)[0]
    return textwrap.dedent(step.split('      run: |\n', 1)[1])


def check_source(version, root):
    """Build with the action, then exercise that same client with installation disabled."""
    env = dict(PATH=os.environ['PATH'], HOME=root, RUNNER_TEMP=root, GITHUB_ACTION_PATH=SCRIPT.parent,
               RUSTUP_HOME=os.environ.get('RUSTUP_HOME', Path.home() / '.rustup'),
               CARGO_TARGET_DIR=root / 'target', RELEASE_VERSION='', RELEASE_SHA256='')
    for name in ('CARGO_HOME', 'CARGO_NET_OFFLINE'):
        if name in os.environ:
            env[name] = os.environ[name]

    def prepare(install):
        output = root / install
        result = subprocess.run(['bash', '-c', prepare_step()], cwd=root, check=True,
                                env=dict(env, INSTALL_CLIENT=install, GITHUB_OUTPUT=output),
                                stdout=subprocess.PIPE, text=True)
        if result.stdout.strip() != f'tether-fleet {version}':
            raise ValueError(f'Expected tether-fleet {version} with install={install}')
        return Path(output.read_text().removeprefix('client=').strip()).resolve(strict=True)

    client = prepare('true')
    if not client.is_relative_to(root) or client.parts[-2:] != ('bin', 'tether-fleet'):
        raise ValueError('Expected a new client in the temporary install folder')
    env['PATH'] = f'{client.parent}:{env["PATH"]}'
    if prepare('false') != client:
        raise ValueError('Expected the installed client on PATH')
    flow = root / 'example.yaml'
    flow.write_text('steps: [back]\n')
    subprocess.run([client, 'flow', 'check', flow], cwd=root, env=env, check=True, timeout=30)
    print(f'Checked tether-fleet {version} from source and on PATH on {os.uname().machine}')


def install_package(folder, version, root):
    """Run the action's real installer on the combined archive, then give that client to Action."""
    name = f'tether-{version}-linux.tar.gz'
    digest, member = (folder / f'{name}.sha256').read_text().split()
    if member != name:
        raise ValueError(f'Expected a checksum for {name}')
    # The release URL ends in /v<version>/<name>. Use curl on a local file so that
    # the check can never pick up an earlier download of the same version.
    (root / f'v{version}').mkdir()
    (root / f'v{version}' / name).symlink_to((folder / name).resolve(strict=True))
    output = root / 'output'
    env = dict(PATH=os.environ['PATH'], HOME=root, RUNNER_TEMP=root, GITHUB_OUTPUT=output,
               GITHUB_ACTION_PATH=SCRIPT.parent, INSTALL_CLIENT='release', RELEASE_VERSION=version,
               RELEASE_SHA256=digest, RELEASE_BASE=root.as_uri())
    subprocess.run(['bash', '-c', prepare_step()], cwd=root, env=env, check=True, timeout=60)
    client = Path(output.read_text().removeprefix('client=').strip()).resolve(strict=True)
    arch = {'x86_64': 'x64', 'aarch64': 'arm64', 'arm64': 'arm64'}[os.uname().machine]
    if not client.is_relative_to(root) or client.parts[-3:] != (arch, 'bin', 'tether-fleet'):
        raise ValueError(f'Expected the {arch} client from {name}')
    print(f'Checking {arch}/bin/tether-fleet from {name} ({digest})', flush=True)
    return client


class ReleaseClient(unittest.TestCase):
    """install: release, against a folder served like a release's downloads."""

    def setUp(self):
        temporary = tempfile.TemporaryDirectory()
        self.addCleanup(temporary.cleanup)
        self.root = Path(temporary.name)
        (self.root / 'releases' / 'v9.9.9').mkdir(parents=True)
        (self.root / 'bin').mkdir()
        (self.root / 'temp').mkdir()
        # A client on PATH that a failed download must never fall back to.
        self.program(self.root / 'bin' / 'tether-fleet', '#!/bin/sh\necho tether-fleet 0.0.1\n')
        self.program(self.root / 'bin' / 'jq', '#!/bin/sh\nexit 0\n')
        self.program(self.root / 'bin' / 'uname',
                     '#!/bin/sh\nif [ "$1" = -s ]; then echo "$SYSTEM"; else echo "$MACHINE"; fi\n')
        handler = functools.partial(Files, directory=str(self.root / 'releases'))
        self.server = HTTPServer(('127.0.0.1', 0), handler)
        self.addCleanup(self.server.server_close)
        threading.Thread(target=self.server.serve_forever, args=(0.02,), daemon=True).start()
        self.addCleanup(self.server.shutdown)
        self.digest = self.archive()

    def program(self, path, text):
        path.write_text(text)
        path.chmod(0o755)

    def archive(self, script=None, member='bin/tether-fleet'):
        path = self.root / 'releases' / 'v9.9.9' / 'tether-9.9.9-linux.tar.gz'
        with tarfile.open(path, 'w:gz') as archive:
            for arch in ('x64', 'arm64'):
                body = script or f'echo tether-fleet 9.9.9 {arch} >&2; echo tether-fleet 9.9.9'
                data = ('#!/bin/sh\n' + body + '\n').encode()
                entry = tarfile.TarInfo(f'{arch}/{member}')
                entry.size, entry.mode = len(data), 0o755
                archive.addfile(entry, io.BytesIO(data))
        return hashlib.sha256(path.read_bytes()).hexdigest()

    def prepare(self, **given):
        output = self.root / 'output'
        output.write_text('')
        env = dict(PATH=f'{self.root / "bin"}:{os.environ["PATH"]}', HOME=self.root,
                   RUNNER_TEMP=self.root / 'temp', GITHUB_OUTPUT=output, GITHUB_ACTION_PATH=SCRIPT.parent,
                   INSTALL_CLIENT='release', RELEASE_VERSION='9.9.9', RELEASE_SHA256=self.digest,
                   RELEASE_BASE=f'http://127.0.0.1:{self.server.server_port}', SYSTEM='Linux', MACHINE='x86_64')
        env.update(given)
        result = subprocess.run(['bash', '-c', prepare_step()], cwd=self.root, env=env,
                                capture_output=True, text=True, timeout=30)
        return result, output.read_text()

    def test_one_archive_selects_the_native_program(self):
        for machine, arch, version in [('x86_64', 'x64', '9.9.9'), ('aarch64', 'arm64', 'v9.9.9'),
                                       ('arm64', 'arm64', '9.9.9')]:
            with self.subTest(machine=machine):
                result, output = self.prepare(MACHINE=machine, RELEASE_VERSION=version,
                                              RELEASE_SHA256=self.digest.upper())
                self.assertEqual(result.returncode, 0, result.stderr)
                client = Path(output.removeprefix('client=').strip())
                self.assertTrue(client.is_relative_to(self.root / 'temp'), output)
                self.assertIn(f'tether-fleet 9.9.9 {arch}', result.stderr)

    def refused(self, words, **given):
        result, output = self.prepare(**given)
        self.assertEqual(result.returncode, 2, result.stdout + result.stderr)
        self.assertEqual(output, '')
        self.assertIn(words, result.stderr)

    def test_an_archive_that_is_not_the_one_named_is_never_unpacked(self):
        for machine in ('x86_64', 'aarch64'):
            self.refused('does not have the SHA-256', MACHINE=machine, RELEASE_SHA256='0' * 64)
        path = next((self.root / 'releases' / 'v9.9.9').glob('*linux.tar.gz'))
        data = bytearray(path.read_bytes())
        data[len(data) // 2] ^= 1
        path.write_bytes(data)
        self.refused('does not have the SHA-256')
        self.assertEqual(list((self.root / 'temp').glob('*/**/bin')), [])

    def test_a_missing_release_or_a_wrong_archive_fails_without_another_client(self):
        self.refused('Could not download', RELEASE_VERSION='9.9.8')
        for machine, arch in [('x86_64', 'x64'), ('aarch64', 'arm64')]:
            self.refused('is not tether-fleet 9.9.9', MACHINE=machine,
                         RELEASE_SHA256=self.archive('echo tether-fleet 9.9.8'))
            self.refused(f'holds no {arch}/bin/tether-fleet', MACHINE=machine,
                         RELEASE_SHA256=self.archive(':', member='tether-fleet'))

    def test_inputs_and_runners_it_cannot_serve_are_refused(self):
        for version in ['', 'latest', '9.9', '9.9.9-rc1', '9.9.9/../..', '9.9.9\n', '$(touch injected)']:
            self.refused('version must name a release', RELEASE_VERSION=version)
        for digest in ['', 'abc', 'g' * 64, self.digest + '  -']:
            self.refused('sha256 must be', RELEASE_SHA256=digest)
        self.refused('Linux runners only', SYSTEM='Darwin')
        self.refused('x86_64 and arm64', MACHINE='riscv64')
        self.assertFalse((self.root / 'injected').exists())

    def test_the_other_values_of_install_stay_and_take_no_release(self):
        result, output = self.prepare(INSTALL_CLIENT='false', RELEASE_VERSION='', RELEASE_SHA256='')
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(output, f'client={self.root / "bin" / "tether-fleet"}\n')
        self.refused('go with install: release', INSTALL_CLIENT='false')
        self.refused('install must be true, false or release', INSTALL_CLIENT='yes',
                     RELEASE_VERSION='', RELEASE_SHA256='')


if __name__ == '__main__':
    with tempfile.TemporaryDirectory() as temporary:
        if sys.argv[1] == '--source':
            check_source(sys.argv[2], Path(temporary).resolve())
            sys.exit(0)
        if sys.argv[1] == '--package':
            _, folder, version = sys.argv[1:4]
            del sys.argv[1:4]
            CLIENT = install_package(Path(folder), version, Path(temporary).resolve())
        else:
            CLIENT = Path(sys.argv.pop(1)).resolve(strict=True)
        unittest.main()
