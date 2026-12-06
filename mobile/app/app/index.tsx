import { Redirect } from 'expo-router';
import { ActivityIndicator } from 'react-native';
import { useApp } from '../src/state/AppContext.tsx';
import { useTheme } from '../src/theme/ThemeContext.tsx';

export default function Index() {
  const { state } = useApp();
  const { colors } = useTheme();
  if (!state.hydrated) {
    return <ActivityIndicator accessibilityLabel="Restoring connection" color={colors.primary} style={{ flex: 1, backgroundColor: colors.bg }} />;
  }
  const paired = state.mode === 'demo' || state.connection !== null;
  return <Redirect href={paired ? '/(tabs)/needs-you' : '/onboarding'} />;
}
