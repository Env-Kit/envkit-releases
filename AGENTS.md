# Working on EnvKit

Rules for everyone who changes this code, people and coding agents alike. Read `ARCHITECTURE.md`
first: it says which program does what and which folder may use which.

## Commands

| Task | Command |
|---|---|
| Install UI packages | `bun install --frozen-lockfile` (never `npm install`) |
| UI types, tests, build | `bun run typecheck`, `bun run test`, `bun run build` |
| Engine, daemon, helper | `cargo check --workspace --all-targets`, `cargo test -p envkit-core` |
| Desktop shell | `cd desktop && cargo check` (needs `bun run build` once) |
| Unsigned installer | `node packaging/build.mjs` |
| Folder rules | `node scripts/check-layers.mjs` |
| Private data | `node scripts/check-private.mjs` |

Run the tests of what you touched while you work. Run everything before you ask for a merge.

## Safety: never test against a real installation

EnvKit changes the hosts file, the trust store, PATH and running services. When you start the
daemon or the app from source, point `ENVKIT_DATA_DIR` at a new empty folder, and do not add sites
or install services on a machine whose EnvKit you use. Never copy a real `config.toml` or `certs/`
into a test folder: the paths inside still point at the real services. `docs/building.md` has the
commands for a second EnvKit next to the installed one.

## Rules that protect users' data

These win over any style advice.

1. A failed probe means "unknown", never "free" or "not running".
2. Signal a process, or remove a hosts line, certificate or PATH entry, only after checking that
   EnvKit created it.
3. Databases are asked to shut down and given time. Killing is the last step.
4. Never replace a user's data in place. Write next to it, check it, then swap, and be able to put
   the old copy back.
5. Write files atomically (`base/atomic.rs`).
6. Everything that waits has a limit: child processes, prompts, network calls. No lock is held
   while waiting for a person.
7. An action that failed is reported as failed. "Started" means it was seen running.
8. The helper checks every argument again. A new privileged action is a new narrow verb.
9. Never change a file in a user's project without saying so.

## Code

- Do not format with `cargo fmt`, Prettier or on save. The code is not in rustfmt's format yet: `rustfmt.toml` switches
  rustfmt off, so `cargo fmt` changes nothing. Keep the style of the lines around yours.
- A module does one job and hides how. Prefer a small interface over many small functions that must
  be called in order.
- Use lower folders only. `check-layers` fails on a new wrong-way link.
- No new file over 800 lines. A longer one needs its reason at the top.
- Errors carry what failed and what the user can do. No `unwrap()` or `expect()` outside tests.
- Do not block an async task: file and process work goes through `spawn_blocking` or the async API.
- Comments give the reason, not a retelling of the code. No names of people, customers or internal
  ticket numbers.
- Every visible text goes through the translations, in all bundled languages.
- Nothing polls or animates while the window is hidden.
- A new dependency needs a reason in the pull request and a licence compatible with GPL-3.0.

## Changes

- One purpose per pull request. A move and a behaviour change are never in the same one.
- A bug fix comes with a test that fails without it.
- Changing a generated web-server file means checking nginx, Apache, Caddy and FrankenPHP.
- Changing `shared/ipc.ts` means changing `desktop/bridge/` and the operation in the same pull
  request.
- Say what you tested, on which system, and what you did not test.
- Plain commit messages in English. No tool or assistant names in commits or pull requests.

## Never commit

Secrets, signing keys, real addresses of servers, home folders of real people, logs or data from a
real installation. Use `example.com`, `203.0.113.x` and `/home/me`.
