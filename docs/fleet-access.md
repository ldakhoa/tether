# HTTPS for Fleet

Set the public origin to the exact URL members will open. The scheme, host and port
also govern browser cookies, links and WebSocket upgrades. Keep the HTTP listener on
loopback. An existing [reverse proxy](fleet-proxy.md) can continue to terminate TLS.
Managing a certificate does not open a port or change the machine's trust settings.

## Import a certificate

Run these commands on the hub machine as the account running Fleet. Both `tether-hub`
and `tether hub` accept them. Use the same private state directory throughout.
For a new installation, create that directory with permissions 0700. The files
below are examples. Supply absolute paths to regular files, keep the unencrypted
private key at 0600 and use a new folder for every rotation.

```sh
export TETHER_HUB_STATE_DIR="$HOME/.local/state/tether-hub"
export TETHER_HUB_PUBLIC_ORIGIN=https://fleet.example.com:8443
tether-hub access import /etc/fleet/v1/chain.pem /etc/fleet/v1/key.pem
tether-hub access status --json
```

Put the leaf certificate first, followed by intermediate certificates. Fleet checks
the host name or IP, validity period, trust chain and matching key. To use your
own authority, append its public CA file to the import command and distribute the
CA to clients through your usual trust policy. Keep the CA signing key off the hub.
Use the platform trust store by omitting the CA file.

The private `access.json` in the state folder records paths, certificate fingerprints
and expiry. Import leaves your key in its original file. Back up the versions and
their permissions separately. Status shows the SHA-256 fingerprint and expiration.
In JSON, `renewSoon` turns true when a third of the lifetime remains, or half for a
certificate that lasts ten days or less. A long-lived one counts from 30 days before
it expires. A failed recheck gives a nonzero exit and reports `valid` as false. Never
include keys in a support request.

## Issue and renew with DNS-01

