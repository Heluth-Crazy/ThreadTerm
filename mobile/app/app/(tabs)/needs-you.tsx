import { useState } from 'react';
import { Alert, StyleSheet, Text, View } from 'react-native';
import { Button, Card, EmptyState, Screen, StatusPill } from '../../src/components/ui.tsx';
import { useApp } from '../../src/state/AppContext.tsx';
import { useTheme } from '../../src/theme/ThemeContext.tsx';

interface DemoApproval {
  id: string;
  title: string;
  project: string;
  command: string;
  risk: 'low' | 'high';
}

const initialDemoApprovals: DemoApproval[] = [
  { id: 'demo-approval-1', title: 'Run v3 database migration', project: 'ledger-svc › feat/migrate-v3', command: './migrate --apply --target v3', risk: 'high' },
  { id: 'demo-approval-2', title: 'Run pnpm test -- retry', project: 'pulse-api › feat/webhook-retry', command: 'pnpm test -- retry', risk: 'low' },
];

export default function NeedsYouScreen() {
  const { state } = useApp();
  const { colors } = useTheme();
  const [approvals, setApprovals] = useState(initialDemoApprovals);
  const [expanded, setExpanded] = useState<string | null>(null);

  if (state.mode !== 'demo') {
    return (
      <Screen title="Needs You" subtitle="Approvals, questions and alerts">
        <EmptyState
          icon="checkmark-circle-outline"
          title="Nothing to review yet"
          detail="Live approval and question cards arrive with the Phase 1 remote contracts. No demo records are mixed into this view."
        />
      </Screen>
    );
  }

  const decide = (approval: DemoApproval, decision: 'Approved' | 'Denied') => {
    const finish = () => setApprovals((items) => items.filter((item) => item.id !== approval.id));
    if (decision === 'Approved' && approval.risk === 'high') {
      Alert.alert('Approve high-risk action?', `${approval.command}\n\nThis demo does not contact a computer.`, [
        { text: 'Cancel', style: 'cancel' },
        { text: 'Approve demo action', style: 'destructive', onPress: finish },
      ]);
    } else finish();
  };

  return (
    <Screen title="Needs You" subtitle={`${approvals.length} demo items waiting`}>
      {approvals.length === 0 ? (
        <EmptyState icon="checkmark-circle-outline" title="All caught up" detail="The demo agents are still working." />
      ) : approvals.map((approval) => {
        const isExpanded = expanded === approval.id;
        return (
          <Card key={approval.id}>
            <Text style={[styles.title, { color: colors.text }]}>{approval.title}</Text>
            <Text style={[styles.meta, { color: colors.muted }]}>{approval.project}</Text>
            <View style={styles.riskRow}>
              <StatusPill label={approval.risk === 'high' ? 'High risk' : 'Low risk'} color={approval.risk === 'high' ? colors.failed : colors.running} />
              <Button title={isExpanded ? 'Hide command' : 'View full command'} tone="text" onPress={() => setExpanded(isExpanded ? null : approval.id)} />
            </View>
            {isExpanded || approval.risk === 'low' ? (
              <View style={[styles.command, { backgroundColor: colors.raised }]}>
                <Text style={[styles.commandText, { color: colors.text }]}>$ {approval.command}</Text>
              </View>
            ) : null}
            <View style={styles.actions}>
              <Button title="Deny" tone="secondary" style={styles.action} onPress={() => decide(approval, 'Denied')} />
              <Button title="Approve" disabled={approval.risk === 'high' && !isExpanded} style={styles.action} onPress={() => decide(approval, 'Approved')} />
            </View>
          </Card>
        );
      })}
    </Screen>
  );
}

const styles = StyleSheet.create({
  title: { fontSize: 17, lineHeight: 24, fontWeight: '600' },
  meta: { fontSize: 13, lineHeight: 20, marginTop: 4 },
  riskRow: { minHeight: 48, flexDirection: 'row', alignItems: 'center', justifyContent: 'space-between', marginTop: 8 },
  command: { borderRadius: 8, padding: 12, marginBottom: 12 },
  commandText: { fontFamily: 'monospace', fontSize: 13, lineHeight: 20 },
  actions: { flexDirection: 'row', gap: 12 },
  action: { flex: 1 },
});
