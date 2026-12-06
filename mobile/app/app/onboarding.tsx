import { Ionicons } from '@expo/vector-icons';
import { CameraView, useCameraPermissions } from 'expo-camera';
import { router } from 'expo-router';
import { useState } from 'react';
import { Linking, Platform, ScrollView, StyleSheet, Text, TextInput, View } from 'react-native';
import { SafeAreaView } from 'react-native-safe-area-context';
import { Button, Card } from '../src/components/ui.tsx';
import {
  groupedFingerprint, normalizePairingOffer, parsePairingDeepLink, type PairingOfferInput,
} from '../src/api/pairing.ts';
import { useApp } from '../src/state/AppContext.tsx';
import { useTheme } from '../src/theme/ThemeContext.tsx';

type Step = 'network' | 'pair' | 'fingerprint' | 'done';

export default function OnboardingScreen() {
  const { colors } = useTheme();
  const { state, store } = useApp();
  const [step, setStep] = useState<Step>('network');
  const [method, setMethod] = useState<'scan' | 'manual'>('scan');
  const [offer, setOffer] = useState<PairingOfferInput | null>(null);
  const [serverUrl, setServerUrl] = useState('https://100.');
  const [pairingId, setPairingId] = useState('');
  const [code, setCode] = useState('');
  const [fingerprint, setFingerprint] = useState('');
  const [deviceName, setDeviceName] = useState(Platform.OS === 'ios' ? 'iPhone' : 'Mobile device');
  const [error, setError] = useState<string | null>(null);
  const [scanLocked, setScanLocked] = useState(false);
  const [permission, requestPermission] = useCameraPermissions();

  const acceptOffer = (next: PairingOfferInput) => {
    setOffer(next);
    setError(null);
    setStep('fingerprint');
  };

  const scan = (data: string) => {
    if (scanLocked) return;
    setScanLocked(true);
    try {
      acceptOffer(parsePairingDeepLink(data));
    } catch (cause) {
      setError(cause instanceof Error ? cause.message : 'The QR code could not be read.');
      setScanLocked(false);
    }
  };

  const submitManual = () => {
    try {
      acceptOffer(normalizePairingOffer({ serverUrl, pairingId, code, tlsFingerprint: fingerprint }));
    } catch (cause) {
      setError(cause instanceof Error ? cause.message : 'Check the pairing details.');
    }
  };

  const pair = async () => {
    if (!offer) return;
    setError(null);
    try {
      await store.pair(offer, deviceName);
      setStep('done');
    } catch (cause) {
      setError(cause instanceof Error ? cause.message : 'Pairing failed.');
    }
  };

  const back = () => {
    setError(null);
    if (step === 'fingerprint') { setOffer(null); setScanLocked(false); setStep('pair'); }
    else if (step === 'pair') setStep('network');
    else if (state.connection) router.back();
  };

  return (
    <SafeAreaView style={[styles.safe, { backgroundColor: colors.bg }]}>
      <ScrollView keyboardShouldPersistTaps="handled" contentContainerStyle={styles.content}>
        <View style={styles.topBar}>
          {step !== 'network' && step !== 'done' ? <Button title="Back" tone="text" icon="chevron-back" onPress={back} /> : <View />}
          {step !== 'done' ? (
            <View style={styles.dots} accessibilityLabel={`Onboarding step ${step === 'network' ? 1 : step === 'pair' ? 2 : 3} of 3`}>
              {(['network', 'pair', 'fingerprint'] as Step[]).map((item) => <View key={item} style={[styles.dot, { backgroundColor: item === step ? colors.primary : colors.separator }]} />)}
            </View>
          ) : null}
        </View>

        {step === 'network' ? (
          <>
            <Text style={[styles.stepLabel, { color: colors.primary }]}>Step 1 / 3</Text>
            <Text accessibilityRole="header" style={[styles.title, { color: colors.text }]}>Connect privately</Text>
            <Text style={[styles.lead, { color: colors.muted }]}>ThreadTerm uses your Tailscale tailnet. No public tunnel, port forwarding or internet exposure.</Text>
            <View style={[styles.hero, { backgroundColor: colors.primaryTint }]}>
              <Ionicons name="desktop-outline" size={52} color={colors.primary} />
              <Ionicons name="lock-closed" size={28} color={colors.primary} />
              <Ionicons name="phone-portrait-outline" size={52} color={colors.primary} />
            </View>
            <Card>
              <Text style={[styles.cardTitle, { color: colors.text }]}>Before you pair</Text>
              <Text style={[styles.body, { color: colors.muted }]}>1. Install and sign in to Tailscale on this phone and your Windows computer.{`\n\n`}2. In ThreadTerm on the computer, open Settings → Devices and enable remote access.</Text>
            </Card>
            <View style={[styles.callout, { backgroundColor: colors.primaryTint }]}>
              <Ionicons name="information-circle-outline" size={22} color={colors.primary} />
              <Text style={[styles.calloutText, { color: colors.primary }]}>Tailscale may require a non-China Apple ID in some regions. EasyTier can be used as your private-network alternative.</Text>
            </View>
            <Button title="I'm done, next step" onPress={() => setStep('pair')} />
            <Button title="Get Tailscale" tone="text" onPress={() => void Linking.openURL('https://tailscale.com/download/ios')} />
            <Button title="Explore the demo, connect later" tone="text" onPress={() => { store.enterDemo(); router.replace('/(tabs)/needs-you'); }} />
          </>
        ) : null}

        {step === 'pair' ? (
          <>
            <Text style={[styles.stepLabel, { color: colors.primary }]}>Step 2 / 3</Text>
            <Text accessibilityRole="header" style={[styles.title, { color: colors.text }]}>Pair computer</Text>
            <View style={[styles.segment, { backgroundColor: colors.raised }]}>
              <Button title="Scan QR" tone={method === 'scan' ? 'primary' : 'text'} style={styles.segmentButton} onPress={() => { setMethod('scan'); setError(null); }} />
              <Button title="Enter manually" tone={method === 'manual' ? 'primary' : 'text'} style={styles.segmentButton} onPress={() => { setMethod('manual'); setError(null); }} />
            </View>
            {error ? <Text accessibilityRole="alert" style={[styles.error, { color: colors.failed }]}>{error}</Text> : null}
            {method === 'scan' ? (
              <>
                <View style={styles.cameraFrame}>
                  {permission?.granted ? (
                    <CameraView
                      style={styles.camera}
                      facing="back"
                      barcodeScannerSettings={{ barcodeTypes: ['qr'] }}
                      onBarcodeScanned={({ data }) => scan(data)}
                    />
                  ) : (
                    <View style={styles.permission}>
                      <Ionicons name="camera-outline" size={44} color="#fff" />
                      <Text style={styles.permissionText}>Camera access is needed only to scan the pairing QR code.</Text>
                      <Button title="Allow camera" tone="secondary" onPress={() => void requestPermission()} />
                    </View>
                  )}
                </View>
                <Text style={[styles.body, { color: colors.muted }]}>Open Settings → Devices in ThreadTerm on your computer and scan the one-time QR. The offer expires after 5 minutes.</Text>
                {permission && !permission.granted ? <Button title="Enter manually instead" tone="text" onPress={() => setMethod('manual')} /> : null}
              </>
            ) : (
              <Card>
                <Field label="Tailscale HTTPS address" value={serverUrl} onChangeText={setServerUrl} placeholder="https://100.x.x.x:port" keyboardType="url" />
                <Field label="Pairing ID" value={pairingId} onChangeText={setPairingId} placeholder="UUID from the desktop offer" />
                <Field label="One-time pairing code" value={code} onChangeText={setCode} placeholder="32 hexadecimal characters" />
                <Field label="Certificate fingerprint" value={fingerprint} onChangeText={setFingerprint} placeholder="64 hexadecimal characters" />
                <Button title="Review fingerprint" onPress={submitManual} />
              </Card>
            )}
          </>
        ) : null}

        {step === 'fingerprint' && offer ? (
          <>
            <Text style={[styles.stepLabel, { color: colors.primary }]}>Step 3 / 3</Text>
            <Text accessibilityRole="header" style={[styles.title, { color: colors.text }]}>Confirm fingerprint</Text>
            <Text style={[styles.lead, { color: colors.muted }]}>Compare this with the fingerprint in Settings → Devices on your computer. It is verified again on every connection.</Text>
            <Card>
              <Ionicons name="shield-checkmark-outline" size={36} color={colors.primary} />
              <Text selectable style={[styles.fingerprint, { color: colors.text }]}>{groupedFingerprint(offer.tlsFingerprint)}</Text>
              <Text style={[styles.address, { color: colors.muted }]}>{offer.serverUrl}</Text>
              <Field label="This device" value={deviceName} onChangeText={setDeviceName} placeholder="iPhone" />
            </Card>
            {error || state.error ? <Text accessibilityRole="alert" style={[styles.error, { color: colors.failed }]}>{error ?? state.error}</Text> : null}
            <Button title={state.status === 'pairing' ? 'Pairing…' : 'Matches — finish pairing'} disabled={state.status === 'pairing'} onPress={() => void pair()} />
            <Button title="Doesn’t match — cancel" tone="destructive" onPress={back} />
          </>
        ) : null}

        {step === 'done' ? (
          <View style={styles.done}>
            <View style={[styles.doneIcon, { backgroundColor: colors.primaryTint }]}><Ionicons name="checkmark" size={52} color={colors.running} /></View>
            <Text accessibilityRole="header" style={[styles.title, { color: colors.text }]}>Pairing complete</Text>
            <Text style={[styles.lead, { color: colors.muted }]}>{state.connection?.device.name} is paired with {state.connection?.device.permission === 'readonly' ? 'Read-only' : 'Full Control'} permission.{`\n\n`}{state.status === 'connected' ? 'Real terminal sessions are ready.' : 'The credential is saved. You can retry the connection from Chat.'}</Text>
            <Button title="Open ThreadTerm" onPress={() => router.replace('/(tabs)/needs-you')} />
          </View>
        ) : null}
      </ScrollView>
    </SafeAreaView>
  );
}

