<div align="center">

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="brand/envkit-light.svg">
  <img src="brand/envkit-dark.svg" alt="EnvKit logo" width="88">
</picture>

# EnvKit

### Open your `shop` folder at `https://shop.test`

EnvKit is one app for your whole local web stack: PHP, Node.js, databases and HTTPS your browser trusts.<br>
Free and open source, on Windows, macOS and Linux. No Docker, no account.

[![Release](https://img.shields.io/github/v/release/Env-Kit/envkit?label=release)](https://github.com/Env-Kit/envkit/releases/latest)
[![CI](https://github.com/Env-Kit/envkit/actions/workflows/ci.yml/badge.svg?branch=main)](https://github.com/Env-Kit/envkit/actions/workflows/ci.yml)
[![License](https://img.shields.io/badge/license-GPL--3.0-blue)](LICENSE)
[![Platforms](https://img.shields.io/badge/platforms-Windows%20%7C%20macOS%20%7C%20Linux-lightgrey)](#install)
[![Discord](https://img.shields.io/badge/Discord-join-5865F2?logo=discord&logoColor=white)](https://discord.gg/2ArBwMX8pV)
[![Sponsor](https://img.shields.io/badge/sponsor-EnvKit-0d9488?logo=githubsponsors&logoColor=white)](https://github.com/sponsors/Env-Kit)

**Download for [Windows](https://stats.envkit.net/d/win?c=gh-readme) ·
[macOS](https://stats.envkit.net/d/mac?c=gh-readme) ·
[Linux](https://stats.envkit.net/d/linux?c=gh-readme)**

[Quick start](#quick-start) ·
[Documentation](https://envkit.net/docs) ·
[Changelog](https://envkit.net/changelog) ·
[Build from source](#build-from-source) ·
[**Sponsor**](#sponsors)

<sub>The download links count the click on our server, then lead to the file on [GitHub](https://github.com/Env-Kit/envkit/releases/latest).</sub>

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="art/dashboard.png">
  <img src="art/dashboard-light.png" alt="The EnvKit dashboard: four local sites, and the services that run them" width="880">
</picture>

</div>

## Why EnvKit

You are halfway through a Laravel feature when a client asks for a small fix on an old WordPress site. The two need
different versions of PHP. With EnvKit both keep running, each at its own address.

- **Every project keeps its own versions.** Different sites run different versions of PHP and Node.js at the same
  time.
- **Every site gets its own HTTPS address.** Open `https://shop.test` with a certificate your browser trusts.
- **When something stops, you see why.** EnvKit finds busy ports and broken configs, explains the problem and offers a fix.
- **Your old projects come along.** Import them from Laragon, XAMPP, WampServer or Laravel Herd, with the databases from Laragon and XAMPP.
- **It is free, at work too.** No account, no limit on sites, and the code is here to read, change and build. What is free
  today stays free. If we sell something later, it will be [a new service on our servers](docs/decisions/0005-paid-means-a-service.md).

## A look inside

<table>
<tr>
<td width="50%" valign="top">
<img src="art/sites.png" alt="The Sites page with a Laravel, a Next.js and a WordPress project">
<b>Sites.</b> Create a project, link a folder or clone from Git. Each one opens at <code>https://&lt;name&gt;.test</code>.
</td>
<td width="50%" valign="top">
<img src="art/services.png" alt="The Services page with nginx, PHP, MySQL and other services">
<b>Services.</b> Install, start and stop web servers, PHP, databases and caches, several versions side by side.
</td>
</tr>
<tr>
<td valign="top">
<img src="art/databases.png" alt="The Databases page with MySQL, PostgreSQL, MongoDB and Redis">
<b>Databases.</b> Create, import, browse and snapshot. phpMyAdmin and pgAdmin are one click away.
</td>
<td valign="top">
<img src="art/logs.png" alt="The Logs page following a log file live">
<b>Logs.</b> Every service in one place, live, with search and levels.
</td>
</tr>
<tr>
<td valign="top">
<img src="art/servers.png" alt="Two SSH terminals side by side with a file list">
<b>Servers.</b> SSH terminals side by side, with the files of the server next to them.
</td>
<td valign="top">
<img src="art/files.png" alt="The Files page showing a project on a remote server">
<b>Files.</b> Browse, upload and download over SFTP.
</td>
</tr>
<tr>
<td valign="top">
<img src="art/secrets.png" alt="The Secrets page with keys for local, staging and production">
<b>Secrets.</b> API keys and passwords per project and environment, encrypted on your computer.
</td>
<td valign="top">
<img src="art/ai.png" alt="The AI page with Claude Code, Codex and OpenCode">
<b>AI.</b> Let Claude, Cursor and other AI apps start services, read logs and create sites, once you allow it.
</td>
</tr>
</table>

<sub>Screenshots of 1.0.16 on macOS, with sample projects.</sub>

## Sponsors

EnvKit is free and open source, and three developers keep it moving: 216 releases between June and December 2026, more than
one a day on average. Sponsors fund that pace, from the newest PHP and Node.js versions to signed releases tested on Windows,
macOS and Linux.

<div align="center">

<!-- A sponsor's logo replaces the open spots:
<a href="https://example.com"><picture><source media="(prefers-color-scheme: dark)" srcset="art/sponsors/name-dark.svg"><img alt="Name" src="art/sponsors/name-light.svg" height="56"></picture></a>
-->
<a href="https://github.com/sponsors/Env-Kit">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="art/sponsors/open-spots-dark.svg">
    <img alt="The featured spots are open: your logo could be here" src="art/sponsors/open-spots-light.svg" width="880">
  </picture>
</a>

<br>

[![Sponsor EnvKit](https://img.shields.io/badge/Sponsor-EnvKit-0d9488?style=for-the-badge&logo=githubsponsors&logoColor=white)](https://github.com/sponsors/Env-Kit)

</div>

| Monthly | What you get |
|---|---|
| **$5** Supporter | Extra themes and app icons in EnvKit, and the Supporter role on Discord. Also as a one-time sponsorship |
| **$10** Backer | All of that, and your name with a link in [SPONSORS.md](SPONSORS.md) |
| **$50** Featured sponsor | All of that, and your logo with a link right here |
| **$150** Lead sponsor | All of that, with your logo first and larger |

**Does your team build on EnvKit?** Companies can sponsor through GitHub too. What is free today stays free for everyone.
How it works after you sponsor: [SPONSORS.md](SPONSORS.md#after-you-sponsor).

## Install

### Windows 10 or 11 (x64)

[Download the installer](https://stats.envkit.net/d/win?c=gh-readme), or in PowerShell:

```powershell
irm https://raw.githubusercontent.com/Env-Kit/envkit/main/install.ps1 | iex
```

The installer and our programs in it are signed with a Certum certificate. Windows can still warn when a release
is new: **More info → Run anyway**. The certificate is issued to a member of our team, so Windows shows a person's name as
the publisher.

### macOS 12 or newer (Apple Silicon)

[Download the DMG](https://stats.envkit.net/d/mac?c=gh-readme), or use one of these:

```bash
brew install --cask env-kit/tap/envkit
curl -fsSL https://raw.githubusercontent.com/Env-Kit/envkit/main/install.sh | bash
```

The app is signed and checked by Apple (notarized). Intel Macs are not supported.

### Linux (x86_64)

[Download the AppImage](https://stats.envkit.net/d/linux?c=gh-readme), or take the `.deb` or `.rpm` from the
[latest release](https://github.com/Env-Kit/envkit/releases/latest):

```bash
chmod +x EnvKit-*-x86_64.AppImage && ./EnvKit-*-x86_64.AppImage
sudo apt install ./envkit_<version>_amd64.deb       # Debian, Ubuntu
sudo dnf install ./envkit-<version>-1.x86_64.rpm    # Fedora
```

The AppImage updates itself. For the `.deb` and `.rpm`, EnvKit tells you about an update and you install it. These
files are not signed: compare the SHA-256 with the one on the release page.

## Quick start

1. Open EnvKit and choose a project folder you have, for example `shop`, or pick something new to start.
2. EnvKit looks at what it needs, such as PHP, Node.js or MySQL, and installs it.
3. Open `https://shop.test` in your browser.

Moving from Laravel Herd, or on Windows from Laragon, XAMPP or WampServer? Import your sites from the same screen.

<div align="center">
<picture>
  <source media="(prefers-color-scheme: dark)" srcset="art/onboarding.png">
  <img src="art/onboarding-light.png" alt="The first screen of EnvKit: open a project you have, import from another app, or start with Laravel, WordPress, Node.js or Python" width="880">
</picture>
</div>

The same from a terminal:

```bash
envkit sites-link ~/code/shop     # serve a folder you have
envkit sites-new blog             # a new Laravel project
envkit status                     # what is running
envkit doctor shop                # why a site does not work
```

[All commands](https://envkit.net/docs#cli)

## Features

- **Sites.** Every project gets `https://<name>.test` with a certificate your browser trusts. Laravel, WordPress,
  plain PHP, and dev servers such as Next.js and Vite. [Docs](https://envkit.net/docs#trusted-https)
- **Web servers.** nginx, Apache, Caddy or FrankenPHP; on Linux nginx or Caddy. [Docs](https://envkit.net/docs#web-server)
- **PHP.** Several versions side by side, one per site if you like. [Docs](https://envkit.net/docs#php)
- **Databases.** MariaDB, PostgreSQL and Redis; on Windows and macOS also MySQL and MongoDB. Users, imports, snapshots
  and a table browser. [Docs](https://envkit.net/docs#databases)
- **Background work.** Queue workers, the Laravel scheduler, Reverb and [cron jobs](https://envkit.net/docs#scheduled-tasks).
  [Docs](https://envkit.net/docs#workers)
- **Debugging.** Mail that your sites send is [caught](https://envkit.net/docs#mail), and
  [dumps](https://envkit.net/docs#dumps-debug) and [logs](https://envkit.net/docs#logs) are shown in the app.
- **Sharing.** Share a local site with a public link on `envkit.net` or your own Cloudflare domain, with a password if you
  want. A temporary Cloudflare address can be limited to a list of email addresses. [Docs](https://envkit.net/docs#sharing)
- **Servers.** SSH terminals, files over SFTP and [secrets](https://envkit.net/docs#secrets) per project.
  [Docs](https://envkit.net/docs#servers-ssh)
- **AI clients.** An MCP server on your own computer lets them operate EnvKit. It is off until you turn it on.
  [Docs](https://envkit.net/docs#ai-mcp)
- **Moving in.** Import from [Laragon](https://envkit.net/docs#import-laragon), [XAMPP](https://envkit.net/docs#import-xampp),
  [WampServer](https://envkit.net/docs#import-wampserver) or Laravel Herd.

The app speaks English, Arabic, German, Indonesian, Persian, Russian and Spanish.
[Laravel for Rust](https://envkit.net/docs#laravel-rust) and [Laravel for Go](https://envkit.net/docs#laravel-go) are
in beta: they can still change between releases.

Not every service exists for every system. The list, with versions, is in
[catalog.toml](crates/envkit-core/catalog.toml). On Linux, nginx, PHP, Redis, MariaDB and PostgreSQL come from your
distribution.

## What it changes and what it sends

- **On your computer:** its own data folder, plus the hosts file or local DNS, a certificate authority in the trust store, and
  PATH if you want it. The PHP, Node.js and databases you already have stay as they are.
- **The certificate authority can sign for any website, not only `.test`.** Its key stays on your computer.
  [How to limit it](docs/privacy.md#the-certificate-authority).
- **The official app sends usage statistics by default:** a random id, versions, which features are used, and error messages.
  Turn them off in Settings → General → About. A build you make yourself sends none.
- **One part is not in this repository:** the pages of a hosting partner in the official app, with deploys and a discount offer
  that carries our referral code.

The full list, with the code behind it: [docs/privacy.md](docs/privacy.md).

## How it compares

<details>
<summary>EnvKit, Flock, Lerd and Yerd side by side, with sources</summary>

With the other open source apps of this kind, on 25 December 2026. Each answer about another app links to the page of
its own documentation that says so:

| | EnvKit 1.0.16 | [Flock](https://github.com/flock-php/flock) 1.3.0 | [Lerd](https://github.com/lerd-env/lerd) 2.0.2 | [Yerd](https://github.com/forjedio/yerd) 2.1.2 |
|---|---|---|---|---|
| Licence | GPL-3.0 | [AGPL-3.0](https://github.com/flock-php/flock/blob/main/LICENSE) | [MIT](https://github.com/lerd-env/lerd/blob/main/LICENSE) | [MIT](https://github.com/forjedio/yerd/blob/main/LICENSE.md) |
| Windows | Yes | [Yes](https://flockphp.com/docs/installation) | [Through WSL2](https://lerd.sh/getting-started/wsl2) | [Planned](https://yerd.app/vs/envkit) |
| macOS | Apple Silicon | [Apple Silicon](https://flockphp.com/docs/installation) | [Apple Silicon, Intel](https://lerd.sh/getting-started/requirements) | [Apple Silicon](https://yerd.app/guide/getting-started) |
| Linux | x86_64 | [x86_64, arm64](https://flockphp.com/docs/installation) | [x86_64, arm64](https://lerd.sh/getting-started/installation) | [x86_64, arm64](https://yerd.app/guide/getting-started) |
| Services run as | Native programs | [Native programs](https://flockphp.com/docs/services) | [Podman containers; on macOS PHP and nginx can run on the host](https://lerd.sh/features/native-runtime) | [Native programs](https://yerd.app/guide/services) |
| Web server | nginx, Apache, Caddy, FrankenPHP | [Caddy](https://flockphp.com/vs/xampp), [FrankenPHP per site](https://flockphp.com/docs/php) | [nginx](https://lerd.sh/usage/nginx-overrides), [FrankenPHP per site](https://lerd.sh/features/frankenphp) | [Its own](https://yerd.app/developer/architecture) |
| PHP version per site | Yes | [Yes](https://flockphp.com/docs/php) | [Yes](https://lerd.sh/usage/php-versions) | [Yes](https://yerd.app/guide/php-versions) |
| MongoDB | Not on Linux | [Yes](https://flockphp.com/docs/services) | [Yes](https://lerd.sh/usage/services) | [Yes](https://yerd.app/guide/services) |
| Starts or wakes a dev server on a visit | No | [Yes](https://flockphp.com/docs/node) | [Yes](https://lerd.sh/usage/idle-suspend) | [Yes](https://yerd.app/guide/site-processes) |
| Git worktree as its own site | Yes | [Yes](https://flockphp.com/docs/worktrees) | [Yes](https://lerd.sh/features/git-worktrees) | [No](https://yerd.app/vs/flock) |
| Imports from Laragon and XAMPP, with databases | Yes | Not in its [command list](https://flockphp.com/docs/cli) | Written guides: [Laragon](https://lerd.sh/getting-started/laragon-linux), [XAMPP](https://lerd.sh/getting-started/xampp) | [No](https://yerd.app/vs/envkit) |
| MCP server | Yes | [Yes](https://flockphp.com/docs/ai) | [Yes](https://lerd.sh/features/mcp) | [Yes](https://yerd.app/guide/ai-agents) |

Something wrong or out of date? [Tell us](https://github.com/Env-Kit/envkit/issues/new/choose).

</details>

## How it is built

```mermaid
flowchart LR
  W["Window<br/>Tauri, React"] --> D["envkitd<br/>the engine, in Rust"]
  C["envkit<br/>command line"] --> D
  M["AI clients<br/>over MCP"] --> D
  D --> S["nginx, PHP, MySQL, ..."]
  D --> H["envkit-helper<br/>administrator rights"]
  H --> O["hosts file, trust store, DNS"]
```

`envkitd` runs in the background and owns the services. The window and the command line only talk to it.
Of EnvKit's own programs, only `envkit-helper` changes system files as administrator. It runs for one job at a time and
accepts a fixed list of actions. Installers from others that EnvKit starts for you (the Microsoft Visual C++ runtime,
nvm-windows) also run as administrator, after Windows has asked you. [ARCHITECTURE.md](ARCHITECTURE.md) explains the
rest, and [docs/decisions](docs/decisions/README.md) says why.

## Build from source

You need Rust, Bun, Node.js and the C build tools of your system ([the list](docs/building.md#what-you-need)), and no
key or account.

```bash
git clone https://github.com/Env-Kit/envkit.git
cd envkit
bun install --frozen-lockfile
node packaging/build.mjs
```

This writes an unsigned installer (Windows), app (macOS) or AppImage (Linux) to `dist/installers`. Your build is called
**EnvKit Dev**: it has its own data folder and does not replace an EnvKit you have installed. The two share the ports and
the hosts file, so quit one before you start the other. More in [docs/building.md](docs/building.md).

## Help and contributing

- **Questions:** [Discord](https://discord.gg/2ArBwMX8pV)
- **Bugs and ideas:** [open an issue](https://github.com/Env-Kit/envkit/issues/new/choose)
- **Security problems:** not in an issue. See [SECURITY.md](SECURITY.md)
- **Code:** [CONTRIBUTING.md](CONTRIBUTING.md). Pull requests from outside have to wait until our
  [contributor agreement](CLA.md) can be signed on GitHub.

## Thank you

To everyone who gave before GitHub Sponsors was open: you paid for the certificate that signs EnvKit on Windows. It was our
first goal. And to everyone who wrote out the steps to reproduce a bug, or showed EnvKit to the person at the next desk: this
app is better because of you.

You can also star this repository or write a review on [AlternativeTo](https://alternativeto.net/software/envkit/about/).

## Team

- Ziad Talaat, [@zsnakeee](https://github.com/zsnakeee)
- Kirlos Osama, [@ker00sama-dev](https://github.com/ker00sama-dev)
- Youssef Yasser, [@7aWy11](https://github.com/7aWy11)

EnvKit stands on the work of others: nginx, Apache, Caddy, FrankenPHP, PHP, MySQL, MariaDB, PostgreSQL, Redis, Mailpit,
Tauri, React and many more. The services keep their own licences; EnvKit downloads them when you install them.

## License

The code in this repository is free software under [GPL-3.0-only](LICENSE). The partner pages of the official app are not
in it and not under that licence. The name and logo are not part of that licence:
[TRADEMARK.md](TRADEMARK.md). Other people's work in it: [THIRD_PARTY_NOTICES.md](THIRD_PARTY_NOTICES.md).
