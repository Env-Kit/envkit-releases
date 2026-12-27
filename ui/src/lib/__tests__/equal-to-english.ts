/**
 * Texts that may read the same in a translation as in English, decided one by one: names of
 * programs, commands, technical terms the language really uses, and words both languages share.
 * equal-to-english.test.ts fails for any other text that equals the English one, so a string that
 * was only copied over is noticed. Translate it, or add it here when it is right as it is.
 */
export const SAME_EVERYWHERE: readonly string[] = [
  ' (pid {{pid}})', '--backoff=60,120,180 --max-time=3600 --rest=0', '.env', '{{ms}} ms', '{{value}} CPU',
  'anonymous', 'Bucket (AWS_BUCKET)', 'Bun', 'Bun (bun run --bun)', 'Claude Desktop (claude_desktop_config.json)',
  'Cloudflare Quick Tunnel', 'Cmder + Clink', 'Composer', 'composer install', 'CPU', 'Cron', 'Deno',
  'Deno (deno task)', 'Dump', 'Env', 'EnvKit Share', 'Fetch', 'FrankenPHP', 'FTP / FTPS', 'FTPS', 'Git',
  'GitHub CLI (gh)', 'Go', 'Gzip', 'Horizon', 'Host', 'HTML', 'HTTP', 'HTTP {{http}} · HTTPS {{https}}',
  'HTTPS (*.test)', 'httpd, .htaccess, PHP-FPM', 'Java', 'JavaScript', 'Laravel', 'Laravel (Go)', 'Laravel (Rust)',
  'Laravel / PHP', 'Laravel Boost', 'Laravel CLI', 'laravel new', 'LTS', 'Mailpit', 'MySQL / MariaDB',
  'Node (.nvmrc)', 'Node / Next.js', 'Node: {{value}}', 'Node.js', 'Node.js (npm / pnpm / yarn)', 'Node.js (nvm)',
  'npm install', 'Octane', 'PHP', 'PHP {{version}}', 'PHP-FPM', 'PHP: {{value}}', 'php.ini', 'PID', 'PIE',
  'PostgreSQL', 'Pull', 'Push', 'Python', 'QA', 'React, Vite, Express', 'Regex', 'Reverb', 'Reverb (WebSockets)',
  'RoadRunner', 'Rust', 'Sendfile', 'SILO', 'SQLite', 'Statamic CLI', 'storage:link', 'STRIPE_SECRET', 'Swoole',
  'Symfony', 'Tinker', 'TLD: .{{value}}', 'URI', 'URL', 'Vite', 'Windows Terminal', 'WordPress', 'WP-CLI',
];

