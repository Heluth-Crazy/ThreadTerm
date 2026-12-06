import assert from 'node:assert/strict';
import test from 'node:test';
import { MobileStore } from '../src/state/mobileStore.ts';
import { MemoryCredentials, loadConnection } from '../src/state/credentials.ts';
import { RemoteError } from '../src/api/remoteClient.ts';
import { resolvedAppearance } from '../src/state/appearance.ts';

const offer = {
  serverUrl: 'https://100.101.12.34:51822',
  pairingId: '123e4567-e89b-42d3-a456-426614174000',
  code: '0123456789ABCDEF0123456789ABCDEF',
  tlsFingerprint: 'AB'.repeat(32),
};
const identity = {
  token: 'A'.repeat(43),
  device: {
    id: 'device-1', name: 'iPhone', permission: 'readonly',
    createdAt: '2026-01-01T00:00:00Z', expiresAt: '2026-01-02T00:00:00Z',
  },
};
const sessions = [{
  id: 'session-1', title: 'Real tests', provider: 'codex', status: 'running',
  createdAt: '2026-01-01T00:00:00Z', updatedAt: '2026-01-01T00:01:00Z',
}];
const now = Date.parse('2026-01-01T12:00:00Z');

function fixture(overrides = {}) {
  const credentials = new MemoryCredentials();
  const client = {
    pair: async () => identity,
    listSessions: async () => sessions,
    ...overrides,
  };
  const store = new MobileStore(client, credentials, () => now);
  return { store, credentials, client };
}

test('pair persists only durable connection data and loads real sessions', async () => {
  const { store, credentials } = fixture();
  await store.pair(offer, 'iPhone');
  assert.equal(store.snapshot.status, 'connected');
  assert.deepEqual(store.snapshot.sessions, sessions);
  assert.equal(credentials.value.includes(offer.code), false);
  assert.equal(credentials.value.includes(identity.token), true);
  const restored = await loadConnection(credentials);
  assert.equal(restored.serverUrl, offer.serverUrl);
  assert.equal(restored.code, undefined);
});

test('restore hydrates saved credentials before returning to real sessions', async () => {
  const credentials = new MemoryCredentials();
  credentials.value = JSON.stringify({
    ...identity,
    serverUrl: offer.serverUrl,
    pairingId: offer.pairingId,
    tlsFingerprint: offer.tlsFingerprint,
  });
  const store = new MobileStore({ listSessions: async () => sessions }, credentials, () => now);
  assert.equal(store.snapshot.hydrated, false);
  await store.restore();
  assert.equal(store.snapshot.hydrated, true);
  assert.equal(store.snapshot.status, 'connected');
  assert.deepEqual(store.snapshot.sessions, sessions);
});

test('restore rejects insecure persisted records', async () => {
  const credentials = new MemoryCredentials();
  credentials.value = JSON.stringify({ ...identity, ...offer, serverUrl: 'http://unsafe' });
  const { store } = fixture();
  const restoring = new MobileStore({ listSessions: async () => sessions }, credentials, () => now);
  await restoring.restore();
  assert.equal(restoring.snapshot.status, 'unpaired');
  assert.equal(credentials.value, null);
  assert.equal(store.snapshot.status, 'unpaired');
});

test('offline refresh preserves the last confirmed sessions', async () => {
  let fail = false;
  const { store } = fixture({ listSessions: async () => {
    if (fail) throw new RemoteError('connection_failed', 'offline');
    return sessions;
  } });
  await store.pair(offer, 'iPhone');
  fail = true;
  await store.refresh();
  assert.equal(store.snapshot.status, 'offline');
  assert.deepEqual(store.snapshot.sessions, sessions);
});

test('401 and local expiry both require pairing again', async () => {
  const { store } = fixture({ listSessions: async () => { throw new RemoteError('unauthorized', 'no', 401); } });
  await store.pair(offer, 'iPhone');
  assert.equal(store.snapshot.status, 'tokenExpired');
  const expired = fixture();
  await expired.store.pair(offer, 'iPhone');
  const expiredCredentials = expired.credentials;
  const record = JSON.parse(expiredCredentials.value);
  record.device.expiresAt = '2025-01-01T00:00:00Z';
  expiredCredentials.value = JSON.stringify(record);
  await expired.store.restore();
  assert.equal(expired.store.snapshot.status, 'tokenExpired');
});

test('Demo never replaces live credentials or confirmed live sessions', async () => {
  const { store, credentials } = fixture();
  await store.pair(offer, 'iPhone');
  const liveToken = credentials.value;
  store.enterDemo();
  assert.equal(store.snapshot.mode, 'demo');
  assert.equal(store.snapshot.connection, null);
  assert.equal(store.snapshot.sessions[0].id, 'demo-session-1');
  assert.equal(credentials.value, liveToken);
  store.exitDemo();
  assert.equal(store.snapshot.mode, 'live');
  assert.equal(store.snapshot.connection.device.id, 'device-1');
  assert.deepEqual(store.snapshot.sessions, sessions);
});

test('forget clears Keychain data and live state', async () => {
  const { store, credentials } = fixture();
  await store.pair(offer, 'iPhone');
  await store.forgetComputer();
  assert.equal(credentials.value, null);
  assert.equal(store.snapshot.status, 'unpaired');
  assert.equal(store.snapshot.sessions.length, 0);
});

test('appearance follows system unless explicitly overridden', () => {
  assert.equal(resolvedAppearance('system', 'dark'), 'dark');
  assert.equal(resolvedAppearance('system', null), 'light');
  assert.equal(resolvedAppearance('light', 'dark'), 'light');
  assert.equal(resolvedAppearance('dark', 'light'), 'dark');
});
