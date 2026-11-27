// Only the synchronous Node primitives consumed by the shared desktop executor.
import { sha256 } from '@noble/hashes/sha2.js';
import { bytesToHex } from '@noble/hashes/utils.js';
const encoder = new TextEncoder();
export const Buffer = {byteLength: text => encoder.encode(text).byteLength};
export const performance = globalThis.performance;
export const randomUUID = () => crypto.randomUUID();
export function createHash(algorithm) {
  if (algorithm !== 'sha256') throw Error('Unsupported digest');
  return {update: text => ({digest: () => bytesToHex(sha256(encoder.encode(text)))})};
}