export const SAME_IN: Record<string, readonly string[]> = {
  ar: [
    'InnoDB buffer pool',
  ],
  de: [
    '{{n}} CVEs', '{{name}}: {{size}}, {{cpu}} CPU, {{processes}}', '← Sites', 'Alias', 'App', 'App (Go)',
    'App (Rust)', 'Aurora', 'Auto', 'Backups', 'Beta', 'Bindings', 'Blueprint', 'Blueprints', 'Bot', 'Bots', 'Branch',
    'Browser', 'bucket-name', 'Build', 'Build (cargo)', 'Build (go build)', 'Cache', 'Client', 'Code', 'Collection',
    'Community', 'Computer', 'Dashboard', 'DB {{db}}', 'DB: {{list}}', 'Debug', 'Details', 'Details: {{message}}',
    'Diagnose', 'Domain', 'Dumps', 'Dumps: {{count}}', 'Editor', 'Event', 'Extra', 'Feedback', 'Filter',
    'Filter (JSON)', 'Framework', 'Git & GitHub CLI', 'Gold', 'Handler', 'Hostname', 'Import', 'Info', 'Job',
    'Keepalive (s)', 'Laragon & WampServer', 'Link', 'Live', 'Logs', 'Mail', 'Mail (Mailpit)', 'Monitor', 'Mono',
    'Name', 'Name (A–Z)', 'Name (optional)', 'Optional', 'Passphrase', 'Port', 'Ports', 'Queue', 'Queue(s)',
    'Referrer', 'Region', 'Rewrites', 'Rose', 'Runtime', 'Rust & Go', 'Scheduler', 'Score', 'Secrets', 'Server',
    'Service', 'Services', 'Site', 'Sites', 'Sites: {{value}}', 'Sleep (s)', 'Snapshots', 'Snippets', 'Snippets…',
    'Stack', 'Staging', 'Status', 'Subdomain', 'System', 'Terminal', 'Text', 'Timeout (s)', 'Token', 'Tools',
    'Update', 'Updates', 'Version', 'View', 'Website', 'Workers',
  ],
  es: [
    '{{n}} min', 'Alias', 'App', 'App (Go)', 'App (Rust)', 'Aurora', 'Auto', 'Beta', 'Bindings', 'Blueprint',
    'Blueprints', 'Bot', 'Bots', 'Color', 'Debug', 'Django, Flask, scripts', 'Document root', 'Dumps',
    'Dumps: {{count}}', 'Editor', 'Endpoint', 'Error', 'Extra', 'Framework', 'General', 'Hostname', 'Info',
    'Keepalive (s)', 'local', 'Local', 'Local .{{tld}}', 'Logs', 'Monitor', 'Mono', 'no', 'Runtime', 'Scheduler',
    'Script', 'Scripts', 'Stack', 'Staging', 'Starter kit', 'Terminal', 'Token', 'worker', 'Workers',
  ],
  fa: [
    'Collation', 'InnoDB buffer pool', 'new-branch-name', 'Stage', 'Unstage',
  ],
  id: [
    '{{n}} db', 'Access key', 'AI', 'Alias', 'Aurora', 'Beta', 'Binary', 'Blueprint', 'Bot', 'Branch', 'Browser',
    'Build', 'Build (cargo)', 'Build (go build)', 'Build tools', 'Build tools ({{name}})', 'Cache', 'Clone',
    'Collation', 'Commit', 'Commit & push', 'Database', 'Database: {{value}}', 'DB {{db}}', 'DB: {{list}}', 'Debug',
    'default', 'Default', 'Default (Node {{version}})', 'Dev server',
    'Dev server (Node / React / Next.js / Angular / Vite)', 'Disk', 'Document root', 'Domain', 'Drive', 'Drop',
    'Drop {{count}}', 'Edit', 'Edit {{name}}', 'Editor', 'Email', 'Endpoint', 'Environment', 'Environment (PATH)',
    'Environment Path', 'Error', 'Event', 'Field', 'File', 'Filter', 'Filter (JSON)', 'Folder', 'Folder: {{folder}}',
    'Framework', 'Git & GitHub CLI', 'Handler', 'hit', 'Hostname', 'Info', 'Job', 'Laragon & WampServer',
    'Laravel installer', 'Level', 'Live', 'Live reload', 'miss', 'Model', 'Monitor', 'Mono', 'Output',
    'Output: {{name}}', 'Password', 'path', 'Path', 'Port', 'port {{port}}', 'Query', 'Queue', 'Queue & scheduler',
    'Queue worker', 'Region', 'Remote', 'Request', 'Reverse proxy', 'role', 'Runtime', 'Rust & Go', 'Scheduler',
    'Script', 'Secret key', 'Server', 'Stack', 'Stack trace', 'Stage', 'Staged', 'Staging', 'Starter kit', 'Status',
    'Subdomain', 'Terminal', 'Token', 'Tools', 'Unstage', 'Update', 'User agent', 'via {{name}}', 'via {{provider}}',
    'View', 'Web server', 'Windows Credential Manager', 'worker',
  ],
  ru: [
    'Email', 'Rewrites', 'User agent',
  ],
};

const flat = (o: object, at = ''): [string, string][] =>
  Object.entries(o).flatMap(([k, v]) => (v && typeof v === 'object' ? flat(v as object, `${at}${k}.`) : [[at + k, String(v)] as [string, string]]));

/** Placeholders and tags aside, there is a word in it: "{{a}} / {{b}}" has nothing to translate. */
const hasWord = (text: string) => /\p{L}{2}/u.test(text.replace(/\{\{.*?\}\}|<[^>]*>/g, ''));

/** The texts of a translation that equal their English one. */
export function sameAsEnglish(en: object, translation: object): [string, string][] {
  const english = new Map(flat(en));
  return flat(translation).filter(([key, text]) => {
    // A plural form English doesn't have is compared with English's `_other`.
    const source = english.get(key) ?? english.get(key.replace(/_(zero|one|two|few|many)$/, '_other'));
    return source === text && hasWord(text);
  });
}
