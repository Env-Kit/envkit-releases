/**
 * PHP "stack" detected from a project folder — finer than `SiteFramework`.
 * `framework` decides HOW a site is served (laravel/wordpress rewrite, node
 * proxy, …) and is persisted; the stack is purely informational, derived on
 * every load from the folder (composer.json + well-known files), so the Sites
 * page can show "CodeIgniter 4" instead of a generic icon and remind the user
 * about the project's PHP requirement. Shared by engine + renderer (types only).
 */
export type PhpStackId =
  | 'codeigniter'
  | 'symfony'
  | 'cakephp'
  | 'yii'
  | 'drupal'
  | 'joomla'
  | 'processwire'
  | 'slim'
  | 'laravel'
  | 'statamic'
  | 'wordpress'
  /** Roots Bedrock: WordPress served from web/ (core in web/wp), configured by .env. */
  | 'bedrock'
  | 'php'
  | 'static';

export interface PhpStackInfo {
  id: PhpStackId;
  /** Human label, e.g. "CodeIgniter 4". */
  label: string;
  /** Framework major (or full) version when it could be read, e.g. "4". */
  version?: string;
  /** composer.json `require.php` constraint, e.g. "^8.1". */
  phpRequirement?: string;
}
