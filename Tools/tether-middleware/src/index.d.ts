import type { Buffer } from 'node:buffer';
import type { IncomingMessage, ServerResponse } from 'node:http';
import type { Duplex } from 'node:stream';

export interface TetherMiddlewareOptions {
  /** A URL pathname. Defaults to '/.tether'. */
  basePath?: string;
  /** The running Tether browser server's HTTP(S) origin. Defaults to 'http://127.0.0.1:48632'. */
  target?: string;
  /** The loopback origin of a server that supports Metro's /reload endpoint. */
  metroUrl?: string;
}

export interface TetherMiddleware {
  (req: IncomingMessage, res: ServerResponse, next: () => void): void;
  /** Returns true if this middleware took ownership of the upgrade socket. */
  handleUpgrade(req: IncomingMessage, socket: Duplex, head: Buffer): boolean;
}

export function tetherMiddleware(options?: TetherMiddlewareOptions): TetherMiddleware;
