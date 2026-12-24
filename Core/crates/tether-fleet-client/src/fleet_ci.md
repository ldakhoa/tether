Running tests from a CI job. A job needs the hub's address in `TETHER_HUB_URL` and a device
control token from the job's secrets in `TETHER_HUB_API_TOKEN`. A Build write token, in
`TETHER_HUB_RUN_TOKEN`, records runs. Never print a token or pass one as an argument.

Pick one way to use a device:

- Flows: `tether-fleet flow run tests/mobile --build <id> --parallel 2 --queue-seconds 120`
  claims devices, installs the build and releases them.
- Your own test command: `tether-fleet run --platform ios -- <command>` holds one device for the
  command and releases it when the command ends.
- One action per step: `tether-fleet device connect <name> --platform android --wait 120
  --lease-seconds 600`, then `tether-fleet device tap`, `device flow` and the rest, and
  `tether-fleet device disconnect <name>` in a step that always runs. Give each job its own name:
  jobs of one user on one runner share the folder of holds.

What a job books with `bookings create` or `device connect` goes into one run without being told,
made from the CI service's own IDs. Jobs of one CI run on several machines get the same one, and a
second attempt gets another. End it in the last job, whether or not the tests passed:

```sh
tether-fleet bookings close-run "$(tether-fleet bookings new-id --from-ci)"
```

It covers bookings made with the same token. `flow run` and `run` claim devices directly and are
not part of a run. `TETHER_FLEET_RUN` or `--run` names another run, `--no-run` none. Name the job
with `--agent-label` or `TETHER_FLEET_AGENT` so that people can tell its devices apart.

Exit statuses: 0 passed, 1 the app failed a check, 2 the run could not be done, 3 no hub,
10 refused, 11 no device was free, 12 the hold ended during `run`. Only 1 says something about the
app. Do not retry a touch whose result is unknown: look at the device first.