An operator with control of the domain can use [lego 5](https://go-acme.github.io/lego/obtain/)
to prove ownership through DNS. You can use a private address behind the public name.
A publicly trusted certificate discloses the name to public certificate logs. Use
[import](#import-a-certificate) instead when you have a private name or no DNS credentials.

Install a trusted copy of lego 5 and give its absolute path. Prepare a private JSON
file owned by the hub operator. Protect the file and each credential with mode 0600.
Keep tokens out of commands, logs and this file. The example below keeps issuance
disabled until the operator agrees to the certificate authority's terms.

```json
{
  "provider": "cloudflare",
  "lego": "/usr/local/bin/lego",
  "email": "operator@example.com",
  "token_file": "/etc/fleet/dns.token",
  "accept_terms": false
}
```

- For [Cloudflare](https://go-acme.github.io/lego/dns/cloudflare/), scope the token
  to the required zone with DNS edit and zone read access. You can supply zone read
  permission in a separate token through `zone_token_file`.
- For [Vercel](https://go-acme.github.io/lego/dns/vercel/), change `provider` to
  `vercel`, set `token_file` to the Vercel token file and add `team_id` if the zone
  belongs to a team. Omit `zone_token_file`.

Set the same state directory and HTTPS public origin as above. The offline check
requires a DNS name, verifies the settings and file permissions, and calls only
`lego --version`. It cannot verify live permissions, propagation or reachability.

```sh
tether-hub access dns-check /etc/fleet/dns.json --json
```

Review the [Let's Encrypt subscriber agreement](https://letsencrypt.org/repository/).
Only after agreeing and authorizing DNS changes, set `accept_terms` to `true`.

### Try it first

A trial makes the whole request with the authority's test server, whose certificates no browser
trusts and which does not count against the limits of the real one:

```sh
tether-hub access issue --staging /etc/fleet/dns.json
```

It writes the challenge's DNS record through your provider, checks the name, key and dates of the
certificate, looks whether the challenge's record is gone again, and says what a real run would do.
It works with an account of its own in a private temporary folder, which it deletes, and leaves the
hub's state folder as it was. The hub refuses to import or select a trial's certificate. To use
another test authority, set `directory` in the file to its `https://` ACME directory. A real run
refuses such a file, and a trial refuses the directory of a production authority.

### Issue and renew

For the first certificate on an unconfigured hub run the following command.

```sh
tether-hub access issue /etc/fleet/dns.json
```

Run the renewal check regularly under the same system account, for example once a
day from your existing service manager. Keep the same origin, provider, team and
account email. You can rotate token files without changing that identity.
lego waits up to eight minutes before a scheduled renewal and DNS changes take time
to spread, so allow the job 25 minutes. In a terminal the command skips that wait.

```sh
tether-hub access renew /etc/fleet/dns.json
tether-hub access status --json
```

Both commands use lego's DNS challenge and renewal rules. They can contact the
provider and Let's Encrypt. Fleet supplies the credential paths through the
provider's `_FILE` variables. It keeps lego's account and certificate data under
`acme/` in the private state directory. Back up this folder as sensitive key
material. The selected generation is separate from lego's working files. Fleet keeps
the current and previous generation and deletes the keys of older ones.

An unchanged result preserves the rollback history. If an operator replaces or
restores a certificate while a renewal runs, the operator's choice stays selected and
the renewal fails. An interrupted request can leave a DNS challenge or a new
certificate in the client's working directory. Inspect the authority and DNS state
before trying again. A failed request never causes an automatic second attempt or a
switch to HTTP. Use `access status` to see which certificate remains selected.

If the client stopped while it was saving a renewal, its certificate and key may not
match. Fleet refuses such a pair and keeps the current certificate selected. Move only
`acme/certificates` aside, so that the account stays, and run the command again. That
orders a new certificate.

If DNS services are unavailable, check `tether-hub access status --json` before retrying.
A still-valid certificate can keep serving. For an offline replacement, use a versioned chain
and matching key from your private authority for the same origin. Use [import](#import-a-certificate)
for the first certificate or [replace](#rotate-and-restore) for an existing selection. Make sure
clients can resolve that name privately and already trust the authority. Without a valid chain,
keep external access closed and use the loopback listener for local checks.

## Serve HTTPS on a private network

Use the address of one loopback, LAN, private IPv6 or private overlay interface
on this machine. For example, if the certificate covers `fleet.example.com` and
that name resolves to `10.0.0.12` on your team network, keep the environment from
the import example and run the following command.

```sh
tether-hub serve --listen 127.0.0.1:48640 --https 10.0.0.12
```

The hub opens HTTPS on port 8443 in this example. `--https` says only where this machine
listens. It publishes nothing: other machines find the hub once the name leads to this address
in their DNS, through a record you add or one the hub [publishes](#publish-the-hubs-address).
The port always comes from `--public-origin`. HTTP remains on loopback for local diagnostics.
If both listeners use the same IP address, give them different ports.
Wildcard binds and public interface addresses are refused in this mode. Restrict the HTTPS port
to your team with the host firewall. Leave `--https` unset if a reverse proxy already handles
encryption on that port.

The TLS socket accepts the configured host and port. It ignores forwarded addresses
and checks the origin of browser requests. Both sockets share the same accounts,
connection limit, device approvals and authorizations. Verify `/healthz` from a
second machine with normal certificate checks enabled, then connect an authorized
Mac and open a session to confirm WebSocket traffic. The health endpoint alone
cannot establish that a Mac joined.

After a rotation, compare `tether-hub access status --json` with the running hub's
`tether-hub status --json`. The latter reports `hub.https.listen`, `sha256`,
`expires` and `reload_error`. The hub checks the selection every two seconds.
Already connected clients keep their sockets. New connections use the validated
replacement. Check an existing WebSocket connection and reconnect a second authorized client
with normal certificate verification. A failed reload keeps the last good certificate in memory
until it expires. New TLS handshakes then fail until the operator selects a valid one.

To return to a separate proxy, restart without `--https` or `TETHER_HUB_HTTPS`
and leave the public origin unchanged. Check the proxy before retiring the old
certificate files. Keep the hub state directory and its accounts intact.

## Publish the hub's address

With the [DNS settings file](#issue-and-renew-with-dns-01) the hub can write the record that
leads its name to its private address. It is off until you ask for it. Look first, then publish:

```sh
export TETHER_HUB_HTTPS=10.0.0.12
tether-hub access publish-address /etc/fleet/dns.json --dry-run
tether-hub access publish-address /etc/fleet/dns.json
```

The address is the one `--https` or `TETHER_HUB_HTTPS` names. If a proxy on this machine serves
HTTPS instead, give the address with `--address 10.0.0.12`.

**Everyone who knows the name can look up this address in public DNS**, also when it is a private
one. The command says so and asks. Without a terminal it needs `--yes`.

| Address | Published |
| --- | --- |
| Private: `10.0.0.0/8`, `172.16.0.0/12`, `192.168.0.0/16`, `fc00::/7` | Yes |
| Shared range `100.64.0.0/10`, which some overlay networks use | With `--allow-shared-range` |
| Public | With `--public`, because the name then leads strangers to the hub |
| Loopback, link-local, reserved | Never |

The hub changes and deletes only the record it wrote. It keeps that record's id and value in
`access-address.json` in its state folder and writes a random mark into the record's comment. If
the name already has another address, several addresses, a CNAME or a record behind the
provider's proxy, or if someone edited the hub's record, the command says so and changes nothing.
A record that already has the right address is left alone and does not become the hub's. The
record lives 300 seconds in caches and is never proxied. Two hubs with one name do not
overwrite each other's record.

To keep the record right when the machine's address changes, add `"publish_address": true` to the
file. `access issue` and `access renew` then publish the `--https` address after the
certificate's work, without asking, so give the renewal job the same `TETHER_HUB_HTTPS` as the
hub. An address that needs `--allow-shared-range` or `--public` needs the option there too. A
problem with the record never changes the result of the certificate's work.
`access status` shows the record and the last problem, under `address` with `--json`.

To take the record away, or before you change the name, the provider or between IPv4 and IPv6:

```sh
tether-hub access publish-address /etc/fleet/dns.json --remove
```

Do not edit the hub's record at the provider while one of these commands runs: neither provider
can refuse a change because the record was edited a moment before.

## When another machine cannot reach the hub

Run these on the other machine, on the network your team uses. They need the hub running with
`--https`.

1. **Does the name lead to the hub?** Compare the answer of the machine's own DNS with that of a
   public one:

   ```sh
   dig +short fleet.example.com
   dig +short fleet.example.com @1.1.1.1
   ```

   If neither has the address, the record is missing or a few minutes too young. If only the
   public one has it, the router or DNS service drops private addresses from its answers. This
   is called rebinding protection. Allow the hub's name in its settings (often "DNS rebind" or
   "private domains"), add the record to your own DNS, or let these machines use another DNS
   service.
2. **Does the machine reach the hub?** Ask the address directly, with the name the certificate
   is for:

   ```sh
   curl --resolve fleet.example.com:8443:10.0.0.12 https://fleet.example.com:8443/healthz
   ```

   An answer means only DNS is wrong. `Connection refused` means the hub does not listen on that
   address and port. A timeout means something in between drops the traffic: the hub machine's
   firewall, another network, or client isolation. Guest networks and some access points keep
   their devices from seeing each other. To tell them apart, try the same command from a machine
   connected by cable, or on the main network. Turn isolation off for this network, or put both
   machines on one without it, or on a private overlay network.
3. **Is it the certificate?** An error about the certificate comes from a wrong name, an expired
   certificate or a private CA this machine does not trust. `tether-hub access status` on the hub
   says which certificate is selected.

## Reach the hub through an SSH tunnel

A hub behind NAT or a home router can be published through a small server you control. The
hub keeps an OpenSSH reverse forward from `127.0.0.1:<remote_port>` on that server to a private
socket of its own, and the server's HTTPS proxy sends the public name there. No port opens on
the hub's network, and the hub needs only the system's `ssh`.

**The server's proxy decrypts HTTPS.** It sees passwords, session cookies, device screens and
everything typed into them. Treat the server as part of the hub: keep it updated, give few
people access to it, and protect it as you protect the hub machine. Run nothing else on it that
you would not trust with the hub: every account and program there can connect to the forward's
port, where the hub believes the visitor's address it is told, and can listen on that port itself
while the hub is away and so receive what the proxy sends.

### On the server

The server needs OpenSSH 7.8 or later and a reverse proxy with a certificate for the public
name, such as Caddy. Make an account that may do nothing but hold the forward:

```sh
sudo useradd --system --create-home --shell /usr/sbin/nologin tether-tunnel
```

On the hub machine, make a key for the tunnel alone, without a passphrase, since the hub cannot
type one:

```sh
ssh-keygen -t ed25519 -N '' -f ~/.config/tether-hub/tunnel_ed25519
```

Put its public half in `~tether-tunnel/.ssh/authorized_keys` on the server, on one line. The
options take away the shell, the agent and every reverse forward but the one:

```text
restrict,port-forwarding,permitlisten="127.0.0.1:39002" ssh-ed25519 AAAA… tether-hub
```

`permitlisten` limits only reverse forwards: the same key could still open connections through
the server to anything it reaches (`ssh -L`, `-D` or `-W`) and forward sockets. The server's own
settings close that, and are the second lock if the key line is ever changed. Add this block at
the end of `/etc/ssh/sshd_config`:

```text
Match User tether-tunnel
    AllowTcpForwarding remote
    AllowStreamLocalForwarding no
    PermitListen 127.0.0.1:39002
    PermitTTY no
    ClientAliveInterval 15
    ClientAliveCountMax 3
```

The last two lines make the server notice a hub that went away and free the port within a
minute. Check the file with `sudo sshd -t` before you reload `sshd`: a mistake there can lock
everyone out of the server.

The proxy sends the public name to the forward. With Caddy, which also gets the certificate:

```text
fleet.example.com {
    reverse_proxy 127.0.0.1:39002
}
```

The hub tells its visitors apart by `X-Forwarded-For`, so the proxy must set it, or append the
address it was connected from. Without it every visitor shares one sign-in limit. An
[administrator token](fleet-hub.md#from-another-computer) also needs `X-Forwarded-Proto: https`
from the proxy. Caddy sets both by default. With a CDN in front of the server's proxy, the proxy
must pass on the visitor's address rather than the CDN's: in Caddy, list the CDN's address ranges
under the global `servers { trusted_proxies static … }` option and send
`header_up X-Forwarded-For {client_ip}`. If the CDN uses a small fixed set of addresses, listing those exact addresses in
the hub's `--trusted-proxies` also works: the hub skips them in the chain.

Let the firewall open only HTTPS and SSH (and port 80 only if your certificate needs it). The
forward listens on `127.0.0.1` alone and is never reached from outside.

### On the hub

Get the server's host key without trusting the network you fetch it over. Read its fingerprint
on the server itself, for example in the provider's console:

```sh
ssh-keygen -lf /etc/ssh/ssh_host_ed25519_key.pub
```

Then fetch the key on the hub machine (add `-p` with the port if it is not 22), compare the
fingerprint, and keep the file only if they match:

```sh
ssh-keyscan -t ed25519 edge.example.com > ~/.config/tether-hub/tunnel_known_hosts
ssh-keygen -lf ~/.config/tether-hub/tunnel_known_hosts
```

Write the settings to a private file (`chmod 600`) of at most 16 KiB. `port` defaults to 22,
`ssh` to `/usr/bin/ssh`, and `ca_file` is needed only when the server's certificate comes from a
private CA. Paths are absolute, also the one of this file, and `host` holds no port.

```json
{
  "host": "edge.example.com",
  "user": "tether-tunnel",
  "identity_file": "/Users/someone/.config/tether-hub/tunnel_ed25519",
  "known_hosts_file": "/Users/someone/.config/tether-hub/tunnel_known_hosts",
  "remote_port": 39002
}
```

Check the settings offline, then start the hub with them (`TETHER_HUB_TUNNEL` works too, and
`tether hub serve` takes the same option, with or without `--join`):

```sh
tether-hub access tunnel-check ~/.config/tether-hub/tunnel.json \
  --public-origin https://fleet.example.com
tether-hub serve --listen 127.0.0.1:48640 --public-origin https://fleet.example.com \
  --tunnel ~/.config/tether-hub/tunnel.json
```

With a state folder, the check also verifies that the tunnel’s private socket path fits.
Choose a shorter `--state-dir` if that path would exceed 103 bytes.
The check reads the files, asks `ssh -G` how it would read the options, and makes sure the key
has no passphrase. It connects to nothing. The hub runs `ssh` with a fixed set of options (no
agent, no other forwards, strict host key checking against your file only), in a private folder
under the state folder, with an empty environment. `ssh` ends with the hub, even when the hub is
killed. When the connection drops, the hub starts `ssh` again after 1 second, then waits
twice as long each time, up to a minute, and keeps serving everything else meanwhile.

To prove the way through, the hub requests `/healthz` at each of the public name's addresses in turn
with a random value, every 5 seconds until it works and every minute after that. After one failed
probe it tries again 5 seconds later before it calls the tunnel down. The tunnel counts as up only
when the request arrives through this hub's own forward and the hub's answer comes back. `tether-hub
status` says how the tunnel is, and `status --json` gives `hub.tunnel` with `server`, `state`,
`since` and `problem`. `since` is when the tunnel last worked or stopped working; trying again does
not change it:

| State | Meaning |
| --- | --- |
| `starting` | `ssh` is starting, or the public address has not been proved yet. |
| `up` | The public address reaches this hub through the tunnel. |
| `unchecked` | `ssh` runs, but from this machine the public name leads straight to the hub (its `--https` listener, or a local DNS record), so the way through the server cannot be checked here. Check from outside the network. |
| `down` | `ssh` ended, or two probes in a row failed after the tunnel was up. The problem says which side to fix: the key was refused, the server's host key changed, the port is taken on the server, the server's proxy does not forward the name or the hub's answers, another hub answers, or the certificate. |

The hub's log says each change once, with `ssh`'s last line. The [events](fleet-hub.md#recent-hub-events)
record `tunnel.connected` and `tunnel.lost`.

Requests through the tunnel count as coming from a trusted proxy for the public name only. They
never count as local, so local `/setup` is never offered through them, and they share the
hub's connection limit.

### Other ways in

Another tunnel program can do the same job: run it yourself, point it at the hub's loopback
`--listen` address, and start the hub with `--public-origin https://<its name>` and
`--trusted-proxies 127.0.0.1` when the program connects from loopback. Check in its own
documentation that it sets `X-Forwarded-For`, and `X-Forwarded-Proto` if you use
[administrator tokens](fleet-hub.md#from-another-computer).

On a private overlay network (a VPN or mesh network your team shares), no tunnel is needed:
[serve HTTPS on the overlay address](#serve-https-on-a-private-network) with an
[imported](#import-a-certificate) or [DNS-01](#issue-and-renew-with-dns-01) certificate.

## Rotate and restore

```sh
tether-hub access replace /etc/fleet/v2/chain.pem /etc/fleet/v2/key.pem
tether-hub access status --json
tether-hub access rollback
```

Replace must use the same public origin. A failed check leaves the current
selection intact. Retain the old files until the new chain works from another
machine. Rollback rechecks the last selection and refuses missing, changed or
expired files. If the current certificate expires, use replace with a valid one
or roll back when `canRollback` is true. A separately managed reverse proxy
still needs its own configuration and reload.

lego keeps the newest certificate it received, so the next renewal would select it
again after a rollback. Rollback therefore pauses renewals, and status reports
`renewalsPaused` in JSON. `access renew` then keeps the restored certificate and does
not contact the authority. The command starts to fail when that certificate is due,
so a monitored job tells you in time. Resume once the newer certificate works:

```sh
tether-hub access resume
```

The next renewal can then select a newer certificate. Importing one with replace also
ends the pause.
