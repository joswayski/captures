export const APPEARANCE_MODES = [
  { id: "system", name: "System" },
  { id: "light", name: "Light" },
  { id: "dark", name: "Dark" },
] as const;

export type AppearanceMode = (typeof APPEARANCE_MODES)[number]["id"];
export type ResolvedAppearance = "light" | "dark";

export const DEFAULT_APPEARANCE: AppearanceMode = "system";

export function isAppearanceMode(value: unknown): value is AppearanceMode {
  return APPEARANCE_MODES.some((mode) => mode.id === value);
}
