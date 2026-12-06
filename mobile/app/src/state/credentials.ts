import { normalizeFingerprint, normalizeServerUrl, type PairingOfferInput } from '../api/pairing.ts';
import { isRecord, parsePairingResult, type PairingResult } from '../api/contracts.ts';

export type StoredConnection = PairingResult & Omit<PairingOfferInput, 'code'>;

export interface CredentialAdapter {
  read(): Promise<string | null>;
  write(value: string): Promise<void>;
  clear(): Promise<void>;
}

export class MemoryCredentials implements CredentialAdapter {
  value: string | null = null;
  async read() { return this.value; }
  async write(value: string) { this.value = value; }
  async clear() { this.value = null; }
}

export async function saveConnection(adapter: CredentialAdapter, connection: StoredConnection) {
  await adapter.write(JSON.stringify(connection));
}

export async function loadConnection(adapter: CredentialAdapter): Promise<StoredConnection | null> {
  const stored = await adapter.read();
  if (!stored) return null;
  try {
    const value: unknown = JSON.parse(stored);
    if (!isRecord(value)) throw new Error('Invalid stored connection');
    const identity = parsePairingResult(value);
    if (typeof value.serverUrl !== 'string' || typeof value.pairingId !== 'string'
      || typeof value.tlsFingerprint !== 'string') {
      throw new Error('Invalid stored connection');
    }
    return {
      ...identity,
      serverUrl: normalizeServerUrl(value.serverUrl),
      pairingId: value.pairingId,
      tlsFingerprint: normalizeFingerprint(value.tlsFingerprint),
    };
  } catch {
    await adapter.clear();
    return null;
  }
}
