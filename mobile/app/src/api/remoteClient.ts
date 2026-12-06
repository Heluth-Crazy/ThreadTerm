import type { PairingOfferInput } from './pairing.ts';
import {
  isRecord,
  parsePairingResult,
  parseRemoteSessions,
  type PairingResult,
  type RemoteSession,
  type SecureRequest,
  type SecureTransport,
} from './contracts.ts';

export class RemoteError extends Error {
  public readonly code: string;
  public readonly status?: number;

  constructor(code: string, message: string, status?: number) {
    super(message);
    this.name = 'RemoteError';
    this.code = code;
    this.status = status;
  }
}

function sanitize(message: string, secrets: string[]): string {
  let result = message.slice(0, 500);
  for (const secret of secrets) {
    if (secret) result = result.split(secret).join('[redacted]');
  }
  return result;
}

function errorBody(body: string): { code: string; message: string } {
  try {
    const value: unknown = JSON.parse(body);
    if (isRecord(value) && isRecord(value.error)) {
      return {
        code: typeof value.error.code === 'string' ? value.error.code : 'remote_error',
        message: typeof value.error.message === 'string' ? value.error.message : 'The computer rejected the request.',
      };
    }
  } catch {
    // A sanitized HTTP error below is safer than returning an unparsed upstream body.
  }
  return { code: 'remote_error', message: 'The computer could not complete the request.' };
}

function jsonBody(body: string): unknown {
  try {
    return JSON.parse(body);
  } catch {
    throw new RemoteError('invalid_response', 'The computer returned an unreadable response.');
  }
}

export class RemoteClient {
  private readonly transport: SecureTransport;

  constructor(transport: SecureTransport) {
    this.transport = transport;
  }

  async pair(offer: PairingOfferInput, deviceName: string, signal?: AbortSignal): Promise<PairingResult> {
    const trimmedName = deviceName.trim();
    if (!trimmedName || [...trimmedName].length > 80) throw new RemoteError('invalid_device_name', 'Enter a device name up to 80 characters.');
    const response = await this.send({
      requestId: `pair-${Date.now()}-${Math.random().toString(36).slice(2)}`,
      url: `${offer.serverUrl}/v1/pair`,
      method: 'POST',
      headers: { 'Content-Type': 'application/json' },
      body: JSON.stringify({ pairingId: offer.pairingId, code: offer.code, deviceName: trimmedName }),
      tlsFingerprint: offer.tlsFingerprint,
      timeoutMs: 15_000,
    }, signal, [offer.code]);
    if (response.status < 200 || response.status >= 300) {
      const failure = errorBody(response.body);
      throw new RemoteError(failure.code, sanitize(failure.message, [offer.code]), response.status);
    }
    return parsePairingResult(jsonBody(response.body));
  }

  async listSessions(connection: PairingResult & { serverUrl: string; tlsFingerprint: string }, signal?: AbortSignal): Promise<RemoteSession[]> {
    const response = await this.send({
      requestId: `rpc-${Date.now()}-${Math.random().toString(36).slice(2)}`,
      url: `${connection.serverUrl}/v1/rpc`,
      method: 'POST',
      headers: {
        'Content-Type': 'application/json',
        Authorization: `Bearer ${connection.token}`,
      },
      body: JSON.stringify({ method: 'remote.sessions', params: {} }),
      tlsFingerprint: connection.tlsFingerprint,
      timeoutMs: 15_000,
    }, signal, [connection.token]);
    if (response.status < 200 || response.status >= 300) {
      const failure = errorBody(response.body);
      throw new RemoteError(failure.code, sanitize(failure.message, [connection.token]), response.status);
    }
    const envelope = jsonBody(response.body);
    if (!isRecord(envelope) || !('result' in envelope)) {
      throw new RemoteError('invalid_response', 'The computer returned an invalid RPC envelope.');
    }
    return parseRemoteSessions(envelope.result);
  }

  private async send(request: SecureRequest, signal: AbortSignal | undefined, secrets: string[]) {
    if (new TextEncoder().encode(request.body).length > 128 * 1024) {
      throw new RemoteError('request_too_large', 'The request is too large to send.');
    }
    if (signal?.aborted) throw new RemoteError('cancelled', 'The request was cancelled.');
    try {
      return await this.transport(request, signal);
    } catch (error) {
      if (error instanceof RemoteError) throw error;
      const message = error instanceof Error ? error.message : 'The secure connection failed.';
      throw new RemoteError('connection_failed', sanitize(message, secrets));
    }
  }
}
