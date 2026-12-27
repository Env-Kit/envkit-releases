import {
  createContext,
  useCallback,
  useContext,
  useEffect,
  useMemo,
  useState,
  type ReactNode,
} from 'react';
import { envkit } from './envkit';
import {
  STORAGE_KEY,
  parseThemePreference,
  resolveTheme,
  type Theme,
  type ThemePreference,
} from './theme-resolve';

export { STORAGE_KEY, type Theme, type ThemePreference } from './theme-resolve';

const DARK_QUERY = '(prefers-color-scheme: dark)';

function systemPrefersDark(): boolean {
  try {
    return typeof matchMedia === 'function' && matchMedia(DARK_QUERY).matches;
  } catch {
    return false;
  }
}

/** Read the persisted preference (default: dark). Safe to call before render. */
export function getInitialPreference(): ThemePreference {
  try {
    return parseThemePreference(localStorage.getItem(STORAGE_KEY));
  } catch {
    return parseThemePreference(null);
  }
}

/**
 * Read the persisted preference and resolve it against the OS appearance
 * (default: dark). What a window should paint right now.
 */
export function getInitialTheme(): Theme {
  return resolveTheme(getInitialPreference(), systemPrefersDark());
}

/** Persist the preference (best-effort; other windows follow via the storage event). */
export function storePreference(pref: ThemePreference): void {
  try {
    localStorage.setItem(STORAGE_KEY, pref);
  } catch {
    // ignore persistence failure
  }
}

/**
 * Tell main which appearance the app follows (nativeTheme.themeSource). The
 * macOS vibrant material and the renderer's own `prefers-color-scheme` both key
 * on it, so "system" MUST reach main as "system": a pinned light/dark source
 * would freeze the media query and the OS switch at sunset would never show.
 */
export function tellMainTheme(pref: ThemePreference): void {
  try {
    envkit.window.setTheme?.(pref);
  } catch {
    // preload bridge unavailable (tests) — the class alone is enough
  }
}

/** Apply the resolved theme class synchronously (used before first paint to avoid flash). */
export function applyThemeClass(theme: Theme): void {
  document.documentElement.classList.toggle('dark', theme === 'dark');
}

/**
 * Apply a preference before first paint: main first (so the media query is the
 * OS's, not a pinned source), then the resolved class.
 */
export function applyThemePreference(pref: ThemePreference): Theme {
  tellMainTheme(pref);
  const theme = resolveTheme(pref, systemPrefersDark());
  applyThemeClass(theme);
  return theme;
}

/**
 * Follow the resolved theme from outside React: another window changing the
 * preference (storage event) or the OS flipping appearance while the preference
 * is "system". Calls `cb` with the resolved theme; returns an unsubscribe.
 */
export function subscribeResolvedTheme(cb: (theme: Theme) => void): () => void {
  const onStorage = (e: StorageEvent) => {
    if (e.key === STORAGE_KEY) cb(getInitialTheme());
  };
  const onMedia = () => {
    if (getInitialPreference() === 'system') cb(getInitialTheme());
  };
  window.addEventListener('storage', onStorage);
  let mq: MediaQueryList | null = null;
  try {
    mq = typeof matchMedia === 'function' ? matchMedia(DARK_QUERY) : null;
    mq?.addEventListener('change', onMedia);
  } catch {
    mq = null;
  }
  return () => {
    window.removeEventListener('storage', onStorage);
    try {
      mq?.removeEventListener('change', onMedia);
    } catch {
      // ignore
    }
  };
}

interface ThemeApi {
  /** What the window paints right now. */
  theme: Theme;
  /** What the user chose (light / dark / system). */
  preference: ThemePreference;
  setPreference: (p: ThemePreference) => void;
  /** Pick an explicit theme (leaves "system" mode). */
  setTheme: (t: Theme) => void;
  /** Flip between light and dark (leaves "system" mode). */
  toggle: () => void;
}

const ThemeContext = createContext<ThemeApi | null>(null);

export function ThemeProvider({ children }: { children: ReactNode }) {
  const [preference, setPreferenceState] = useState<ThemePreference>(getInitialPreference);
  const [systemDark, setSystemDark] = useState<boolean>(systemPrefersDark);
  const theme = resolveTheme(preference, systemDark);

  useEffect(() => {
    tellMainTheme(preference);
    storePreference(preference);
  }, [preference]);

  useEffect(() => {
    applyThemeClass(theme);
  }, [theme]);

  // Follow the OS appearance while the preference is "system" (Electron re-emits
  // the media query change once main's themeSource is back to 'system').
  useEffect(() => {
    let mq: MediaQueryList | null = null;
    const onChange = () => setSystemDark(systemPrefersDark());
    try {
      mq = typeof matchMedia === 'function' ? matchMedia(DARK_QUERY) : null;
      mq?.addEventListener('change', onChange);
    } catch {
      mq = null;
    }
    // Re-read once mounted: on a vibrant mac main pins themeSource dark until the
    // renderer's first setTheme lands, so the pre-paint read can be stale.
    onChange();
    return () => {
      try {
        mq?.removeEventListener('change', onChange);
      } catch {
        // ignore
      }
    };
  }, []);

  // Sync across windows (e.g. the tray popover): another window writing the
  // preference to localStorage fires a 'storage' event here.
  useEffect(() => {
    const onStorage = (e: StorageEvent) => {
      if (e.key === STORAGE_KEY) setPreferenceState(parseThemePreference(e.newValue));
    };
    window.addEventListener('storage', onStorage);
    return () => window.removeEventListener('storage', onStorage);
  }, []);

  const setPreference = useCallback((p: ThemePreference) => setPreferenceState(p), []);
  const setTheme = useCallback((t: Theme) => setPreferenceState(t), []);
  const toggle = useCallback(
    () => setPreferenceState(theme === 'dark' ? 'light' : 'dark'),
    [theme],
  );

  const api = useMemo<ThemeApi>(
    () => ({ theme, preference, setPreference, setTheme, toggle }),
    [theme, preference, setPreference, setTheme, toggle],
  );
  return <ThemeContext.Provider value={api}>{children}</ThemeContext.Provider>;
}

export function useTheme(): ThemeApi {
  const ctx = useContext(ThemeContext);
  if (!ctx) throw new Error('useTheme must be used within ThemeProvider');
  return ctx;
}
