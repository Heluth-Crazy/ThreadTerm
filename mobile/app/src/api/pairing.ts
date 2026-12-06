import { isRecord } from './contracts.ts';

export interface PairingOfferInput {
  serverUrl: string;
  pairingId: string;
  code: string;
  tlsFingerprint: string;
}

const UUID = /^[0-9a-f]{8}-[0-9a-f]{4}-[1-8][0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}$/i;

export function normalizeFingerprint(value: string): string {
  const normalized = value.replace(/[\s:-]/g, '').toUpperCase();
  if (!/^[0-9A-F]{64}$/.test(normalized)) throw new Error('Enter the 64-character certificate fingerprint.');
  return normalized;
}

export function normalizePairingCode(value: string): string {
  const normalized = value.replace(/[\s-]/g, '').toUpperCase();
  if (!/^[0-9A-F]{32}$/.test(normalized)) throw new Error('Enter the complete 32-character pairing code.');
  return normalized;
}

export function normalizeServerUrl(value: string): string {
  let url: URL;
  try {
    url = new URL(value.trim());
  } catch {
    throw new Error('Enter a valid HTTPS server address.');
  }
  if (url.protocol !== 'https:') throw new Error('The server address must use HTTPS.');
  if (url.username || url.password || url.search || url.hash || !['', '/'].includes(url.pathname)) {
    throw new Error('The server address must contain only a host and optional port.');
  }
  if (!url.hostname) throw new Error('The server address must include a host.');
  return url.origin;
}

export function normalizePairingOffer(input: PairingOfferInput): PairingOfferInput {
  if (!UUID.test(input.pairingId.trim())) throw new Error('The pairing ID is invalid.');
  return {
    serverUrl: normalizeServerUrl(input.serverUrl),
    pairingId: input.pairingId.trim().toLowerCase(),
    code: normalizePairingCode(input.code),
    tlsFingerprint: normalizeFingerprint(input.tlsFingerprint),
  };
}

function decodeBase64Url(value: string): string {
  if (value.length > 16_384 || !/^[A-Za-z0-9_-]+$/.test(value) || value.length % 4 === 1) {
    throw new Error('The pairing QR code is invalid.');
  }
  const alphabet = 'ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/';
  const normalized = value.replace(/-/g, '+').replace(/_/g, '/');
  const bytes: number[] = [];
  let accumulator = 0;
  let bits = 0;
  for (const character of normalized) {
    const digit = alphabet.indexOf(character);
    if (digit < 0) throw new Error('The pairing QR code is invalid.');
    accumulator = (accumulator << 6) | digit;
    bits += 6;
    if (bits >= 8) {
      bits -= 8;
      bytes.push((accumulator >> bits) & 0xff);
    }
  }
  if (bits > 0 && (accumulator & ((1 << bits) - 1)) !== 0) {
    throw new Error('The pairing QR code is invalid.');
  }
  return new TextDecoder('utf-8', { fatal: true }).decode(new Uint8Array(bytes));
}

export function parsePairingDeepLink(value: string): PairingOfferInput {
  let url: URL;
  try {
    url = new URL(value);
  } catch {
    throw new Error('The pairing QR code is invalid.');
  }
  if (url.protocol !== 'threadterm:' || url.hostname !== 'pair' || url.pathname) {
    throw new Error('This is not a ThreadTerm pairing QR code.');
  }
  const data = url.searchParams.get('data');
  if (!data || url.searchParams.getAll('data').length !== 1
    || [...url.searchParams.keys()].some((key) => key !== 'data')) {
    throw new Error('The pairing QR code is missing its data.');
  }
  let payload: unknown;
  try {
    payload = JSON.parse(decodeBase64Url(data));
  } catch {
    throw new Error('The pairing QR code could not be read.');
  }
  if (!isRecord(payload) || payload.v !== 1) throw new Error('This pairing QR version is not supported.');
  if (typeof payload.serverUrl !== 'string' || typeof payload.pairingId !== 'string'
    || typeof payload.code !== 'string' || typeof payload.tlsFingerprint !== 'string') {
    throw new Error('The pairing QR code is incomplete.');
  }
  return normalizePairingOffer({
    serverUrl: payload.serverUrl,
    pairingId: payload.pairingId,
    code: payload.code,
    tlsFingerprint: payload.tlsFingerprint,
  });
}

export function groupedFingerprint(fingerprint: string): string {
  return normalizeFingerprint(fingerprint).match(/.{4}/g)?.join(' ') ?? fingerprint;
}
