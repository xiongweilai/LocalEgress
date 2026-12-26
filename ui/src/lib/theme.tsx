/**
 * Appearance theme: light (浅昼), dark (星夜), or follow the system preference.
 *
 * The choice is persisted to `localStorage`; anything unreadable or unknown falls back to light.
 * Only the resolved theme (`light` | `dark`) is written to `documentElement[data-theme]`, where the
 * CSS token layer switches the whole surface contract. `system` re-resolves live when the OS
 * preference changes.
 */
import { createContext, useCallback, useContext, useEffect, useMemo, useState } from "react";
import type { ReactNode } from "react";

export type ThemePref = "light" | "dark" | "system";
export type ResolvedTheme = "light" | "dark";

const STORAGE_KEY = "localegress.theme";
const DEFAULT_THEME: ThemePref = "light";

function readStoredTheme(): ThemePref {
  try {
    const raw = window.localStorage.getItem(STORAGE_KEY);
    return raw === "light" || raw === "dark" || raw === "system" ? raw : DEFAULT_THEME;
  } catch {
    return DEFAULT_THEME;
  }
}

function storeTheme(pref: ThemePref) {
  try {
    window.localStorage.setItem(STORAGE_KEY, pref);
  } catch {
    // Persisting is a convenience: the switch still works for this session.
  }
}

function systemIsDark(): boolean {
  return window.matchMedia("(prefers-color-scheme: dark)").matches;
}

interface ThemeValue {
  theme: ThemePref;
  resolved: ResolvedTheme;
  setTheme: (next: ThemePref) => void;
}

const ThemeContext = createContext<ThemeValue | null>(null);

export function ThemeProvider({ children }: { children: ReactNode }) {
  const [theme, setThemeState] = useState<ThemePref>(() => readStoredTheme());
  // Mirror the OS light/dark preference so a `system` choice re-renders when the OS flips; otherwise the
  // canvas background (snow vs stars) and the token layer would stay stuck on the old resolved theme.
  const [systemDark, setSystemDark] = useState(() => systemIsDark());

  const setTheme = useCallback((next: ThemePref) => {
    if (next === "system") setSystemDark(systemIsDark());
    setThemeState(next);
    storeTheme(next);
  }, []);

  const resolved: ResolvedTheme = theme === "system" ? (systemDark ? "dark" : "light") : theme;

  useEffect(() => {
    document.documentElement.dataset.theme = resolved;
  }, [resolved]);

  // Re-resolve while on `system` if the OS flips between light and dark.
  useEffect(() => {
    const media = window.matchMedia("(prefers-color-scheme: dark)");
    setSystemDark(media.matches);
    const onChange = () => setSystemDark(media.matches);
    media.addEventListener("change", onChange);
    return () => media.removeEventListener("change", onChange);
  }, []);

  const value = useMemo<ThemeValue>(() => ({ theme, resolved, setTheme }), [theme, resolved, setTheme]);
  return <ThemeContext.Provider value={value}>{children}</ThemeContext.Provider>;
}

export function useTheme(): ThemeValue {
  const value = useContext(ThemeContext);
  if (!value) throw new Error("useTheme must be used inside <ThemeProvider>");
  return value;
}
