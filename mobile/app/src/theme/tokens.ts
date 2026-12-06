export interface ThemeColors {
  bg: string;
  surface: string;
  raised: string;
  text: string;
  muted: string;
  faint: string;
  primary: string;
  primaryTint: string;
  needs: string;
  running: string;
  failed: string;
  ended: string;
  separator: string;
  badge: string;
  shadow: string;
}

export const lightColors: ThemeColors = {
  bg: '#f5f4ef', surface: '#fefdfb', raised: '#f3f2ec', text: '#23221f', muted: '#6c6961',
  faint: '#a29e94', primary: '#4f59c8', primaryTint: '#e9eaf8', needs: '#9a6700', running: '#1a7f37',
  failed: '#cf222e', ended: '#6e7781', separator: '#e6e2da', badge: '#e5453b', shadow: '#302612',
};

export const darkColors: ThemeColors = {
  bg: '#262624', surface: '#2b2a28', raised: '#33322f', text: '#f1f0ea', muted: '#aeaba2',
  faint: '#78756d', primary: '#5e6ad2', primaryTint: '#383d61', needs: '#e8b84a', running: '#46c25c',
  failed: '#ff7b72', ended: '#9aa1a9', separator: '#44423d', badge: '#ff5a4f', shadow: '#000000',
};

export const spacing = { xs: 4, sm: 8, md: 12, lg: 16, xl: 24, xxl: 32 };
export const radii = { small: 8, medium: 12, large: 14, capsule: 999 };
