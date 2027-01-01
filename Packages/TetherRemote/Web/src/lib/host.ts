// The computer whose Tether serves this page. It is a Mac unless the host says otherwise.
import type { RemoteTool } from '../types.ts';

/** Not a tool: a host on Linux adds it to the ones it offers. */
export const LINUX_HOST = 'linux_host';

let onLinux = false;

/** Whether the host that offers `tools` runs on Linux. */
export function offeredByLinux(tools: readonly Pick<RemoteTool, 'name'>[] | undefined): boolean {
  return (tools ?? []).some((tool) => tool.name === LINUX_HOST);
}

/** Keeps what the connected host is, for the sentences that name it. */
export function rememberHost(tools: readonly Pick<RemoteTool, 'name'>[]): void {
  onLinux = offeredByLinux(tools);
}

/** Whether the connected host runs on Linux. */
export function isLinuxHost(): boolean {
  return onLinux;
}

/** What to call the host in a sentence: "Made on the Mac". */
export function hostComputer(): string {
  return onLinux ? 'computer' : 'Mac';
}
