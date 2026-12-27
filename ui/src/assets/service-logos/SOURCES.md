# Service logos: sources and licences

The marks of the services EnvKit installs, bundled so the UI never fetches artwork at runtime.
They are trademarks of their owners and are used only to name the service. A licence below is
about the copyright of the drawing; it gives no right to the trademark. "No licence found" means
that the source was looked at on 2026-12-24 and names none for the file.

| File | Source | Licence written there |
|------|--------|-----------------------|
| apache, php, postgresql, nodejs, go, bun, deno, redis, mongodb, python, cloudflare, memcached (`.svg`) | [devicons/devicon](https://github.com/devicons/devicon) `icons/<name>/<name>-original(-wordmark).svg` | MIT |
| nginx.svg, meilisearch.svg | [gilbarbara/logos](https://github.com/gilbarbara/logos) `logos/*.svg` | CC0-1.0 |
| aws.svg, aws-dark.svg | gilbarbara/logos `logos/aws.svg`, unchanged; `aws-dark.svg` has its navy letters in white | CC0-1.0 |
| google-cloud.svg | gilbarbara/logos `logos/google-cloud.svg`, unchanged | CC0-1.0 |
| caddy.svg | [caddyserver/website](https://github.com/caddyserver/website) `src/resources/images/logo-light.svg`, viewBox cropped to the lock tile | No licence found: the repository has none. Caddy's README: "Caddy is a registered trademark of Stack Holdings GmbH" |
| frankenphp.svg | caddyserver/website `src/resources/images/frankenphp-dab.svg`, unchanged | No licence found: the repository has none. FrankenPHP's own repository ([php/frankenphp](https://github.com/php/frankenphp), MIT) does not hold this drawing |
| phpmyadmin.svg | [Wikimedia Commons, PhpMyAdmin_logo.svg](https://commons.wikimedia.org/wiki/File:PhpMyAdmin_logo.svg), by Michael Keck, the phpMyAdmin Project; changed: wordmark removed, viewBox cropped to the sails | The page names two: GPL, and CC BY-SA 3.0 |
| pgadmin.png | [pgadmin-org/pgadmin4](https://github.com/pgadmin-org/pgadmin4) `web/pgadmin/static/img/logo-128.png`, unchanged | PostgreSQL licence, © 2013 - 2026 The pgAdmin Development Team |
| mercure.svg | [dunglas/mercure](https://github.com/dunglas/mercure) `public/mercure.svg` (v1.1.2); changed: wordmark removed, viewBox cropped to the mark | The repository is AGPL-3.0, © 2018-present Kévin Dunglas; nothing separate about the logo |

Mailpit (needs `currentColor`), Adminer, MinIO, RustFS, MariaDB and MySQL (simple-icons
glyphs are the real single-colour marks) stay in `ServiceLogo.tsx`. MariaDB is
`siMariadb` (`#003545`, `#7ec8d4` on dark). MySQL is `siMysql` (`#4479A1`). The
`mysql` logo id draws MariaDB; `mysql-oracle` draws MySQL.

The S3 providers of Files (New S3 connection): Amazon S3 is the AWS mark (`aws.svg`;
`aws-dark.svg` is the same with AWS's white letters for dark surfaces), Google Cloud Storage the Google
Cloud mark (`google-cloud.svg`), both from gilbarbara/logos (CC0), Cloudflare R2 the
Cloudflare mark (`cloudflare.svg`; R2 has no mark of its own in these sources), and DigitalOcean
(`siDigitalocean`, `#0080FF`), Backblaze (`siBackblaze`, `#E21E29`), Wasabi (`siWasabi`, `#01CD3E`)
and MinIO (`siMinio`) the simple-icons glyphs (CC0) in their brand colours. simple-icons takes them
from each brand's press page. SILO and "Other S3-compatible" have no mark: a neutral icon.

simple-icons is CC0-1.0. Its [disclaimer](https://github.com/simple-icons/simple-icons/blob/develop/DISCLAIMER.md)
says that this does not cover the trademark rights of the brands.
