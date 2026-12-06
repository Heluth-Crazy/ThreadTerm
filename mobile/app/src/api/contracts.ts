import type { DevicePermission, PairedDevice, Session } from '@threadterm/protocol';

export type RemoteSession = Pick<
  Session,
  'id' | 'title' | 'provider' | 'status' | 'createdAt' | 'updatedAt' | 'projectId'
>;

export interface PairingResult {
  token: string;
  device: PairedDevice;
}

export interface SecureRequest {
  requestId: string;
  url: string;
  method: 'POST';
  headers: Record<string, string>;
  body: string;
  tlsFingerprint: string;
  timeoutMs: number;
}

export interface SecureResponse {
  status: number;
  body: string;
}

export type SecureTransport = (request: SecureRequest, signal?: AbortSignal) => Promise<SecureResponse>;

export function isRecord(value: unknown): value is Record<string, unknown> {
  return typeof value === 'object' && value !== null && !Array.isArray(value);
}

function requiredString(value: unknown, field: string): string {
  if (typeof value !== 'string' || value.length === 0) {
    throw new Error(`Invalid remote response: ${field}`);
  }
  return value;
}

function optionalString(value: unknown, field: string): string | undefined {
  if (value === undefined || value === null) return undefined;
  if (typeof value !== 'string') throw new Error(`Invalid remote response: ${field}`);
  return value;
}

function parseDevice(value: unknown): PairedDevice {
  if (!isRecord(value)) throw new Error('Invalid remote response: device');
  const permission = requiredString(value.permission, 'device.permission');
  if (permission !== 'readonly' && permission !== 'fullcontrol') {
    throw new Error('Invalid remote response: device.permission');
  }
  return {
    id: requiredString(value.id, 'device.id'),
    name: requiredString(value.name, 'device.name'),
    permission: permission as DevicePermission,
    createdAt: requiredString(value.createdAt, 'device.createdAt'),
    expiresAt: requiredString(value.expiresAt, 'device.expiresAt'),
    lastSeenAt: optionalString(value.lastSeenAt, 'device.lastSeenAt'),
    revokedAt: optionalString(value.revokedAt, 'device.revokedAt'),
  };
}

export function parsePairingResult(value: unknown): PairingResult {
  if (!isRecord(value)) throw new Error('Invalid pairing response');
  const token = requiredString(value.token, 'token');
  if (token.length < 32 || token.length > 256 || !/^[A-Za-z0-9_-]+$/.test(token)) {
    throw new Error('Invalid pairing response: token');
  }
  return { token, device: parseDevice(value.device) };
}

const sessionStatuses = new Set<Session['status']>([
  'starting', 'running', 'idle', 'waiting', 'exited', 'interrupted', 'error',
]);
const providers = new Set<Session['provider']>([
  'codex', 'claude', 'kimi', 'gemini', 'opencode', 'grok', 'pi', 'shell', 'custom',
]);

export function parseRemoteSessions(value: unknown): RemoteSession[] {
  if (!Array.isArray(value)) throw new Error('Invalid remote sessions response');
  return value.map((item) => {
    if (!isRecord(item)) throw new Error('Invalid remote session');
    const status = requiredString(item.status, 'session.status') as Session['status'];
    if (!sessionStatuses.has(status)) throw new Error('Invalid remote response: session.status');
    const provider = requiredString(item.provider, 'session.provider') as Session['provider'];
    if (!providers.has(provider)) throw new Error('Invalid remote response: session.provider');
    return {
      id: requiredString(item.id, 'session.id'),
      title: requiredString(item.title, 'session.title'),
      provider,
      status,
      createdAt: requiredString(item.createdAt, 'session.createdAt'),
      updatedAt: requiredString(item.updatedAt, 'session.updatedAt'),
      projectId: optionalString(item.projectId, 'session.projectId'),
    };
  });
}

export function parseStoredConnection(value: unknown): { token: string; device: PairedDevice } {
  return parsePairingResult(value);
}
