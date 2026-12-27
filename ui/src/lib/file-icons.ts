/**
 * Which Material Icon Theme icon a remote file or folder gets (the SFTP panel, the file editor's
 * tab). The SVGs are a curated subset in assets/file-icons (MIT, see LICENSE.txt there); every
 * name returned here is one of them. Special file names win over the extension, `.blade.php`
 * and the like over their last extension.
 */

const EXT: Record<string, string> = {};
const ext = (icon: string, list: string) => {
  for (const e of list.split(' ')) EXT[e] = icon;
};
ext('php', 'php php3 php4 php5 php7 php8 phtml phar inc');
ext('javascript', 'js mjs cjs');
ext('typescript', 'ts mts cts');
ext('react', 'jsx');
ext('react_ts', 'tsx');
ext('json', 'json jsonc json5 map webmanifest');
ext('html', 'html htm xhtml');
ext('css', 'css');
ext('sass', 'scss sass');
ext('less', 'less');
ext('markdown', 'md markdown mdx');
ext('python', 'py pyw pyi');
ext('go', 'go');
ext('rust', 'rs');
ext('java', 'java class');
ext('kotlin', 'kt kts');
ext('ruby', 'rb erb gemspec');
ext('c', 'c h');
ext('cpp', 'cpp cc cxx hpp hh hxx');
ext('csharp', 'cs csx');
ext('swift', 'swift');
ext('console', 'sh bash zsh fish ksh bat cmd');
ext('powershell', 'ps1 psm1 psd1');
ext('yaml', 'yml yaml');
ext('toml', 'toml');
ext('tune', 'env');
ext('settings', 'conf cnf cfg ini properties service timer socket neon');
ext('lock', 'lock');
ext('database', 'sql sqlite db sqlite3 dump');
ext('log', 'log');
ext('document', 'txt text rst');
ext('image', 'png jpg jpeg gif webp avif bmp tif tiff ico heic');
ext('svg', 'svg');
ext('video', 'mp4 mov webm mkv avi m4v');
ext('audio', 'mp3 wav ogg flac m4a aac opus');
ext('zip', 'zip tar gz tgz bz2 xz zst 7z rar deb rpm jar war br');
ext('pdf', 'pdf');
ext('font', 'ttf otf woff woff2 eot');
ext('key', 'pem key pub p12 pfx gpg asc');
ext('certificate', 'crt cer csr der');
ext('xml', 'xml xsd xsl plist');
ext('table', 'csv tsv xls xlsx ods');
ext('vue', 'vue');
ext('svelte', 'svelte');
ext('twig', 'twig');
ext('graphql', 'graphql gql');
ext('exe', 'exe dll so dylib bin msi');

const NAMES: Record<string, string> = {
  'package.json': 'nodejs',
  'package-lock.json': 'nodejs',
  '.npmrc': 'npm',
  'yarn.lock': 'yarn',
  '.yarnrc': 'yarn',
  '.yarnrc.yml': 'yarn',
  'composer.json': 'php_elephant',
  'composer.lock': 'php_elephant',
  artisan: 'laravel',
  dockerfile: 'docker',
  'docker-compose.yml': 'docker',
  'docker-compose.yaml': 'docker',
  'compose.yml': 'docker',
  'compose.yaml': 'docker',
  '.dockerignore': 'docker',
  '.gitignore': 'git',
  '.gitattributes': 'git',
  '.gitmodules': 'git',
  '.gitkeep': 'git',
  'nginx.conf': 'nginx',
  '.htaccess': 'settings',
  '.htpasswd': 'key',
  authorized_keys: 'key',
  known_hosts: 'key',
  id_rsa: 'key',
  id_ed25519: 'key',
  id_ecdsa: 'key',
  readme: 'readme',
  'readme.md': 'readme',
  'readme.txt': 'readme',
  license: 'license',
  'license.md': 'license',
  'license.txt': 'license',
  changelog: 'changelog',
  'changelog.md': 'changelog',
  makefile: 'makefile',
  '.editorconfig': 'editorconfig',
  'robots.txt': 'robots',
  'favicon.ico': 'favicon',
  'tsconfig.json': 'tsconfig',
  'jsconfig.json': 'tsconfig',
  'phpunit.xml': 'phpunit',
  'phpunit.xml.dist': 'phpunit',
  '.prettierrc': 'prettier',
  '.prettierignore': 'prettier',
  '.eslintrc': 'eslint',
  '.eslintignore': 'eslint',
  '.bashrc': 'console',
  '.profile': 'console',
  '.bash_profile': 'console',
  '.zshrc': 'console',
  '.bash_history': 'console',
  '.nvmrc': 'nodejs',
  '.node-version': 'nodejs',
};

/** Name prefixes (config files with many spellings: vite.config.ts, tailwind.config.cjs …). */
const PREFIXES: [string, string][] = [
  ['vite.config.', 'vite'],
  ['vitest.config.', 'vite'],
  ['tailwind.config.', 'tailwindcss'],
  ['eslint.config.', 'eslint'],
  ['.eslintrc.', 'eslint'],
  ['prettier.config.', 'prettier'],
  ['.prettierrc.', 'prettier'],
  ['tsconfig.', 'tsconfig'],
  ['.env', 'tune'],
  ['dockerfile.', 'docker'],
  ['docker-compose.', 'docker'],
];

