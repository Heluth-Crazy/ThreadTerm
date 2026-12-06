import { createContext, useContext, useMemo, useState, type ReactNode } from 'react';
import { useColorScheme } from 'react-native';
import { resolvedAppearance, type AppearancePreference } from '../state/appearance.ts';
import { darkColors, lightColors, type ThemeColors } from './tokens.ts';

interface ThemeValue {
  colors: ThemeColors;
  dark: boolean;
  preference: AppearancePreference;
  setPreference: (preference: AppearancePreference) => void;
}

const ThemeContext = createContext<ThemeValue | null>(null);

export function ThemeProvider({ children }: { children: ReactNode }) {
  const system = useColorScheme();
  const [preference, setPreference] = useState<AppearancePreference>('system');
  const appearance = resolvedAppearance(preference, system);
  const value = useMemo<ThemeValue>(() => ({
    colors: appearance === 'dark' ? darkColors : lightColors,
    dark: appearance === 'dark', preference, setPreference,
  }), [appearance, preference]);
  return <ThemeContext.Provider value={value}>{children}</ThemeContext.Provider>;
}

export function useTheme() {
  const value = useContext(ThemeContext);
  if (!value) throw new Error('useTheme must be used inside ThemeProvider');
  return value;
}
