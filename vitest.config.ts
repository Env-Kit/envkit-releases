import { configDefaults, defineConfig } from 'vitest/config';
import { alias, extension } from './vite.config';

export default defineConfig({
  resolve: { alias },
  test: {
    include: ['ui/**/__tests__/**/*.test.ts', 'shared/**/__tests__/**/*.test.ts'],
    // An extension's own tests run with the extension only.
    exclude: [...configDefaults.exclude, ...(extension ? [] : ['**/extensions-private/**'])],
    // Shared CI runners can take several seconds for a test that takes milliseconds locally.
    testTimeout: 30_000,
    hookTimeout: 30_000,
    // Half the cores, so a local run leaves the machine usable. CI uses all of them.
    maxWorkers: process.env.CI ? undefined : '50%',
  },
});
