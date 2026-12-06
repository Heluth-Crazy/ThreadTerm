import { StyleSheet, Text, View } from 'react-native';
import { Card, EmptyState, Screen, StatusPill } from '../../src/components/ui.tsx';
import { useApp } from '../../src/state/AppContext.tsx';
import { useTheme } from '../../src/theme/ThemeContext.tsx';

export default function ProjectsScreen() {
  const { state } = useApp();
  const { colors } = useTheme();
  if (state.mode !== 'demo') {
    return (
      <Screen title="Projects" subtitle="Project → worktree → session">
        <EmptyState
          icon="folder-open-outline"
          title="Projects arrive in Phase 1"
          detail="The current runtime intentionally redacts project paths from remote clients. This screen will use the future closed, redacted project API."
        />
      </Screen>
    );
  }
  return (
    <Screen title="Projects" subtitle="2 demo projects · 3 worktrees">
      <Card>
        <View style={styles.heading}>
          <Text style={[styles.title, { color: colors.text }]}>ThreadTerm</Text>
          <StatusPill label="2 running" color={colors.running} />
        </View>
        <Text style={[styles.meta, { color: colors.muted }]}>main › feat/mobile · updated just now</Text>
        <View style={[styles.progress, { backgroundColor: colors.raised }]}>
          <View style={[styles.progressRunning, { backgroundColor: colors.running }]} />
          <View style={[styles.progressNeeds, { backgroundColor: colors.needs }]} />
        </View>
      </Card>
      <Card>
        <View style={styles.heading}>
          <Text style={[styles.title, { color: colors.text }]}>Pulse API</Text>
          <StatusPill label="1 needs you" color={colors.needs} />
        </View>
        <Text style={[styles.meta, { color: colors.muted }]}>feat/webhook-retry · 2 demo sessions</Text>
      </Card>
    </Screen>
  );
}

const styles = StyleSheet.create({
  heading: { flexDirection: 'row', alignItems: 'center', justifyContent: 'space-between', gap: 12 },
  title: { flex: 1, fontSize: 20, fontWeight: '600' },
  meta: { fontSize: 14, lineHeight: 21, marginTop: 8 },
  progress: { height: 6, borderRadius: 3, overflow: 'hidden', flexDirection: 'row', marginTop: 16 },
  progressRunning: { flex: 3 },
  progressNeeds: { flex: 1 },
});
