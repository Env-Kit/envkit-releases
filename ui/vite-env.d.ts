/// <reference types="vite/client" />

/** App version injected at build time from package.json (see vite.config.ts). */
declare const __APP_VERSION__: string;
/** Every seen-feature id in this build (vite.config.ts); not defined in tests. */
declare const __FEATURE_IDS__: readonly string[];
