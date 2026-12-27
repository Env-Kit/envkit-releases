`cron.json` written by the Electron app's own registry (`src/engine/cron/registry.ts`):
three jobs saved with `upsertCronJob` (one linked to a
site, one with its own `cwd`, one with a fixed id), two runs recorded with `patchCronJob`, and
an extra key a newer build might add. A real `cron.json` with jobs was not at hand.