function Field({ label, ...props }: { label: string } & React.ComponentProps<typeof TextInput>) {
  const { colors } = useTheme();
  return (
    <View style={styles.field}>
      <Text style={[styles.fieldLabel, { color: colors.muted }]}>{label}</Text>
      <TextInput
        {...props}
        autoCapitalize="none"
        autoCorrect={false}
        placeholderTextColor={colors.faint}
        style={[styles.input, { color: colors.text, backgroundColor: colors.raised, borderColor: colors.separator }]}
      />
    </View>
  );
}

const styles = StyleSheet.create({
  safe: { flex: 1 },
  content: { padding: 16, paddingBottom: 40 },
  topBar: { minHeight: 48, flexDirection: 'row', alignItems: 'center', justifyContent: 'space-between' },
  dots: { flexDirection: 'row', gap: 8, paddingRight: 8 },
  dot: { width: 8, height: 8, borderRadius: 4 },
  stepLabel: { fontSize: 15, fontWeight: '600', marginTop: 20 },
  title: { fontSize: 34, lineHeight: 43, fontWeight: '700', marginTop: 4, marginBottom: 12 },
  lead: { fontSize: 17, lineHeight: 25, marginBottom: 20 },
  body: { fontSize: 16, lineHeight: 24, marginVertical: 16 },
  hero: { height: 160, borderRadius: 14, flexDirection: 'row', alignItems: 'center', justifyContent: 'center', gap: 28, marginBottom: 16 },
  cardTitle: { fontSize: 18, fontWeight: '600' },
  callout: { borderRadius: 12, padding: 12, flexDirection: 'row', gap: 8, marginBottom: 20 },
  calloutText: { flex: 1, fontSize: 13, lineHeight: 19 },
  segment: { borderRadius: 12, padding: 3, flexDirection: 'row', marginVertical: 12 },
  segmentButton: { flex: 1, minHeight: 44 },
  cameraFrame: { height: 330, borderRadius: 18, overflow: 'hidden', backgroundColor: '#111' },
  camera: { flex: 1 },
  permission: { flex: 1, alignItems: 'center', justifyContent: 'center', padding: 24, gap: 16 },
  permissionText: { color: '#fff', fontSize: 16, lineHeight: 23, textAlign: 'center' },
  error: { fontSize: 14, lineHeight: 21, marginVertical: 12 },
  field: { marginBottom: 12 },
  fieldLabel: { fontSize: 13, marginBottom: 6 },
  input: { minHeight: 48, borderRadius: 10, borderWidth: StyleSheet.hairlineWidth, paddingHorizontal: 12, fontSize: 15 },
  fingerprint: { fontFamily: 'monospace', fontSize: 18, lineHeight: 30, letterSpacing: 1, marginVertical: 20 },
  address: { fontSize: 14, marginBottom: 16 },
  done: { paddingTop: 100, alignItems: 'center' },
  doneIcon: { width: 104, height: 104, borderRadius: 52, alignItems: 'center', justifyContent: 'center', marginBottom: 28 },
});
