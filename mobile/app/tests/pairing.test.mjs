import assert from 'node:assert/strict';
import test from 'node:test';
import { normalizePairingOffer, parsePairingDeepLink } from '../src/api/pairing.ts';

const valid = {
  serverUrl: 'https://100.101.12.34:51822/',
  pairingId: '123e4567-e89b-42d3-a456-426614174000',
  code: '01234567-89AB-CDEF-0123-456789ABCDEF',
  tlsFingerprint: 'ab'.repeat(32),
};

function link(payload = { v: 1, ...valid }) {
  const encoded = Buffer.from(JSON.stringify(payload)).toString('base64url');
  return `threadterm://pair?data=${encoded}`;
}

test('parses and normalizes the runtime pairing QR contract', () => {
  assert.deepEqual(parsePairingDeepLink(link()), {
    serverUrl: 'https://100.101.12.34:51822',
    pairingId: valid.pairingId,
    code: valid.code.replaceAll('-', ''),
    tlsFingerprint: valid.tlsFingerprint.toUpperCase(),
  });
});

test('accepts Unicode JSON in a base64url QR without Node Buffer', () => {
  const parsed = parsePairingDeepLink(link());
  assert.equal(parsed.serverUrl, valid.serverUrl.slice(0, -1));
});

test('rejects insecure, credentialed and path-bearing server URLs', () => {
  for (const serverUrl of ['http://100.1.2.3:4', 'https://user:pass@100.1.2.3', 'https://100.1.2.3/rpc']) {
    assert.throws(() => normalizePairingOffer({ ...valid, serverUrl }), /HTTPS|host and optional port/);
  }
});

test('rejects malformed pairing IDs, codes and fingerprints', () => {
  assert.throws(() => normalizePairingOffer({ ...valid, pairingId: 'not-a-uuid' }), /pairing ID/);
  assert.throws(() => normalizePairingOffer({ ...valid, code: '123456' }), /32-character/);
  assert.throws(() => normalizePairingOffer({ ...valid, tlsFingerprint: 'xyz' }), /64-character/);
});

test('rejects wrong schemes, versions, extra parameters and invalid base64url', () => {
  assert.throws(() => parsePairingDeepLink(link().replace('threadterm:', 'https:')), /not a ThreadTerm/);
  assert.throws(() => parsePairingDeepLink(link({ v: 2, ...valid })), /version/);
  assert.throws(() => parsePairingDeepLink(`${link()}&token=secret`), /missing its data/);
  assert.throws(() => parsePairingDeepLink(`${link()}&data=AAAA`), /missing its data/);
  assert.throws(() => parsePairingDeepLink('threadterm://pair?data=a'), /could not be read|invalid/);
  assert.throws(() => parsePairingDeepLink('threadterm://pair?data=____'), /could not be read|incomplete/);
});
