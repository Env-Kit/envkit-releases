import { readdirSync } from 'node:fs';
import { join } from 'node:path';
import { describe, expect, it } from 'vitest';
import { editorLang, entryIconName, fileIconName, folderIconName, isPreviewImage } from '../file-icons';
import { tabTitle, tabsToClose } from '../ssh';

const bundled = new Set(
  readdirSync(join(__dirname, '..', '..', 'assets', 'file-icons'))
    .filter((f) => f.endsWith('.svg'))
    .map((f) => f.slice(0, -4)),
);

describe('file icons (Material Icon Theme subset)', () => {
  it('picks by special name first, then compound and plain extensions', () => {
    expect(fileIconName('package.json')).toBe('nodejs');
    expect(fileIconName('composer.json')).toBe('php_elephant');
    expect(fileIconName('Dockerfile')).toBe('docker');
    expect(fileIconName('welcome.blade.php')).toBe('laravel');
    expect(fileIconName('index.php')).toBe('php');
    expect(fileIconName('App.tsx')).toBe('react_ts');
    expect(fileIconName('.env.production')).toBe('tune');
    expect(fileIconName('vite.config.mts')).toBe('vite');
    expect(fileIconName('backup.tar.gz')).toBe('zip');
    expect(fileIconName('README.md')).toBe('readme');
    expect(fileIconName('.bashrc')).toBe('console');
    expect(fileIconName('.something')).toBe('settings');
    expect(fileIconName('binary-without-ext')).toBe('file');
  });

  it('gives known folders their own icon, open and closed', () => {
    expect(folderIconName('node_modules')).toBe('folder-node');
    expect(folderIconName('.ssh', true)).toBe('folder-keys-open');
    expect(folderIconName('whatever')).toBe('folder');
    expect(entryIconName({ name: 'public', kind: 'link', targetDir: true })).toBe('folder-public');
    expect(entryIconName({ name: 'public', kind: 'link', targetDir: false })).toBe('file');
  });

  it('only ever names an icon that is bundled', () => {
    const names = ['a.php', 'a.js', 'a.ts', 'a.jsx', 'a.tsx', 'a.json', 'a.html', 'a.css', 'a.scss', 'a.md', 'a.py', 'a.go', 'a.rs', 'a.java', 'a.rb', 'a.sh', 'a.yml', 'a.toml', '.env', 'a.lock', 'Dockerfile', '.gitignore', 'nginx.conf', 'a.sql', 'a.log', 'a.txt', 'a.png', 'a.mp4', 'a.mp3', 'a.zip', 'a.pdf', 'a.woff2', 'a.svg', 'a.pem', 'a.crt', 'a.xml', 'a.csv', 'a.vue', 'a.svelte', 'a.blade.php', 'composer.lock', 'package.json', 'README', 'LICENSE', 'Makefile', 'tsconfig.json', 'phpunit.xml', 'robots.txt', 'favicon.ico', 'a.exe', 'a.twig', 'a.ps1'];
    for (const n of names) expect(bundled.has(fileIconName(n)), n).toBe(true);
    for (const f of ['src', 'config', 'public', 'node_modules', '.git', 'logs', 'app', 'resources', 'database', 'tests', 'images', 'routes', 'views', 'dist', 'bin', 'tmp', 'vendor', 'css', 'js', '.ssh', 'uploads', 'backups', 'storage', 'wp-content', 'other']) {
      expect(bundled.has(folderIconName(f)), f).toBe(true);
      expect(bundled.has(folderIconName(f, true)), `${f} open`).toBe(true);
    }
    expect(bundled.has('file')).toBe(true);
  });

  it('chooses the editor language and what is previewed as an image', () => {
    expect(editorLang('index.php')).toBe('php');
    expect(editorLang('welcome.blade.php')).toBe('php');
    expect(editorLang('vite.config.ts')).toBe('typescript');
    expect(editorLang('Dockerfile')).toBe('dockerfile');
    expect(editorLang('config.yml')).toBe('yaml');
    expect(editorLang('.env')).toBe('dotenv');
    expect(editorLang('notes.txt')).toBeNull();
    expect(isPreviewImage('logo.PNG')).toBe(true);
    expect(isPreviewImage('logo.svg')).toBe(false);
  });
});

describe('ssh tab strip helpers', () => {
  it('names a tab by the user, else by its session', () => {
    expect(tabTitle({ titles: { t2: 'prod db' } }, { tab: 't2', name: 'web-1' })).toBe('prod db');
    expect(tabTitle({ titles: {} }, { tab: 't1', name: 'web-1' })).toBe('web-1');
  });

  it('closes the others, or the tabs to the right', () => {
    expect(tabsToClose(['a', 'b', 'c', 'd'], 'b', 'others')).toEqual(['a', 'c', 'd']);
    expect(tabsToClose(['a', 'b', 'c', 'd'], 'b', 'right')).toEqual(['c', 'd']);
    expect(tabsToClose(['a', 'b'], 'b', 'right')).toEqual([]);
    expect(tabsToClose(['a'], 'x', 'others')).toEqual([]);
  });
});