const FOLDERS: Record<string, string> = {};
const folder = (icon: string, list: string) => {
  for (const n of list.split(' ')) FOLDERS[n] = icon;
};
folder('src', 'src source sources');
folder('config', 'config configs conf cfg configuration settings etc');
folder('public', 'public public_html htdocs www html web static');
folder('node', 'node_modules');
folder('git', '.git');
folder('github', '.github');
folder('log', 'log logs');
folder('app', 'app apps application');
folder('resource', 'resources res assets');
folder('database', 'database databases db data migrations sql');
folder('test', 'test tests spec specs __tests__ e2e');
folder('images', 'images image img imgs icons pictures photos media');
folder('docker', 'docker .docker');
folder('routes', 'routes route routing');
folder('views', 'views view pages templates_c');
folder('dist', 'dist build out release releases');
folder('scripts', 'scripts script bin sbin');
folder('home', 'home');
folder('root', 'root');
folder('temp', 'tmp temp cache .cache');
folder('lib', 'lib libs library vendor packages');
folder('css', 'css styles style stylesheets');
folder('javascript', 'js javascript');
folder('include', 'include includes inc');
folder('keys', '.ssh ssh keys certs certificates ssl .gnupg');
folder('upload', 'upload uploads');
folder('backup', 'backup backups bak');
folder('environment', '.env env envs environment environments');
folder('components', 'components component widgets');
folder('controller', 'controllers controller http');
folder('api', 'api apis');
folder('plugin', 'plugins plugin extensions');
folder('theme', 'themes theme');
folder('vscode', '.vscode');
folder('wordpress', 'wp-content wp-admin wp-includes');
folder('private', 'private secret secrets storage');

/** The icon of a folder (`open`: the expanded one). */
export function folderIconName(name: string, open = false): string {
  const hit = FOLDERS[name.toLowerCase()];
  const base = hit ? `folder-${hit}` : 'folder';
  return open ? `${base}-open` : base;
}

/** The icon of a file by its name. */
export function fileIconName(name: string): string {
  const n = name.toLowerCase();
  if (NAMES[n]) return NAMES[n];
  if (n.endsWith('.blade.php')) return 'laravel';
  if (n.endsWith('.d.ts')) return 'typescript';
  for (const [p, icon] of PREFIXES) if (n.startsWith(p)) return icon;
  const dot = n.lastIndexOf('.');
  if (dot > 0) {
    const hit = EXT[n.slice(dot + 1)];
    if (hit) return hit;
  }
  if (dot === 0) return 'settings';
  return 'file';
}

/** The icon of a listing entry (a link to a folder looks like a folder). */
export function entryIconName(e: { name: string; kind: 'dir' | 'file' | 'link'; targetDir?: boolean | null }, open = false): string {
  if (e.kind === 'dir' || (e.kind === 'link' && e.targetDir === true)) return folderIconName(e.name, open);
  return fileIconName(e.name);
}

/** The editor's language for a file (CodeMirror), or null for plain text. */
export type EditorLang = 'php' | 'javascript' | 'typescript' | 'jsx' | 'tsx' | 'json' | 'html' | 'css' | 'python' | 'yaml' | 'xml' | 'sql' | 'shell' | 'nginx' | 'ini' | 'dotenv' | 'dockerfile' | 'rust' | 'go' | 'java' | 'cpp' | null;

const LANG_BY_ICON: Record<string, EditorLang> = {
  php: 'php',
  laravel: 'php',
  javascript: 'javascript',
  typescript: 'typescript',
  react: 'jsx',
  react_ts: 'tsx',
  json: 'json',
  nodejs: 'json',
  php_elephant: 'json',
  tsconfig: 'json',
  html: 'html',
  vue: 'html',
  svelte: 'html',
  twig: 'html',
  css: 'css',
  sass: 'css',
  less: 'css',
  python: 'python',
  yaml: 'yaml',
  xml: 'xml',
  svg: 'xml',
  phpunit: 'xml',
  database: 'sql',
  console: 'shell',
  makefile: 'shell',
  nginx: 'nginx',
  settings: 'ini',
  toml: 'ini',
  editorconfig: 'ini',
  git: 'ini',
  tune: 'dotenv',
  docker: 'dockerfile',
  rust: 'rust',
  go: 'go',
  java: 'java',
  kotlin: 'java',
  c: 'cpp',
  cpp: 'cpp',
  csharp: 'cpp',
};

export function editorLang(name: string): EditorLang {
  const n = name.toLowerCase();
  if (n === 'artisan') return 'php';
  if (n.endsWith('.json') || n === '.prettierrc' || n === '.eslintrc') return 'json';
  if (n.startsWith('vite.config.') || n.startsWith('tailwind.config.') || n.startsWith('eslint.config.') || n.startsWith('prettier.config.')) return n.endsWith('.ts') || n.endsWith('.mts') ? 'typescript' : 'javascript';
  if (/\.(conf|vhost)$/.test(n) && (n.includes('nginx') || n.includes('site'))) return 'nginx';
  return LANG_BY_ICON[fileIconName(name)] ?? null;
}

/** Images the editor previews instead of showing as text (SVG opens as text: it is code). */
export function isPreviewImage(name: string): boolean {
  return /\.(png|jpe?g|gif|webp|avif|bmp|ico)$/i.test(name);
}

export function imageMime(name: string): string {
  const e = name.toLowerCase().split('.').pop() ?? '';
  return e === 'jpg' || e === 'jpeg' ? 'image/jpeg' : e === 'ico' ? 'image/x-icon' : `image/${e}`;
}
