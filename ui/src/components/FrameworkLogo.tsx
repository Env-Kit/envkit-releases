import {
  siAngular,
  siCakephp,
  siCodeigniter,
  siDrupal,
  siJoomla,
  siProcesswire,
  siYii,
  siDjango,
  siHtml5,
  siLaravel,
  siLivewire,
  siNextdotjs,
  siNuxt,
  siNodedotjs,
  siPhp,
  siPython,
  siReact,
  siSvelte,
  siSymfony,
  siVite,
  siVuedotjs,
  siWordpress,
  siTraefikproxy,
  siStatamic,
  siRust,
  siGo,
  siPhpbb,
} from 'simple-icons';
import type { SimpleIcon } from 'simple-icons';
import { cn } from '@/lib/utils';
import cakephpLogo from '@/assets/stack-logos/cakephp.svg';
import codeigniterLogo from '@/assets/stack-logos/codeigniter.svg';
import drupalLogo from '@/assets/stack-logos/drupal.svg';
import flarumLogo from '@/assets/stack-logos/flarum.svg';
import hydeLogo from '@/assets/stack-logos/hyde.svg';
import joomlaLogo from '@/assets/stack-logos/joomla.svg';
import symfonyLogo from '@/assets/stack-logos/symfony.svg';
import yiiLogo from '@/assets/stack-logos/yii.svg';

/**
 * Full-colour official marks (bundled SVG files) for stacks whose real logo is
 * multi-colour — simple-icons only ships single-colour silhouettes. Rendered
 * as <img> so the artwork stays exactly as published.
 */
const IMAGE_LOGOS: Partial<Record<FrameworkLogoId, string>> = {
  codeigniter: codeigniterLogo,
  cakephp: cakephpLogo,
  drupal: drupalLogo,
  flarum: flarumLogo,
  hyde: hydeLogo,
  joomla: joomlaLogo,
  symfony: symfonyLogo,
  yii: yiiLogo,
};

/** Framework / stack ids used for site cards, filters, and menus. */
export type FrameworkLogoId =
  | 'laravel'
  | 'wordpress'
  | 'generic'
  | 'php'
  | 'nextjs'
  | 'nuxtjs'
  | 'vite'
  | 'react'
  | 'angular'
  | 'node'
  | 'python'
  | 'django'
  | 'symfony'
  | 'vue'
  | 'livewire'
  | 'svelte'
  | 'proxy'
  | 'codeigniter'
  | 'cakephp'
  | 'yii'
  | 'drupal'
  | 'joomla'
  | 'processwire'
  | 'slim'
  | 'statamic'
  | 'rust'
  | 'go'
  | 'flarum'
  | 'hyde'
  | 'phpbb';

const ICONS: Record<FrameworkLogoId, SimpleIcon> = {
  laravel: siLaravel,
  wordpress: siWordpress,
  generic: siHtml5,
  php: siPhp,
  nextjs: siNextdotjs,
  nuxtjs: siNuxt,
  vite: siVite,
  react: siReact,
  angular: siAngular,
  node: siNodedotjs,
  python: siPython,
  django: siDjango,
  symfony: siSymfony,
  vue: siVuedotjs,
  livewire: siLivewire,
  svelte: siSvelte,
  proxy: siTraefikproxy,
  codeigniter: siCodeigniter,
  cakephp: siCakephp,
  yii: siYii,
  drupal: siDrupal,
  joomla: siJoomla,
  processwire: siProcesswire,
  slim: siPhp,
  statamic: siStatamic,
  rust: siRust,
  go: siGo,
  // Drawn from IMAGE_LOGOS (Flarum has no simple-icons mark).
  flarum: siPhp,
  // HydePHP's own logo, unchanged (github.com/hydephp/logo).
  hyde: siPhp,
  phpbb: siPhpbb,
};

const TITLES: Record<FrameworkLogoId, string> = {
  laravel: 'Laravel',
  wordpress: 'WordPress',
  generic: 'Static',
  php: 'PHP',
  nextjs: 'Next.js',
  nuxtjs: 'Nuxt',
  vite: 'Vite',
  react: 'React',
  angular: 'Angular',
  node: 'Node.js',
  python: 'Python',
  django: 'Django',
  symfony: 'Symfony',
  vue: 'Vue',
  livewire: 'Livewire',
  svelte: 'Svelte',
  proxy: 'Reverse proxy',
  codeigniter: 'CodeIgniter',
  cakephp: 'CakePHP',
  yii: 'Yii',
  drupal: 'Drupal',
  joomla: 'Joomla',
  processwire: 'ProcessWire',
  slim: 'Slim',
  statamic: 'Statamic',
  rust: 'Rust',
  go: 'Go',
  flarum: 'Flarum',
  hyde: 'HydePHP',
  phpbb: 'phpBB',
};

/**
 * Brand marks too dark to read on a dark surface get a lighter shade of their own colour there
 * (a class: it beats the path's fill attribute). Django's #092E20 vanished on every dark tile.
 */
const DARK_FILL_CLASS: Partial<Record<FrameworkLogoId, string>> = {
  django: 'dark:fill-[#44b78b]',
  // Angular's own mark is near-black (#0F0F11); on dark it is the white version.
  angular: 'dark:fill-foreground',
};

export function FrameworkLogo({
  id,
  size = 24,
  className,
  title,
}: {
  id: string;
  size?: number;
  className?: string;
  title?: string;
}) {
  const key = id as FrameworkLogoId;
  const image = IMAGE_LOGOS[key];
  if (image) {
    return (
      <img
        src={image}
        width={size}
        height={size}
        alt={title ?? TITLES[key]}
        title={title ?? TITLES[key]}
        className={cn('shrink-0 object-contain', className)}
        draggable={false}
      />
    );
  }
  const icon = ICONS[key];
  if (!icon) {
    return (
      <span
        className={cn(
          'inline-flex shrink-0 items-center justify-center rounded-lg bg-surface/80 text-2xs font-bold uppercase text-text-muted',
          className,
        )}
        style={{ width: size, height: size }}
        aria-hidden
      >
        {id.slice(0, 2)}
      </span>
    );
  }

  return (
    <svg
      role="img"
      viewBox="0 0 24 24"
      width={size}
      height={size}
      className={cn('shrink-0', className)}
      aria-label={title ?? TITLES[key]}
    >
      <title>{title ?? TITLES[key]}</title>
      {/* Black marks (Next.js) follow the text colour so they read on dark surfaces. */}
      <path d={icon.path} fill={icon.hex === '000000' ? 'currentColor' : `#${icon.hex}`} className={DARK_FILL_CLASS[key]} />
    </svg>
  );
}
