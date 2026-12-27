// Builds EnvKit Dev, unsigned, for the system it runs on, into dist/installers.
//
//   node packaging/build.mjs            Windows: setup.exe   macOS: EnvKit Dev.app   Linux: AppImage
//
// This is the same app as the official release without our keys: not signed, no official updates,
// no <name>.envkit.net links. It has its own name, app id and data folder, so it can be installed next
// to the official EnvKit. docs/decisions/0003-official-build.md says what the official build adds.
import { execFileSync } from 'node:child_process';
import { cpSync, mkdirSync, readdirSync, readFileSync, rmSync, statSync, writeFileSync } from 'node:fs';
import path from 'node:path';

const root = path.resolve(import.meta.dirname, '..');
const target = path.resolve(root, process.env.CARGO_TARGET_DIR ?? 'target');
const out = path.join(root, 'dist/installers');
const env = { ...process.env, CARGO_TARGET_DIR: target };
// The settings that make a build official or change its name. This script never makes an official one.
for (const name of ['ENVKIT_OFFICIAL', 'ENVKIT_APP_SECRET', 'ENVKIT_UPDATER_PUBKEY', 'ENVKIT_UPDATER_PUBKEY_NEXT', 'TAURI_CONFIG']) delete env[name];
env.ENVKIT_EXTENSIONS = 'none'; // the pages of an extension need the engine's part of it, which this script does not build
const windows = process.platform === 'win32';
const exe = windows ? '.exe' : '';

function run(command, args, cwd = root) {
  console.log(`> ${command} ${args.join(' ')}`);
  execFileSync(command, args, { cwd, env, stdio: 'inherit' });
}
/** The newest file in `dir` that ends with `suffix`. */
function newest(dir, suffix) {
  const found = readdirSync(dir).filter((f) => f.endsWith(suffix)).map((f) => path.join(dir, f));
  if (!found.length) throw new Error(`no *${suffix} in ${dir}`);
  return found.sort((a, b) => statSync(b).mtimeMs - statSync(a).mtimeMs)[0];
}

// Our licence and the licences of the work of others travel with every installer: the config files name both
// as `resources`, and Tauri stops when one is missing. This script writes the second one.
/** Tauri's own config file `source` with `change` applied, written for this build only. */
function tauriConfig(source, change) {
  const config = JSON.parse(readFileSync(path.join(root, source), 'utf8'));
  // "EnvKit" as publisher means our signed release: Windows shows it in the list of installed apps.
  config.bundle.publisher = productName;
  change?.(config);
  const file = path.join(target, path.basename(source));
  writeFileSync(file, JSON.stringify(config, null, 2));
  return file;
}
/** Every program says in a fixed text whose build it is. Ours must say "dev", or it would take over an installed EnvKit. */
function checkIdentity(...files) {
  for (const file of files) {
    const bytes = readFileSync(file);
    if (bytes.includes('envkit-identity:official') || !bytes.includes('envkit-identity:dev')) throw new Error(`${file} is not built as EnvKit Dev`);
  }
}

// Checked before the long build too: with the official name the installer would replace an installed EnvKit.
const { productName, identifier } = JSON.parse(readFileSync(path.join(root, 'desktop/tauri.conf.json'), 'utf8'));
if (productName !== 'EnvKit Dev' || identifier !== 'com.envkit.dev') throw new Error(`desktop/tauri.conf.json must name EnvKit Dev, not ${productName} (${identifier})`);

const version = /^version = "(.*)"/m.exec(readFileSync(path.join(root, 'Cargo.toml'), 'utf8'))[1];
const triple = /host: (\S+)/.exec(execFileSync('rustc', ['-vV'], { env }).toString())[1];
const release = path.join(target, 'release');
mkdirSync(out, { recursive: true });

run(process.execPath, [path.join(root, 'node_modules/vite/bin/vite.js'), 'build']);
run(process.execPath, [path.join(root, 'scripts/third-party-notices.mjs'), '--texts', path.join(root, 'dist/THIRD_PARTY_LICENSES.txt')]);
run('cargo', ['build', '--release', '--locked', '-p', 'envkitd', '--bin', 'envkitd', '--bin', 'envkit', '--bin', 'envkit-mcp']);
run('cargo', ['build', '--release', '--locked', '-p', 'envkit-helper']);

// --bun: under a Node whose program isn't called `node` (a wrapper script), the Tauri CLI misreads its arguments.
const tauri = (args) => run('bun', ['x', '--bun', '@tauri-apps/cli@2.12.4', 'build', '--ci', ...args], path.join(root, 'desktop'));

// The programs that travel with the window, under the names the engine looks for: next to a window the
// command line is envkit-cli on Windows and macOS.
const linux = process.platform === 'linux';
const programs = { envkitd: 'envkitd', envkit: linux ? 'envkit' : 'envkit-cli', 'envkit-mcp': 'envkit-mcp', 'envkit-helper': 'envkit-helper' };
const side = path.join(root, 'desktop/binaries');
rmSync(side, { recursive: true, force: true });
mkdirSync(side, { recursive: true });
for (const [name, installed] of Object.entries(programs)) cpSync(path.join(release, name + exe), path.join(side, `${installed}-${triple}${exe}`));

// Not "EnvKit": an older installed EnvKit takes a login item that starts EnvKit.exe under another name
// for one of its own old versions, and removes it.
const mainBinary = linux ? 'envkit-shell' : 'EnvKitDev';
const built = [path.join(release, `envkitd${exe}`), path.join(release, mainBinary + exe)];

if (windows) {
  // Without packaging/windows/hooks.nsh: those steps stop and replace the installed EnvKit.
  const file = tauriConfig('packaging/windows/tauri.nsis.conf.json', (config) => {
    config.mainBinaryName = mainBinary;
    config.bundle.externalBin = Object.values(programs).map((p) => `binaries/${p}`);
  });
  tauri(['--no-sign', '--config', file]);
  checkIdentity(...built);
  cpSync(newest(path.join(release, 'bundle/nsis'), '-setup.exe'), path.join(out, `EnvKit-Dev-Setup-${version}-unsigned.exe`));
} else if (linux) {
  // An AppImage, because a .deb would use the names and folders of the official package.
  tauri(['--bundles', 'appimage', '--config', tauriConfig('packaging/linux/tauri.appimage.conf.json')]);
  checkIdentity(...built);
  cpSync(newest(path.join(release, 'bundle/appimage'), '.AppImage'), path.join(out, `EnvKit-Dev-${version}-${process.arch === 'arm64' ? 'aarch64' : 'x86_64'}.AppImage`));
} else {
  const file = tauriConfig('packaging/macos/tauri.bundle.json', (config) => {
    config.mainBinaryName = mainBinary;
  });
  tauri(['--no-sign', '--bundles', 'app', '--config', file]);
  checkIdentity(...built);
  const app = path.join(out, `${productName}.app`);
  rmSync(app, { recursive: true, force: true });
  // A copy, not a rename: CARGO_TARGET_DIR can be on another disk.
  cpSync(path.join(release, `bundle/macos/${productName}.app`), app, { recursive: true, verbatimSymlinks: true });
  // Apple Silicon starts only signed programs; "-" signs for this computer, without an identity.
  run('codesign', ['--force', '--deep', '--sign', '-', '--entitlements', path.join(root, 'packaging/macos/entitlements.mac.plist'), app]);
}
console.log(`\nIn ${out}:\n${readdirSync(out).map((f) => `  ${f}`).join('\n')}`);
