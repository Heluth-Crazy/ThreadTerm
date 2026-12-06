import * as SecureStore from 'expo-secure-store';
import type { CredentialAdapter } from './credentials.ts';

const STORAGE_KEY = 'threadterm.mobile.connection.v1';

export class KeychainCredentials implements CredentialAdapter {
  async read() {
    return SecureStore.getItemAsync(STORAGE_KEY, {
      keychainAccessible: SecureStore.AFTER_FIRST_UNLOCK_THIS_DEVICE_ONLY,
    });
  }

  async write(value: string) {
    await SecureStore.setItemAsync(STORAGE_KEY, value, {
      keychainAccessible: SecureStore.AFTER_FIRST_UNLOCK_THIS_DEVICE_ONLY,
    });
  }

  async clear() {
    await SecureStore.deleteItemAsync(STORAGE_KEY, {
      keychainAccessible: SecureStore.AFTER_FIRST_UNLOCK_THIS_DEVICE_ONLY,
    });
  }
}
