import { useCallback, useEffect, useRef, useState } from 'react';
import { Connection } from '../lib/connection.ts';
import { Credentials } from '../lib/credentials.ts';
import { eraseCandidate } from '../lib/deviceActions.ts';
import type { ManagementTarget } from '../lib/deviceLink.ts';
import { loadProtocol } from '../lib/protocol.ts';
import type { DeviceSessionMessage } from '../lib/sessions.ts';
import { callToolMessage } from '../lib/tools.ts';
import { INSECURE_CONTEXT_MESSAGE } from '../lib/transport.ts';
import { errorMessage, type ConnectionState, type Device } from '../types.ts';
import { MacTooltipProvider } from '../ui/MacTooltip.tsx';
import { EraseDeviceDialog } from './DeviceRowDialogs.tsx';
import { NewSimulatorDialog } from './NewSimulatorDialog.tsx';

function backToFleet() {
  location.replace('/#macs');
}

export function FleetDeviceDialog({ target, pairingCode }: { target: ManagementTarget; pairingCode: string | null }) {
  const connection = useRef<Connection | null>(null);
  const [problem, setProblem] = useState('');
  const [ready, setReady] = useState(false);
  const [devices, setDevices] = useState<Device[] | null>(null);
  const [busy, setBusy] = useState<boolean | null>(null);
  const [submitted, setSubmitted] = useState<Device | null>(null);

  useEffect(() => {
    if (target.kind === 'invalid') return setProblem('Choose a device from Fleet.');
    if (!globalThis.isSecureContext) return setProblem(INSECURE_CONTEXT_MESSAGE);
    let closed = false;
    function stop() {
      closed = true;
      connection.current?.leave();
      connection.current = null;
    }
    function fail(message: string) {
      if (closed) return;
      stop();
      setProblem(message);
    }
    loadProtocol().then(protocol => {
      if (closed) return;
      const link = new Connection(protocol, new Credentials(protocol.generateIdentity));
      connection.current = link;
      link.on('state', ({ name, message }: ConnectionState) => {
        if (name === 'waiting' || name === 'failed' || name === 'needsPairing' || name === 'signedOut' || name === 'unavailable') fail(message || 'Return to Fleet and try again.');
      });
      link.on('devices', ({ devices }: { devices: Device[] }) => setDevices(devices));
      link.on('deviceSessions', ({ sessions }: { sessions: DeviceSessionMessage[] }) => {
        if (target.kind === 'delete') setBusy(previous => previous || sessions.some(session => session.deviceId === target.id));
      });
      link.on('established', async () => {
        if (!link.config?.fleetHub || !link.config.fleetMember) return fail('Sign in to Fleet to manage devices.');
        try {
          const result = await link.request(requestId => ({ type: 'listTools', requestId }));
          const tools = new Set(result?.type === 'tools' ? result.tools.map(tool => tool.name) : []);
          const allowed = target.kind === 'create' ? tools.has('create_simulator') && tools.has('list_simulator_models')
            : tools.has('delete_free_simulator');
          if (!allowed) return fail('This Mac does not allow device management for your account.');
          setReady(true);
        } catch (error) { fail(errorMessage(error)); }
      });
      link.start(pairingCode);
    }).catch(error => fail(errorMessage(error)));
    window.addEventListener('pagehide', stop);
    return () => {
      window.removeEventListener('pagehide', stop);
      stop();
    };
  }, [target, pairingCode]);

  const callHostTool = useCallback(async (tool: string, args: Record<string, unknown>) => {
    const link = connection.current;
    if (!link?.isConnected) throw new Error('The Mac disconnected.');
    return link.request(requestId => callToolMessage(requestId, '', tool, args));
  }, []);
  const device = target.kind === 'delete' && devices ? eraseCandidate(devices, { kind: 'delete', id: target.id }) : null;
  const deleting = target.kind === 'delete';
  const unavailable = deleting && devices && (!device || !['booted', 'shutdown'].includes(device.state));
  const message = problem || (busy ? 'This device is in use. End the session before deleting it.'
    : unavailable ? 'The device is no longer available.' : 'Connecting to the Mac…');
  const show = ready && !problem && (!deleting || (busy === false && device && !unavailable) || submitted);
  return <MacTooltipProvider>
    <main className="flex h-full flex-col items-center justify-center gap-3 p-5 text-center text-sm text-primary">
      {!show && <p role="status">{message}</p>}
      <a className="text-accent" href="/#macs">Back to Devices</a>
    </main>
    {show && <NewSimulatorDialog open={!deleting} onClose={backToFleet} onCreated={backToFleet} callHostTool={callHostTool} />}
    {show && deleting && <EraseDeviceDialog device={submitted ?? device} kind="delete" onClose={backToFleet} onErased={backToFleet}
      callDeviceTool={async id => {
        const link = connection.current;
        if (!link?.isConnected || busy !== false || !device || id !== target.id || submitted) throw new Error('Device unavailable.');
        setSubmitted(device);
        try { return await link.request(requestId => callToolMessage(requestId, id, 'delete_free_simulator', {})); }
        finally { setSubmitted(null); }
      }} />}
  </MacTooltipProvider>;
}
