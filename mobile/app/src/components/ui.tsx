import { Ionicons } from '@expo/vector-icons';
import type { ReactNode } from 'react';
import {
  ActivityIndicator, Pressable, ScrollView, StyleSheet, Text, View, type StyleProp, type ViewStyle,
} from 'react-native';
import { SafeAreaView } from 'react-native-safe-area-context';
import { useApp } from '../state/AppContext.tsx';
import { useTheme } from '../theme/ThemeContext.tsx';
import { radii, spacing, type ThemeColors } from '../theme/tokens.ts';

export function Button({ title, onPress, tone = 'primary', disabled = false, icon, style }: {
  title: string;
  onPress?: () => void;
  tone?: 'primary' | 'secondary' | 'destructive' | 'text';
  disabled?: boolean;
  icon?: keyof typeof Ionicons.glyphMap;
  style?: StyleProp<ViewStyle>;
}) {
  const { colors } = useTheme();
  const backgroundColor = tone === 'primary' ? colors.primary : tone === 'secondary' ? colors.raised : 'transparent';
  const textColor = tone === 'primary' ? '#fff' : tone === 'destructive' ? colors.failed : tone === 'text' ? colors.primary : colors.text;
  return (
    <Pressable
      accessibilityRole="button"
      accessibilityLabel={title}
      disabled={disabled}
      onPress={onPress}
      style={({ pressed }) => [styles.button, { backgroundColor, opacity: disabled ? 0.4 : pressed ? 0.72 : 1 }, style]}
    >
      {icon ? <Ionicons name={icon} size={19} color={textColor} /> : null}
      <Text style={[styles.buttonText, { color: textColor }]}>{title}</Text>
    </Pressable>
  );
}

export function Card({ children, style }: { children: ReactNode; style?: StyleProp<ViewStyle> }) {
  const { colors } = useTheme();
  return <View style={[styles.card, { backgroundColor: colors.surface, borderColor: colors.separator }, style]}>{children}</View>;
}

export function SectionLabel({ children }: { children: string }) {
  const { colors } = useTheme();
  return <Text style={[styles.sectionLabel, { color: colors.muted }]}>{children}</Text>;
}

export function ConnectionDot() {
  const { state } = useApp();
  const { colors } = useTheme();
  const color = state.status === 'connected' ? colors.running : state.status === 'offline' || state.status === 'tokenExpired' ? colors.failed : colors.needs;
  return (
    <View accessibilityLabel={`Connection: ${state.status}`} style={[styles.connectionDot, { backgroundColor: color }]}>
      {state.status === 'connecting' || state.status === 'pairing' ? <ActivityIndicator size="small" color="#fff" /> : null}
    </View>
  );
}

export function Screen({ title, subtitle, children, scroll = true }: {
  title: string;
  subtitle?: string;
  children: ReactNode;
  scroll?: boolean;
}) {
  const { colors } = useTheme();
  const { state } = useApp();
  const content = (
    <View style={styles.content}>
      <View style={styles.topRow}><ConnectionDot /><Text style={[styles.topCaption, { color: colors.muted }]}>{state.mode === 'demo' ? 'DEMO' : 'ThreadTerm'}</Text></View>
      <Text accessibilityRole="header" style={[styles.largeTitle, { color: colors.text }]}>{title}</Text>
      {subtitle ? <Text style={[styles.subtitle, { color: colors.muted }]}>{subtitle}</Text> : null}
      {state.mode === 'demo' ? <Banner text="Demo data only · no computer is contacted" tone="info" /> : null}
      {state.error && state.status !== 'unpaired' ? <Banner text={state.error} tone="error" /> : null}
      {children}
    </View>
  );
  return (
    <SafeAreaView edges={['top']} style={[styles.safe, { backgroundColor: colors.bg }]}>
      {scroll ? <ScrollView keyboardShouldPersistTaps="handled" contentContainerStyle={styles.scroll}>{content}</ScrollView> : content}
    </SafeAreaView>
  );
}

