import { requireOptionalNativeModule } from 'expo-modules-core';
import type { SecureRequest, SecureResponse, SecureTransport } from './contracts.ts';
import { RemoteError } from './remoteClient.ts';

interface SecureNetworkModule {
  request(options: Omit<SecureRequest, 'requestId'> & { requestId: string }): Promise<SecureResponse>;
  cancel(requestId: string): void;
}

const nativeModule = requireOptionalNativeModule<SecureNetworkModule>('ThreadTermSecureNetwork');

export const nativeSecureTransport: SecureTransport = async (request, signal) => {
  if (!nativeModule) {
    throw new RemoteError(
      'secure_network_unavailable',
      'Secure networking requires the ThreadTerm development build. Expo Go cannot verify the computer certificate.',
    );
  }
  return new Promise<SecureResponse>((resolve, reject) => {
    const abort = () => {
      nativeModule.cancel(request.requestId);
      reject(new RemoteError('cancelled', 'The request was cancelled.'));
    };
    signal?.addEventListener('abort', abort, { once: true });
    nativeModule.request(request).then(resolve, (error: unknown) => {
      const code = error instanceof Error && 'code' in error && typeof error.code === 'string' ? error.code : 'connection_failed';
      const message = error instanceof Error ? error.message : 'The secure connection failed.';
      reject(new RemoteError(code, message));
    }).finally(() => signal?.removeEventListener('abort', abort));
  });
};
