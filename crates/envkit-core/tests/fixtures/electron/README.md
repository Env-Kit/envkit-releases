# Electron data-dir fixtures

Small files from real EnvKit (Electron) data dirs on a Windows test computer, collected and cleaned
by scripts that are not in this repository:

- `box-main`: an installed EnvKit 0.33.0-beta.69 (`%LOCALAPPDATA%\envkit`).
- `ci-scratch-ka`, `ci-ui-scratch-rb`: scratch data dirs from earlier test passes.

No keys, tokens, certificates or logs are collected (`certs/LISTING.txt` only names the files).
Secrets in `analytics.json`, `wake.json` and `config.toml` (Mercure JWT keys, RustFS access/secret
keys) are replaced with fake values of the same length and alphabet. Everything else is byte for
byte what Electron wrote, so the files serve as round-trip fixtures.
