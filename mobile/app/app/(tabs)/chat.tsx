import { Ionicons } from '@expo/vector-icons';
import { ActivityIndicator, StyleSheet, Text, View } from 'react-native';
import { Button, Card, EmptyState, Screen, StatusPill, statusColor } from '../../src/components/ui.tsx';
import { relativeTime, sessionStatusLabel } from '../../src/format.ts';
import { useApp } from '../../src/state/AppContext.tsx';
import { useTheme } from '../../src/theme/ThemeContext.tsx';

const providerNames: Record<string, string> = {
  claude: 'Claude', codex: 'Codex', gemini: 'Gemini', kimi: 'Kimi', opencode: 'OpenCode', shell: 'Shell', grok: 'Grok', custom: 'Custom', pi: 'Pi',
};

export default function ChatScreen() {
  const { state, store } = useApp();
  const { colors } = useTheme();
  return (
    <Screen title="Chat" subtitle={`${state.sessions.length} terminal sessions · read-only`}>
      <Button
        title={state.status === 'connecting' ? 'Refreshing…' : 'Refresh sessions'}
        icon="refresh"
        tone="secondary"
        disabled={state.status === 'connecting' || state.status === 'unpaired' || state.status === 'tokenExpired'}
        onPress={() => void store.refresh()}
        style={styles.refresh}
      />
      {state.status === 'connecting' && state.sessions.length === 0 ? <ActivityIndicator color={colors.primary} style={styles.loading} /> : null}
      {state.sessions.length === 0 && state.status !== 'connecting' ? (
        <EmptyState icon="chatbubbles-outline" title="No terminal sessions" detail={state.mode === 'demo' ? 'The demo session list is empty.' : 'Start a terminal in ThreadTerm on the paired computer, then refresh.'} />
      ) : null}
      {state.sessions.map((session) => (
        <Card key={session.id} style={styles.sessionCard}>
          <View style={[styles.avatar, { backgroundColor: colors.raised }]}>
            <Ionicons name="terminal-outline" size={23} color={colors.primary} />
          </View>
          <View style={styles.sessionBody}>
            <View style={styles.titleRow}>
              <Text numberOfLines={1} style={[styles.title, { color: colors.text }]}>{session.title}</Text>
              <Text style={[styles.time, { color: colors.muted }]}>{relativeTime(session.updatedAt)}</Text>
            </View>
            <Text style={[styles.provider, { color: colors.muted }]}>{providerNames[session.provider] ?? session.provider}</Text>
            <StatusPill label={sessionStatusLabel(session.status)} color={statusColor(session.status, colors)} />
          </View>
        </Card>
      ))}
      {state.lastSyncedAt ? <Text style={[styles.synced, { color: colors.muted }]}>Last confirmed {relativeTime(state.lastSyncedAt)}</Text> : null}
    </Screen>
  );
}

const styles = StyleSheet.create({
  refresh: { marginBottom: 16 },
  loading: { marginTop: 48 },
  sessionCard: { flexDirection: 'row', gap: 12 },
  avatar: { width: 48, height: 48, borderRadius: 12, alignItems: 'center', justifyContent: 'center' },
  sessionBody: { flex: 1, gap: 5 },
  titleRow: { flexDirection: 'row', alignItems: 'center', gap: 8 },
  title: { flex: 1, fontSize: 17, fontWeight: '600' },
  time: { fontSize: 12 },
  provider: { fontSize: 14 },
  synced: { textAlign: 'center', fontSize: 13, marginTop: 8 },
});
