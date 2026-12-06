export type AppearancePreference = 'system' | 'light' | 'dark';

export function resolvedAppearance(preference: AppearancePreference, system: 'light' | 'dark' | null | undefined) {
  return preference === 'system' ? system === 'dark' ? 'dark' : 'light' : preference;
}
