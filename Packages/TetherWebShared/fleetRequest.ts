export class FleetRequestError extends Error {
  readonly status: number;

  constructor(status: number, reason: string) {
    super(reason);
    this.status = status;
  }
}

export async function fleetRequest(path: string, signal: AbortSignal, body?: FormData): Promise<Response> {
  signal.throwIfAborted();
  const response = await fetch(`/api/v1/${path}`, {
    method: body ? 'POST' : 'GET', body, signal, credentials: 'same-origin', mode: 'same-origin',
    redirect: 'error', referrerPolicy: 'origin', cache: 'no-store',
  });
  if (!response.ok) {
    const reason = await response.json().then((value) => value?.error, () => null);
    throw new FleetRequestError(response.status,
      typeof reason === 'string' && reason ? reason : `The fleet returned HTTP ${response.status}.`);
  }
  return response;
}
