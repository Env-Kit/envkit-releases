# Scripts

Small programs for people who work on EnvKit. You need [Node.js](https://nodejs.org) 22.12 or newer and no other setup, except where the table says so.
Run them from the root of the repository. To build, run and test EnvKit itself, read [docs/building.md](../docs/building.md).

| Command | Does | When |
|---|---|---|
| `node scripts/check-layers.mjs` | Fails when a folder uses a folder above it. The order is in [ARCHITECTURE.md](../ARCHITECTURE.md) | You added or moved a module. CI runs it |
| `node scripts/check-private.mjs` | Fails when a file contains private data, such as a home folder or a server address | Before every push. CI runs it |
| `node scripts/third-party-notices.mjs` | Writes [THIRD_PARTY_NOTICES.md](../THIRD_PARTY_NOTICES.md). Needs `cargo` and `bun install` | You changed a dependency. CI runs it with `--check` |
| `node scripts/gen-anims.mjs` | Writes EnvKit's own animations to `ui/src/assets/anim` | You changed one of them. Edit the script, not the JSON |
| `node scripts/gen-tray-icons.mjs` | Writes the one-colour tray icons in `desktop/icons/tray` from `brand/envkit-light.svg` | The logo changed |

The top of each file lists its options.

## The two baselines

`layers-baseline.json` and `private-baseline.json` list what was already there when the checks began. They may only get shorter:

- The check fails on your change: fix the change. Do not add it to the baseline.
- You removed an old entry: run the check with `--update` and commit the shorter file.

## Not in this folder

- `node packaging/build.mjs` makes an installer: [Make an installer](../docs/building.md#make-an-installer) and [packaging/README.md](../packaging/README.md).
- `bun run dev`, `build`, `typecheck` and `test` are in [package.json](../package.json).
- What CI runs: [.github/workflows/ci.yml](../.github/workflows/ci.yml).
