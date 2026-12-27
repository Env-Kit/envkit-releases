import tailwindcss from '@tailwindcss/vite';
import react from '@vitejs/plugin-react';
import { existsSync, readFileSync } from 'node:fs';
import path from 'node:path';
import { defineConfig, type UserConfig } from 'vite';

const root = import.meta.dirname;
const ui = path.join(root, 'ui');

// The workspace version in Cargo.toml is the only version number of the app.
const version = /^version = "([^"]+)"/m.exec(readFileSync(path.join(root, 'Cargo.toml'), 'utf8'))?.[1];
if (!version) throw new Error('No [workspace.package] version in Cargo.toml');

const extensions = path.join(ui, 'src/extensions-private');
/**
 * The extension in this build (ui/src/extensions/slots.ts says what one can add): the folder that
 * ENVKIT_EXTENSIONS names under ui/src/extensions-private. This repository has none. Without the variable,
 * or with `none`, a build has no extension, also when a folder is there: the engine's part has to be
 * switched on too (crates/envkit-core/src/extensions.rs). One that is named and not there stops the build.
 */
export const extension: string | null = (() => {
  const want = process.env.ENVKIT_EXTENSIONS;
  if (!want || want === 'none') return null;
  if (!existsSync(path.join(extensions, want, 'index.ts'))) throw new Error(`ENVKIT_EXTENSIONS is ${want}, but ${path.join(extensions, want)} has no index.ts`);
  return want;
})();

/** The import aliases, for Vite and vitest (tsc: ui/tsconfig.json). */
export const alias = [
  { find: '@extensions/styles.css', replacement: extension ? path.join(extensions, extension, 'styles/index.css') : path.join(ui, 'src/styles/extensions.css') },
  { find: '@extensions', replacement: extension ? path.join(extensions, extension) : path.join(ui, 'src/extensions/none') },
  { find: '@shared', replacement: path.join(root, 'shared') },
  { find: '@', replacement: path.join(ui, 'src') },
];

const page = (name: string) => path.join(ui, `${name}.html`);

export default defineConfig({
  root: ui,
  // The pages load from inside the app, so assets need relative paths.
  base: './',
  define: { __APP_VERSION__: JSON.stringify(version) },
  plugins: [
    react(),
    tailwindcss(),
    // For the scripts that make the official build: they check which extension the pages have.
    { name: 'envkit-extension', apply: 'build', buildEnd: () => console.log(`envkit-extension: ${extension ?? 'none'}`) },
  ],
  resolve: { alias },
  build: {
    outDir: path.join(root, 'dist/ui'),
    emptyOutDir: true,
    modulePreload: {
      polyfill: false,
      // These chunks load only when used: preloading would parse them on every launch.
      resolveDependencies: (_url, deps) => deps.filter((d) => !/aurora|[\\/](ar|de|es|fa|id|ru)-[^\\/]*\.js$/.test(d)),
    },
    chunkSizeWarningLimit: 2000,
    rollupOptions: {
      input: { index: page('index'), log: page('log'), tray: page('tray'), ssh: page('ssh'), files: page('files') },
      output: {
        // Vite's types do not have this rolldown option yet, so the config is cast below.
        codeSplitting: {
          groups: [
            { name: 'aurora', test: /node_modules[\\/]ogl|components[\\/]Aurora/ },
            { name: 'react-vendor', test: /node_modules[\\/](react|react-dom|react-router|react-router-dom|scheduler)[\\/]/ },
          ],
        },
      },
    },
  },
} as UserConfig);
