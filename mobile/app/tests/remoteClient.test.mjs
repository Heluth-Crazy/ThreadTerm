import assert from 'node:assert/strict';
import test from 'node:test';
import { RemoteClient, RemoteError } from '../src/api/remoteClient.ts';

const offer = {
  serverUrl: 'https://100.101.12.34:51822',
  pairingId: '123e4567-e89b-42d3-a456-426614174000',
  code: '0123456789ABCDEF0123456789ABCDEF',
  tlsFingerprint: 'AB'.repeat(32),
};
const token = 'secret_token_' + 'A'.repeat(40);
const device = {
  id: 'device-1', name: 'iPhone', permission: 'readonly',
  createdAt: '2026-01-01T00:00:00Z', expiresAt: '2026-01-02T00:00:00Z',
};
const session = {
  id: 'session-1', title: 'Tests', provider: 'codex', status: 'running',
  createdAt: '2026-01-01T00:00:00Z', updatedAt: '2026-01-01T00:01:00Z', projectId: 'project-1',
};
const connection = { ...offer, token, device };
delete connection.code;

test('pair uses pinned HTTPS and validates the pairing result', async () => {
  let captured;
  const client = new RemoteClient(async (request) => {
    captured = request;
    return { status: 200, body: JSON.stringify({ token, device }) };
  });
  const result = await client.pair(offer, 'My iPhone');
  assert.equal(result.device.permission, 'readonly');
  assert.equal(captured.url, `${offer.serverUrl}/v1/pair`);
  assert.equal(captured.tlsFingerprint, offer.tlsFingerprint);
  assert.equal(captured.headers.Authorization, undefined);
  assert.deepEqual(JSON.parse(captured.body), { pairingId: offer.pairingId, code: offer.code, deviceName: 'My iPhone' });
});

test('remote.sessions uses Bearer only in the header and parses confirmed metadata', async () => {
  let captured;
  const client = new RemoteClient(async (request) => {
    captured = request;
    return { status: 200, body: JSON.stringify({ result: [session] }) };
  });
  assert.deepEqual(await client.listSessions(connection), [session]);
  assert.equal(captured.headers.Authorization, `Bearer ${token}`);
  assert.equal(captured.url.includes(token), false);
  assert.equal(captured.body.includes(token), false);
  assert.deepEqual(JSON.parse(captured.body), { method: 'remote.sessions', params: {} });
});

test('server and transport errors never disclose the bearer token', async () => {
  const serverClient = new RemoteClient(async () => ({
    status: 401,
    body: JSON.stringify({ error: { code: 'unauthorized', message: `Bad token ${token}` } }),
  }));
  await assert.rejects(serverClient.listSessions(connection), (error) => {
    assert.ok(error instanceof RemoteError);
    assert.equal(error.status, 401);
    assert.equal(error.message.includes(token), false);
    assert.equal(error.message.includes('[redacted]'), true);
    return true;
  });
  const transportClient = new RemoteClient(async () => { throw new Error(`failed ${token}`); });
  await assert.rejects(transportClient.listSessions(connection), /failed \[redacted\]/);
});

test('pairing errors redact the one-time code', async () => {
  const client = new RemoteClient(async () => ({
    status: 401,
    body: JSON.stringify({ error: { code: 'invalid_pairing', message: `Rejected ${offer.code}` } }),
  }));
  await assert.rejects(client.pair(offer, 'iPhone'), (error) => {
    assert.equal(error.message.includes(offer.code), false);
    return true;
  });
});

test('malformed envelopes and sessions fail closed', async () => {
  const missingResult = new RemoteClient(async () => ({ status: 200, body: '{}' }));
  await assert.rejects(missingResult.listSessions(connection), /RPC envelope/);
  const badSession = new RemoteClient(async () => ({ status: 200, body: JSON.stringify({ result: [{ ...session, status: 'unknown' }] }) }));
  await assert.rejects(badSession.listSessions(connection), /session.status/);
  const badJson = new RemoteClient(async () => ({ status: 200, body: 'not-json' }));
  await assert.rejects(badJson.listSessions(connection), /unreadable response/);
});
