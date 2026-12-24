export const colors = {
  bg: "#0d1117",
  panel: "#141922",
  panelAlt: "#1a202c",
  input: "#0f141c",
  border: "#283143",
  borderSoft: "#1f2735",
  text: "#e6ebf5",
  muted: "#8b95aa",
  faint: "#5f6b80",
  accent: "#6ea8fe",
  accentStrong: "#3f6fd8",
  danger: "#ff7b72",
  green: "#4ade80",
  amber: "#fbbf24",
  terminalBg: "#0a0d13",
};

export const uiFont =
  "-apple-system, BlinkMacSystemFont, 'Segoe UI', 'PingFang SC', 'Microsoft YaHei', sans-serif";
export const monoFont =
  "'SF Mono', Menlo, Monaco, Consolas, 'Liberation Mono', 'Courier New', monospace";

export const pageStyle = {
  flex: 1,
  flexDirection: "row" as const,
  backgroundColor: colors.bg,
  color: colors.text,
  fontFamily: uiFont,
};

export const labelStyle = {
  color: colors.muted,
  fontSize: 12,
  marginBottom: 6,
};

export const inputStyle = {
  height: 36,
  paddingLeft: 10,
  paddingRight: 10,
  borderRadius: 8,
  backgroundColor: colors.input,
  color: colors.text,
  borderWidth: 1,
  borderColor: colors.border,
  fontSize: 13,
  placeholderColor: colors.faint,
  caretColor: colors.accent,
};

export const primaryButtonStyle = {
  height: 36,
  paddingLeft: 14,
  paddingRight: 14,
  borderRadius: 8,
  backgroundColor: colors.accentStrong,
  color: "#ffffff",
  fontSize: 13,
  fontWeight: "bold" as const,
  alignItems: "center" as const,
  justifyContent: "center" as const,
};

export const secondaryButtonStyle = {
  height: 32,
  paddingLeft: 12,
  paddingRight: 12,
  borderRadius: 8,
  backgroundColor: colors.panelAlt,
  borderWidth: 1,
  borderColor: colors.border,
  color: colors.text,
  fontSize: 12,
  alignItems: "center" as const,
  justifyContent: "center" as const,
};

export const dangerButtonStyle = {
  ...secondaryButtonStyle,
  color: colors.danger,
  borderColor: "#54313a",
};

/** Responsive dialog box style that shrinks gracefully on narrow/mobile screens. */
export function dialogStyle(maxWidth: number, padding = 20) {
  return {
    width: "92%" as const,
    maxWidth,
    margin: "auto" as const,
    backgroundColor: colors.panel,
    borderWidth: 1,
    borderColor: colors.border,
    borderRadius: 12,
    padding,
  };
}