export function Banner({ text, tone = 'error' }: { text: string; tone?: 'error' | 'info' }) {
  const { colors } = useTheme();
  const color = tone === 'error' ? colors.failed : colors.primary;
  return (
    <View accessibilityRole="alert" style={[styles.banner, { backgroundColor: tone === 'error' ? colors.surface : colors.primaryTint }]}>
      <Ionicons name={tone === 'error' ? 'alert-circle-outline' : 'information-circle-outline'} size={20} color={color} />
      <Text style={[styles.bannerText, { color }]}>{text}</Text>
    </View>
  );
}

export function EmptyState({ icon, title, detail }: { icon: keyof typeof Ionicons.glyphMap; title: string; detail: string }) {
  const { colors } = useTheme();
  return (
    <View style={styles.empty}>
      <View style={[styles.emptyIcon, { backgroundColor: colors.raised }]}><Ionicons name={icon} size={30} color={colors.primary} /></View>
      <Text style={[styles.emptyTitle, { color: colors.text }]}>{title}</Text>
      <Text style={[styles.emptyDetail, { color: colors.muted }]}>{detail}</Text>
    </View>
  );
}

export function StatusPill({ label, color }: { label: string; color: string }) {
  return (
    <View accessibilityLabel={label} style={styles.statusRow}>
      <View style={[styles.statusDot, { backgroundColor: color }]} />
      <Text style={[styles.statusText, { color }]}>{label}</Text>
    </View>
  );
}

export function statusColor(status: string, colors: ThemeColors) {
  if (status === 'running' || status === 'idle') return colors.running;
  if (status === 'starting' || status === 'waiting') return colors.needs;
  if (status === 'error' || status === 'interrupted') return colors.failed;
  return colors.ended;
}

const styles = StyleSheet.create({
  safe: { flex: 1 },
  scroll: { paddingBottom: 40 },
  content: { flex: 1, paddingHorizontal: spacing.lg, paddingTop: spacing.sm },
  topRow: { minHeight: 32, flexDirection: 'row', alignItems: 'center', gap: spacing.sm },
  topCaption: { fontSize: 12, fontWeight: '700', letterSpacing: 1 },
  connectionDot: { width: 20, height: 20, borderRadius: 10, alignItems: 'center', justifyContent: 'center' },
  largeTitle: { fontSize: 34, lineHeight: 42, fontWeight: '700', marginTop: spacing.xs },
  subtitle: { fontSize: 15, lineHeight: 22, marginTop: 2, marginBottom: spacing.lg },
  card: { borderRadius: radii.large, borderWidth: StyleSheet.hairlineWidth, padding: spacing.lg, marginBottom: spacing.md },
  button: { minHeight: 50, borderRadius: radii.large, paddingHorizontal: spacing.lg, paddingVertical: spacing.md, flexDirection: 'row', alignItems: 'center', justifyContent: 'center', gap: spacing.sm },
  buttonText: { fontSize: 17, fontWeight: '600', textAlign: 'center' },
  sectionLabel: { fontSize: 13, fontWeight: '500', marginTop: spacing.lg, marginBottom: spacing.sm, marginLeft: spacing.lg, textTransform: 'uppercase' },
  banner: { borderRadius: radii.medium, padding: spacing.md, marginBottom: spacing.md, flexDirection: 'row', alignItems: 'center', gap: spacing.sm },
  bannerText: { flex: 1, fontSize: 14, lineHeight: 20 },
  empty: { alignItems: 'center', paddingHorizontal: spacing.xl, paddingTop: 72 },
  emptyIcon: { width: 64, height: 64, borderRadius: 20, alignItems: 'center', justifyContent: 'center', marginBottom: spacing.lg },
  emptyTitle: { fontSize: 20, lineHeight: 28, fontWeight: '600', textAlign: 'center' },
  emptyDetail: { fontSize: 16, lineHeight: 24, textAlign: 'center', marginTop: spacing.sm },
  statusRow: { flexDirection: 'row', alignItems: 'center', gap: 6 },
  statusDot: { width: 8, height: 8, borderRadius: 4 },
  statusText: { fontSize: 13, fontWeight: '600' },
});
