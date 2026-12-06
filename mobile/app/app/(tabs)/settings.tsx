import { Ionicons } from '@expo/vector-icons';
import { router } from 'expo-router';
import type { ReactNode } from 'react';
import { Alert, StyleSheet, Text, View } from 'react-native';
import { Button, Card, Screen, SectionLabel, StatusPill } from '../../src/components/ui.tsx';
import { groupedFingerprint } from '../../src/api/pairing.ts';
import { tokenRemaining } from '../../src/format.ts';
import { useApp } from '../../src/state/AppContext.tsx';
import { useTheme } from '../../src/theme/ThemeContext.tsx';
import type { AppearancePreference } from '../../src/state/appearance.ts';

function SettingRow({ title, detail, children }: { title: string; detail?: string; children?: ReactNode }) {
  const { colors } = useTheme();
  return (
    <View style={[styles.row, { borderBottomColor: colors.separator }]}>
      <View style={styles.rowText}>
        <Text style={[styles.rowTitle, { color: colors.text }]}>{title}</Text>
        {detail ? <Text style={[styles.rowDetail, { color: colors.muted }]}>{detail}</Text> : null}
      </View>
      {children}
    </View>
  );
}

export default function SettingsScreen() {
  const { state, store } = useApp();
  const { colors, preference, setPreference } = useTheme();
  const connection = state.connection;
  const statusLabel = state.status === 'connected' ? 'Connected' : state.status === 'connecting' ? 'Connecting' : state.status === 'tokenExpired' ? 'Token expired' : state.status === 'offline' ? 'Offline' : 'Not paired';
  const statusColor = state.status === 'connected' ? colors.running : state.status === 'offline' || state.status === 'tokenExpired' ? colors.failed : colors.needs;

  const forget = () => Alert.alert('Forget this computer?', 'This deletes the local Keychain token. It does not revoke the device on the desktop.', [
    { text: 'Cancel', style: 'cancel' },
    { text: 'Forget', style: 'destructive', onPress: () => { void store.forgetComputer().then(() => router.replace('/onboarding')); } },
  ]);

  return (
    <Screen title="Settings" subtitle="Tailscale private network · pairing & permissions">
      <SectionLabel>Connection</SectionLabel>
      <Card style={styles.card}>
        {state.mode === 'demo' ? (
          <SettingRow title="Demo computer" detail="No network connection or real credentials"><StatusPill label="Demo" color={colors.primary} /></SettingRow>
        ) : connection ? (
          <>
            <SettingRow title={connection.device.name} detail={connection.serverUrl}><StatusPill label={statusLabel} color={statusColor} /></SettingRow>
            <SettingRow title="Certificate fingerprint" detail="Pinned at pairing"><Text style={[styles.value, { color: colors.muted }]}>{groupedFingerprint(connection.tlsFingerprint).slice(0, 14)}…</Text></SettingRow>
            <SettingRow title="Token lifetime" detail="Re-pair before it expires"><Text style={[styles.value, { color: colors.text }]}>{tokenRemaining(connection.device.expiresAt)}</Text></SettingRow>
            <SettingRow title="Permission" detail="Assigned by the desktop pairing offer"><Text style={[styles.value, { color: colors.text }]}>{connection.device.permission === 'readonly' ? 'Read-only' : 'Full Control'}</Text></SettingRow>
          </>
        ) : <SettingRow title="No paired computer" detail="Pair to see real terminal sessions" />}
        <View style={styles.rowActions}>
          <Button title={connection ? 'Re-pair' : 'Pair computer'} tone="text" onPress={() => router.push('/onboarding')} />
          {connection ? <Button title="Forget" tone="destructive" onPress={forget} /> : null}
        </View>
      </Card>

      <SectionLabel>Appearance</SectionLabel>
      <Card style={styles.card}>
        <View style={styles.appearanceRow}>
          {(['system', 'light', 'dark'] as AppearancePreference[]).map((option) => (
            <Button key={option} title={option[0]?.toUpperCase() + option.slice(1)} tone={preference === option ? 'primary' : 'secondary'} style={styles.appearanceButton} onPress={() => setPreference(option)} />
          ))}
        </View>
      </Card>

      <SectionLabel>Demo</SectionLabel>
      <Card style={styles.card}>
        <View style={styles.demoHeading}>
          <Ionicons name="flask-outline" size={24} color={colors.primary} />
          <Text style={[styles.demoText, { color: colors.text }]}>Explore the supplied interaction design without contacting a computer.</Text>
        </View>
        <Button title={state.mode === 'demo' ? 'Exit demo' : 'Enter demo'} tone="secondary" onPress={() => state.mode === 'demo' ? store.exitDemo() : store.enterDemo()} />
      </Card>
      <Text style={[styles.footer, { color: colors.muted }]}>ThreadTerm Mobile · Phase 0{'\n'}Remote renew, revoke, Chat and project APIs are not available in this phase.</Text>
    </Screen>
  );
}

const styles = StyleSheet.create({
  card: { padding: 0, overflow: 'hidden' },
  row: { minHeight: 64, marginLeft: 16, paddingRight: 16, paddingVertical: 12, borderBottomWidth: StyleSheet.hairlineWidth, flexDirection: 'row', alignItems: 'center', gap: 12 },
  rowText: { flex: 1 },
  rowTitle: { fontSize: 16, lineHeight: 22, fontWeight: '500' },
  rowDetail: { fontSize: 13, lineHeight: 19, marginTop: 2 },
  value: { maxWidth: 120, fontSize: 13, textAlign: 'right' },
  rowActions: { minHeight: 52, flexDirection: 'row', justifyContent: 'center', alignItems: 'center' },
  appearanceRow: { flexDirection: 'row', gap: 8, padding: 12 },
  appearanceButton: { flex: 1, paddingHorizontal: 4 },
  demoHeading: { flexDirection: 'row', alignItems: 'center', gap: 12, padding: 16 },
  demoText: { flex: 1, fontSize: 15, lineHeight: 22 },
  footer: { fontSize: 13, lineHeight: 20, textAlign: 'center', marginTop: 24 },
});
