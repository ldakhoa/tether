// What the Devices page says when it has no device to list, and what to do next. Three different
// reasons, three different sentences: no Mac was ever added, every Mac is offline, or the
// connected Macs report no device. An administrator is told the step; everyone else, whom to ask.

export const ADD_MAC_COMMAND = 'tether hub host add "Studio Mac"';

export interface EmptyDevicesState {
  kind: 'no-macs' | 'offline' | 'no-devices';
  title: string;
  text: string;
  /** The command an administrator runs on the hub, shown with a button that copies it. */
  command?: string;
  /** What to do next on the Mac itself, below the command. */
  note?: string;
}

/** What to say about an empty device list, or null when devices are listed or filtered out. */
export function emptyDevicesState(hosts: { connected: boolean }[], admin: boolean): EmptyDevicesState {
  const connected = hosts.filter(host => host.connected).length;
  if (!hosts.length) {
    return admin ? {
      kind: 'no-macs', title: 'Add your first Mac',
      text: 'Devices appear here when a Mac joins this fleet. On the computer that runs the hub, add the Mac:',
      command: ADD_MAC_COMMAND,
      note: 'The command prints the Mac’s token once. On that Mac, open Tether ▸ Settings ▸ Remote, turn on Allow Remote Control, choose Join Fleet… and enter this hub’s address and the token.',
    } : {
      kind: 'no-macs', title: 'No Macs yet',
      text: 'No Mac has been added to this fleet, so there are no devices to show. Ask an administrator to add one.',
    };
  }
  if (!connected) {
    const which = hosts.length === 1 ? 'The Mac in this fleet is not' : `None of the ${hosts.length} Macs in this fleet is`;
    return {
      kind: 'offline', title: hosts.length === 1 ? 'The Mac is offline' : 'Every Mac is offline',
      text: `${which} connected to the hub right now, so ${hosts.length === 1 ? 'its' : 'their'} devices cannot be listed. They appear as soon as a Mac reconnects.`,
      note: admin ? 'If it stays offline, check that Tether is running on the Mac, that it is online and that Allow Fleet Access is on.'
        : 'If it stays offline, ask an administrator.',
    };
  }
  return {
    kind: 'no-devices', title: 'Connected Macs list no devices',
    text: `${connected === 1 ? 'The connected Mac reports' : 'The connected Macs report'} no simulators, emulators or devices.`,
    note: admin ? 'Check that Xcode simulators or an Android SDK with system images are installed on the Mac, then use Rescan on its card below.'
      : 'Ask an administrator to check the Mac.',
  };
}
