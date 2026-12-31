import { loadConfig as localConfig } from '../demo/transport.ts';

export * from '../demo/transport.ts';
export const hostName = 'Tether Preview';

export async function loadConfig() {
  return { ...await localConfig(), hostName };
}
