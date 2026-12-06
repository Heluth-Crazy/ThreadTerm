import { createContext, useContext, useEffect, useRef, useSyncExternalStore, type ReactNode } from 'react';
import { Platform } from 'react-native';
import { RemoteClient } from '../api/remoteClient.ts';
import { nativeSecureTransport } from '../api/nativeSecureNetwork.ts';
import { MemoryCredentials } from './credentials.ts';
import { KeychainCredentials } from './keychainCredentials.ts';
import { MobileStore, type MobileState } from './mobileStore.ts';

interface AppValue {
  store: MobileStore;
  state: MobileState;
}

const AppContext = createContext<AppValue | null>(null);

export function AppProvider({ children }: { children: ReactNode }) {
  const storeRef = useRef<MobileStore | null>(null);
  const restoredRef = useRef(false);
  if (!storeRef.current) {
    const credentials = Platform.OS === 'web' ? new MemoryCredentials() : new KeychainCredentials();
    storeRef.current = new MobileStore(new RemoteClient(nativeSecureTransport), credentials);
  }
  const store = storeRef.current;
  const state = useSyncExternalStore(store.subscribe, store.getSnapshot, store.getSnapshot);
  useEffect(() => {
    if (restoredRef.current) return;
    restoredRef.current = true;
    void store.restore();
  }, [store]);
  return <AppContext.Provider value={{ store, state }}>{children}</AppContext.Provider>;
}

export function useApp() {
  const value = useContext(AppContext);
  if (!value) throw new Error('useApp must be used inside AppProvider');
  return value;
}
