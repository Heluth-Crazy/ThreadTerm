import type { RemoteSession } from '../api/contracts.ts';
import type { PairingOfferInput } from '../api/pairing.ts';
import { RemoteError, type RemoteClient } from '../api/remoteClient.ts';
import { demoSessions } from './demo.ts';
import {
  loadConnection,
  saveConnection,
  type CredentialAdapter,
  type StoredConnection,
} from './credentials.ts';

export type ConnectionStatus = 'unpaired' | 'pairing' | 'connecting' | 'connected' | 'offline' | 'tokenExpired';
export type AppMode = 'live' | 'demo';

export interface MobileState {
  status: ConnectionStatus;
  mode: AppMode;
  hydrated: boolean;
  connection: StoredConnection | null;
  sessions: RemoteSession[];
  lastSyncedAt: string | null;
  error: string | null;
}

const initialState: MobileState = {
  status: 'unpaired',
  mode: 'live',
  hydrated: false,
  connection: null,
  sessions: [],
  lastSyncedAt: null,
  error: null,
};

export class MobileStore {
  private state: MobileState = initialState;
  private liveSnapshot: MobileState | null = null;
  private generation = 0;
  private readonly listeners = new Set<() => void>();
  private readonly client: RemoteClient;
  private readonly credentials: CredentialAdapter;
  private readonly now: () => number;

  constructor(client: RemoteClient, credentials: CredentialAdapter, now: () => number = Date.now) {
    this.client = client;
    this.credentials = credentials;
    this.now = now;
  }

  get snapshot() { return this.state; }

  subscribe = (listener: () => void) => {
    this.listeners.add(listener);
    return () => { this.listeners.delete(listener); };
  };

  getSnapshot = () => this.state;

  private update(patch: Partial<MobileState>) {
    this.state = { ...this.state, ...patch };
    this.listeners.forEach((listener) => listener());
  }

  async restore() {
    try {
      const connection = await loadConnection(this.credentials);
      if (!connection) {
        this.update({ ...initialState, hydrated: true });
        return;
      }
      this.update({ ...initialState, hydrated: true, connection, status: 'connecting' });
      await this.refresh();
    } catch {
      this.update({ ...initialState, hydrated: true, status: 'offline', error: 'Secure storage is unavailable. Pair again on a supported development build.' });
    }
  }

  async pair(offer: PairingOfferInput, deviceName: string) {
    const generation = ++this.generation;
    this.update({ status: 'pairing', mode: 'live', error: null });
    try {
      const identity = await this.client.pair(offer, deviceName);
      if (generation !== this.generation) return;
      const connection: StoredConnection = {
        ...identity,
        serverUrl: offer.serverUrl,
        pairingId: offer.pairingId,
        tlsFingerprint: offer.tlsFingerprint,
      };
      await saveConnection(this.credentials, connection);
      if (generation !== this.generation) return;
      this.update({ connection, sessions: [], status: 'connecting', error: null });
      await this.refresh();
    } catch (error) {
      if (generation !== this.generation) return;
      this.update({
        status: this.state.connection ? 'offline' : 'unpaired',
        error: error instanceof Error ? error.message : 'Pairing failed.',
      });
      throw error;
    }
  }

  async refresh() {
    if (this.state.mode === 'demo') {
      this.update({ sessions: demoSessions, status: 'connected', error: null, lastSyncedAt: new Date(this.now()).toISOString() });
      return;
    }
    const connection = this.state.connection;
    if (!connection) {
      this.update({ status: 'unpaired', error: null });
      return;
    }
    const generation = ++this.generation;
    if (Date.parse(connection.device.expiresAt) <= this.now()) {
      this.update({ status: 'tokenExpired', error: 'This device token expired. Pair with the computer again.' });
      return;
    }
    this.update({ status: 'connecting', error: null });
    try {
      const sessions = await this.client.listSessions(connection);
      if (generation !== this.generation) return;
      this.update({ sessions, status: 'connected', lastSyncedAt: new Date(this.now()).toISOString(), error: null });
    } catch (error) {
      if (generation !== this.generation) return;
      const expired = error instanceof RemoteError && error.status === 401;
      this.update({
        status: expired ? 'tokenExpired' : 'offline',
        error: expired ? 'The computer no longer accepts this device. Pair again.' :
          error instanceof Error ? error.message : 'The computer is offline.',
      });
    }
  }

  enterDemo() {
    if (this.state.mode === 'demo') return;
    ++this.generation;
    this.liveSnapshot = this.state;
    this.update({
      mode: 'demo', status: 'connected', connection: null, sessions: demoSessions,
      lastSyncedAt: new Date(this.now()).toISOString(), error: null,
    });
  }

  exitDemo() {
    if (this.state.mode !== 'demo') return;
    ++this.generation;
    this.state = this.liveSnapshot ?? initialState;
    this.liveSnapshot = null;
    this.listeners.forEach((listener) => listener());
  }

  async forgetComputer() {
    ++this.generation;
    await this.credentials.clear();
    this.liveSnapshot = null;
    this.update({ ...initialState, hydrated: true });
  }

  clearError() { this.update({ error: null }); }
}
