# Building EnvKit

How to build, run, test and package EnvKit from this repository. You need no key, account or private file.
For the rules of the code read [AGENTS.md](../AGENTS.md); for how it is put together, [ARCHITECTURE.md](../ARCHITECTURE.md).

> **EnvKit Dev and an installed EnvKit.** What you build is called **EnvKit Dev**. It has its own data folder (`envkit-dev`), settings, saved passwords and login item, and it never updates or replaces an installed EnvKit. The two still share your computer:
>
> - **Quit EnvKit from the tray before you start EnvKit Dev.** Both use ports 80, 443 and 3306.
> - Both write `.test` names to the hosts file, each in its own block. The installed EnvKit removes EnvKit Dev's names when it writes its own. To get them back, press **Reload all** in EnvKit Dev.
> - The system's DNS rule for `.test` belongs to the installed EnvKit. EnvKit Dev never sets or removes it, so the wildcard resolver in its settings does nothing.
> - In a terminal, `envkit` is whichever comes first on PATH.
> - On Linux the system store holds one EnvKit certificate. If the installed EnvKit's is there, EnvKit Dev is trusted by your browsers only.
> - Never point `ENVKIT_DATA_DIR` at the installed EnvKit's folder.

## What you need

| Tool | Version | Check |
|---|---|---|
| [Rust](https://rustup.rs), with rustup | the one in [rust-toolchain.toml](../rust-toolchain.toml) | `rustc --version` in the repository |
| [Bun](https://bun.sh) | 1.4 or newer. CI uses the one in [package.json](../package.json) | `bun --version` |
| [Node.js](https://nodejs.org) | 22.12 or newer | `node --version` |
| Git | any recent version | `git --version` |

rustup downloads the right Rust version the first time you run `cargo` here.

Plus, for your system:

- **Windows 10 or 11, x64.** [Build Tools for Visual Studio](https://visualstudio.microsoft.com/visual-cpp-build-tools/) with "Desktop development with C++". If `rustup show` says that the default host is `x86_64-pc-windows-gnu`, run `rustup set default-host x86_64-pc-windows-msvc` first. The WebView2 runtime is part of Windows 11; on Windows 10 the installer adds it.
- **macOS 12 or newer, Apple Silicon.** `xcode-select --install`. Intel Macs are not supported.
- **Linux, Debian or Ubuntu.** Do this first: the installers of Rust and Bun need `curl` and `unzip`. Other distributions need the same libraries under their own names.

  ```bash
  sudo apt-get update
  sudo apt-get install git curl unzip ca-certificates xz-utils \
    build-essential file libwebkit2gtk-4.1-dev libgtk-3-dev \
    libayatana-appindicator3-dev librsvg2-dev libsoup-3.0-dev
  ```

### Disk space

Set these two in every terminal before you use `cargo`. They leave out debug symbols and the files for incremental builds; CI sets them too.

```bash
export CARGO_PROFILE_DEV_DEBUG=0 CARGO_INCREMENTAL=0
```

```powershell
$env:CARGO_PROFILE_DEV_DEBUG = '0'; $env:CARGO_INCREMENTAL = '0'
```

With them, `target` takes about 5 GB for all the checks, and 11 GB when you also make an installer. Without them it grew to 100 GB after many rebuilds. For a debugger, leave out the first one.

## Get the code and check it

```bash
git clone https://github.com/Env-Kit/envkit.git
cd envkit
bun install --frozen-lockfile
bun run typecheck
bun run test
bun run build
cargo test --locked -p envkit-core
```

Use `bun`, never `npm install`: `bun.lock` decides the versions. `bun run build` writes the pages to `dist/ui`; the desktop window needs them once before it compiles.

## Make an installer

```bash
node packaging/build.mjs
```

The script takes no options. It builds the pages, the engine, the command line, the helper and the window, and writes to `dist/installers`:

| System | File |
|---|---|
| Windows | `EnvKit-Dev-Setup-<version>-unsigned.exe` |
| macOS | `EnvKit Dev.app`, signed for your computer only |
| Linux | `EnvKit-Dev-<version>-<arch>.AppImage` |

It builds for the system it runs on. There is no cross-building, and no `.dmg`, `.deb` or `.rpm`. The first run downloads the Tauri packaging tool, and on Windows and Linux also the tools that make the installer or AppImage. At the end it checks that the programs really are EnvKit Dev.

Each of them contains our [licence](../LICENSE) and the texts of the licences of everything we include
(`THIRD_PARTY_LICENSES.txt`), as the official installers do. If you package EnvKit in another way, add both:
`node scripts/third-party-notices.mjs --texts <file>` writes the second one.

- **Windows** shows "Windows protected your PC" for an unsigned installer: More info → Run anyway. Before you install a newer build over an older one, quit EnvKit Dev from the tray.
- **macOS** may refuse the app on another Mac, because Apple has not checked it.
- **Linux:** run it with `./dist/installers/EnvKit-Dev-<version>-<arch>.AppImage`. It does not bring nginx, PHP-FPM and Redis: on Debian or Ubuntu, `sudo apt install nginx-light php-fpm redis-server`. These packages start their own nginx and Redis at once and at every boot, on ports 80 and 6379. If you don't use those yourself, stop them, so that EnvKit gets the ports: `sudo systemctl disable --now nginx redis-server`.

## Development mode

The window runs as a debug build and loads its pages from Vite, so a change in `ui/` shows at once. Two terminals, both in the repository folder.

`ENVKIT_DATA_DIR` must be a **new, empty folder**. Never point it at a real data folder, and never copy a real `config.toml` or `certs` folder into it: the paths inside lead back to the real services.

**`ENVKIT_DEV_SANDBOX=1` is complete on Windows only.** There it blocks the administrator helper, certificate trust and PATH changes. On every system it leaves your shell profiles, login items, AI clients and saved passwords alone. On macOS and Linux it does **not** block changes to the hosts file, the system's trust store and the browsers' certificate stores, and on Linux the copy of nginx that may use ports 80 and 443 (in `/usr/local/lib/envkit/bin`, the same place as the installed EnvKit's). So do not add sites or install services in a development window on a computer whose EnvKit you use.

Before the first start, create `config.toml` in the new folder, so that nothing starts by itself and the web ports stay free:

```toml
version = 1

[general]
autostart = false
launch_on_login = false
mcp_enabled = false
path_in_env = false

[services.nginx]
port = 8080
ssl_port = 8443
```

Other services use their normal ports. Give a service another `port` in the same way before you start it next to an installed EnvKit.

**Terminal 1**, the pages:

```bash
bun run dev --host 127.0.0.1 --port 5199 --strictPort
```

**Terminal 2 on macOS or Linux:**

```bash
export CARGO_TARGET_DIR="$PWD/target"
export ENVKIT_DATA_DIR="$HOME/envkit-dev-data"
export ENVKIT_DEV_SANDBOX=1 ENVKIT_NO_TELEMETRY=1
cargo build --locked -p envkitd -p envkit-helper
cd desktop
TAURI_CONFIG='{"build":{"devUrl":"http://127.0.0.1:5199"}}' cargo run --locked
```

**Terminal 2 on Windows (PowerShell):**

```powershell
$env:CARGO_TARGET_DIR = "$PWD\target"
$env:ENVKIT_DATA_DIR = "$env:USERPROFILE\envkit-dev-data"
$env:ENVKIT_DEV_SANDBOX = '1'; $env:ENVKIT_NO_TELEMETRY = '1'
cargo build --locked -p envkitd -p envkit-helper
cd desktop
$env:TAURI_CONFIG = '{"build":{"devUrl":"http://127.0.0.1:5199"}}'
cargo run --locked
```

- `CARGO_TARGET_DIR` matters: the window starts the `envkitd` that lies next to it, and the desktop shell is a workspace of its own.
- After a change in `crates/`: quit EnvKit from the tray, go back to the repository folder (`cd ..`) and run the commands again from `cargo build` on. Closing the window does not stop the engine.
- No tray icon, as in GNOME without an extension? Press Ctrl+C in terminal 2, then end the engine and its servers with `pkill -f target/debug/envkitd`. Ctrl+C alone leaves them running.
- When you are done, remove the sites in EnvKit Dev, which takes their names out of the hosts file. Then quit from the tray and delete the data folder.
- If you trusted the certificate on Linux, it stays after that. Take it out like this; leave out the second line if an installed EnvKit uses the file. Firefox keeps its own copy: repeat the first line with the folder of its profile.

  ```bash
  certutil -D -d "sql:$HOME/.pki/nssdb" -n "EnvKit Scratch Local CA"
  sudo rm /usr/local/share/ca-certificates/envkit-local-ca.crt && sudo update-ca-certificates --fresh
  ```

## Tests and checks

Run what you touched while you work, and all of it before you ask for a review. What each script in `scripts/` is for: [scripts/README.md](../scripts/README.md).

| What | Command |
|---|---|
| One UI test file | `bun run test ui/src/lib/__tests__/<name>.test.ts` |
| One engine module | `cargo test --locked -p envkit-core <module>` |
| Lints, as in CI | `cargo clippy --locked --workspace --all-targets -- -D warnings` |
| Desktop shell | `cd desktop && cargo check --locked --all-targets` (after `bun run build`) |
| Folder rules | `node scripts/check-layers.mjs` |
| Private data | `node scripts/check-private.mjs` |
| Licences of dependencies | `node scripts/third-party-notices.mjs --check` |

CI runs the Rust checks on Windows, macOS and Linux and the UI checks on Linux. See [ci.yml](../.github/workflows/ci.yml). It uses the Rust version of `rust-toolchain.toml`, as you do, so clippy finds the same on both sides. The macOS job may fail without making the run red until it has passed once.

### Tests that need other programs

Some Rust tests run a real nginx, PHP, git or Node. When the program is missing, the test writes `SKIPPED <test>: <what is missing>` and **counts as passed**. To make it fail instead, set `ENVKIT_REQUIRE_TOOLS=1`. Do that before you trust a green result for web servers, PHP, mail or sharing.

These tests don't look for the programs of an installed EnvKit. You give them a folder:

1. Make a folder, for example `servers`, with these folders inside. Each holds what the program's zip unpacks to.

   | Folder | Has to contain |
   |---|---|
   | `nginx`, `caddy`, `frankenphp`, `mailpit`, `redis` | the program |
   | `apache` | `Apache24`, with `mod_fcgid.so` in `Apache24/modules` |
   | `php` | `php-cgi`; for the Xdebug tests also `ext/php_xdebug.dll` |

2. The easy way to get them on Windows: install the services in EnvKit Dev, then copy `services/<name>/<version>` from its data folder to `servers/<name>`. Or download the zips yourself: [catalog.toml](../crates/envkit-core/catalog.toml) lists the addresses and checksums.
3. Run the tests. In PowerShell:

   ```powershell
   $env:ENVKIT_TEST_SERVERS = 'C:\path\servers'; $env:ENVKIT_REQUIRE_TOOLS = '1'
   cargo test --locked -p envkit-core --lib
   ```

`ENVKIT_TEST_MINIO` names a MinIO or SILO program, for the tests of the S3 browser. `ui/src/lib/__tests__/mail-frame.browser.test.ts`, one of the UI tests, needs Edge, Chrome or Chromium in its usual place, or named in `ENVKIT_TEST_BROWSER`; without one it is skipped. git, Node with npm, ssh and, on Windows, the bash of Git for Windows have to be on PATH.

The end-to-end tests of the engine (`cargo test --locked -p envkitd`) start real engines and servers, and some download programs. CI doesn't run them. On Linux they use the servers of the system:

```bash
sudo apt-get install nginx php-fpm php-cli php-mysql php-curl php-mbstring php-xml php-zip \
  php-intl php-gd php-redis mariadb-server postgresql redis-server libnss3-tools
```

There, `ENVKIT_REQUIRE_E2E=1` makes a missing program a failure. `system_e2e` and `migration_e2e` change the hosts file and the trusted certificates when you set `ENVKIT_ELEVATE` and `ENVKIT_HELPER`: do that only in a container you throw away.

## How your build differs from the official one

From the first release after this repository was opened, official releases are built from this code. They add our name and app id, our signature, a few keys that are read from the environment while compiling, and one part that is not public: deploying sites to a server, their alerts, and the pages of a hosting partner ([why](decisions/0003-official-build.md)).

| | Official | Yours |
|---|---|---|
| Name and data folder | EnvKit, `envkit` | EnvKit Dev, `envkit-dev` |
| All local features | Yes | Yes |
| Signed by us | Yes | No |
| Updates from us | Yes | No, updates are off. Pull and build again |
| New service versions between releases (remote catalog) | Yes | No. The built-in list works |
| `<name>.envkit.net` links | Yes | No. They need a key for our server |
| Usage statistics | On, can be turned off | Off, unless you set `ENVKIT_TELEMETRY_FORCE=1` |
| The partner's pages, deploying to a server, alerts for deployed sites, and the partner offer | Yes. The offer can be turned off | No |
| Ko-fi card | Loaded from our server | Not shown: it is loaded only while statistics are on |

**Not in this repository:**

- the partner's pages, deploying and its alerts. The places they plug into are here: `crates/envkit-core/src/extensions.rs` and `ui/src/extensions/slots.ts`;
- the signing keys and certificates, and the keys above;
- the release scripts: the signed Windows installer, the `.dmg` with Apple's check, the `.rpm`, and the upload. The one for the `.deb` is here;
- the servers: the share broker, the statistics server and the website.

[packaging/README.md](../packaging/README.md) says which files here only official releases use.

If you give your build to other people, two things apply. The licence, [GPL-3.0-only](../LICENSE), asks you to give them its source code too. And a changed version needs its own name and icon; an unchanged one keeps the name EnvKit Dev, and you say that it is not an official release. See [TRADEMARK.md](../TRADEMARK.md).

## When it fails

| Message | Reason and fix |
|---|---|
| `lockfile had changes, but lockfile is frozen` | `package.json` and `bun.lock` differ. Undo your change, or run `bun install` if you meant to add a package |
| cargo stops and names `Cargo.lock` and `--locked` | The same for Rust. There are two lock files: the root one and `desktop/Cargo.lock` |
| ``linker `link.exe` not found`` (Windows) | The Visual Studio C++ tools are missing. Install them and open a new terminal |
| `webkit2gtk-4.1` or another library not found by `pkg-config` (Linux) | Install the packages above. Older systems that only have `webkit2gtk-4.0` cannot build EnvKit |
| Tauri says `frontendDist` or `../dist/ui` does not exist | Run `bun run build` once |
| `bun` not found while `build.mjs` runs | The script starts `bun` itself, so it must be on your PATH |
| `another envkitd already runs for …` | An engine still uses this data folder. Quit EnvKit from the tray |
| The window opens but stays empty in development mode | Vite is not running on port 5199, or `TAURI_CONFIG` was not set when the window was compiled |
| `No space left on device` | `cargo clean`, and `cargo clean` again in `desktop` |

Still stuck? Open an issue with your system, the versions from the first table and the last 30 lines of the output.

## What was tried

| Commands | Windows | macOS | Linux |
|---|---|---|---|
| `node packaging/build.mjs` | Built, December 2026 | Built, December 2026 (macOS 27, Apple Silicon) | Built, December 2026 (Ubuntu 24.04) |
| Installing and using that installer | Installs into a folder and an entry of its own, next to an installed EnvKit, and changed nothing else (Windows Server 2022, December 2026). First start, every page, Quit and uninstall worked, without installing a server or adding a site. Uninstalling keeps the data folder | Not tried | The AppImage starts on an Ubuntu 24.04 without the build packages, and served a PHP site on ports 80 and 443 |
| Type check and UI tests | Passed | Passed (macOS 27, December 2026) | Passed, with Chrome for `mail-frame.browser.test.ts` |
| Rust tests, as in CI | Passed | Passed with the fix of [#301](https://github.com/Env-Kit/envkit/pull/301) (macOS 27, December 2026). Without nginx, PHP and the others, so the tests that need them were skipped | Passed |
| The same with `ENVKIT_REQUIRE_TOOLS=1` and all servers | Not tried on this code | Not tried | Not tried |
| End-to-end tests of the engine | Passed | Not tried | Passed on code a few commits older, except Typesense, which does not run in Docker Desktop. The SSH tests passed on this code |
| `cargo clippy … -D warnings` | Passed | Passed (macOS 27, December 2026) | Passed |
| Development mode as written here | Works: window, engine, a change in a `.tsx` file. With other ports than 8080 and 8443: nginx, Apache, Caddy, FrankenPHP, and PHP, Laravel, WordPress and Vite sites | Not tried | Works: window, engine, a change in a `.tsx` file, a static and a PHP site |

The Linux results are from Ubuntu 24.04 in a Docker container with a virtual screen. There, `sudo` stood in for the administrator prompt (`pkexec`), and Quit was called without clicking the tray icon, because a virtual screen has none. In both columns, tests without their program were skipped and count as passed. The macOS app was looked into, but not started. The error table comes from the scripts and the usual messages of the tools; not every error was reproduced.

If something here is wrong, please open an issue.
