// Only prepare non-secret fields. The hub checks the files, TLS and public
// origin at startup. A draft never needs to find or contact the relay.
function dnsName(value: string) {
  return value.length <= 253 && !/(?:^|\.)\d+$/.test(value) &&
    value.split('.').every(label => /^[a-z0-9](?:[a-z0-9-]{0,61}[a-z0-9])?$/i.test(label));
}

function plainAddress(value: string) {
  const [mailbox, domain, extra] = value.split('@');
  return value.length <= 254 && mailbox.length <= 64 && extra == null && !!domain && dnsName(domain) &&
    mailbox.split('.').every(part => /^[a-z0-9!#$%&'*+/=?^_`{|}~-]+$/i.test(part));
}

export function relayDraft(host: string, from: string, transport: string, port: string) {
  if (host && !dnsName(host)) return { field: 'host', error: 'Enter the relay DNS name without a protocol or port.' };
  if (from && !plainAddress(from)) return { field: 'from', error: 'Use one plain sender address such as fleet@example.com.' };
  if (transport !== 'tls' && transport !== 'starttls') return { field: 'transport', error: 'Choose TLS or STARTTLS.' };
  if (port && (!/^[1-9]\d{0,4}$/.test(port) || Number(port) > 65535)) {
    return { field: 'port', error: 'Use a port from 1 to 65535 or leave it empty for the default.' };
  }
  if (!host || !from) return {};
  const secure = transport === 'tls';
  return { json: JSON.stringify({ host, port: port ? Number(port) : secure ? 465 : 587, secure, from }, null, 2) };
}
