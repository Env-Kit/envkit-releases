<div align="center">

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="brand/envkit-light.svg">
  <img src="brand/envkit-dark.svg" alt="EnvKit logo" width="88">
</picture>

# EnvKit

### Your whole local web stack, in one app

PHP, Node.js, databases and trusted `.test` HTTPS on Windows, macOS and Linux.<br>
Native programs, no Docker, no config files to write. Free.

[![Release](https://img.shields.io/github/v/release/Env-Kit/envkit-releases?color=2dd4aa&label=release)](https://github.com/Env-Kit/envkit-releases/releases/latest)
[![Downloads](https://img.shields.io/github/downloads/Env-Kit/envkit-releases/total?color=0d9488)](https://github.com/Env-Kit/envkit-releases/releases)
[![Discord](https://img.shields.io/badge/Discord-join-5865F2?logo=discord&logoColor=white)](https://discord.gg/2ArBwMX8pV)
[![Sponsor](https://img.shields.io/badge/sponsor-EnvKit-0d9488?logo=githubsponsors&logoColor=white)](https://github.com/sponsors/Env-Kit)

**[Download for Windows](https://stats.envkit.net/d/win?c=gh-readme)** ·
**[macOS](https://stats.envkit.net/d/mac?c=gh-readme)** ·
**[Linux](https://stats.envkit.net/d/linux?c=gh-readme)**

[Website](https://envkit.net) ·
[Documentation](https://envkit.net/docs) ·
[Changelog](https://envkit.net/changelog) ·
[Sponsor](#sponsors)

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="art/dashboard.png">
  <img src="art/dashboard-light.png" alt="The EnvKit dashboard on macOS: four local sites served by nginx, PHP and Node.js, and the services that run them" width="880">
</picture>

<sub>Gratis, tanpa akun, tampilan dalam Bahasa Indonesia. Pengganti Laragon dan XAMPP:
<a href="https://stats.envkit.net/d/win?c=gh-readme-id">unduh untuk Windows</a> ·
<a href="https://envkit.net/id/alternatif-laragon">baca selengkapnya</a></sub>

</div>

## Why EnvKit

A new project should start with code, not with an afternoon of ports, certificates and PHP builds. Install EnvKit,
pick your stack, and the first start ends with a working site in your browser over HTTPS.

- **Everything in one place.** Web server, PHP, Node.js, databases, mail, queues, cron, logs and SSH, in one window
  and a tray icon.
- **Each project gets what it needs.** Its own address, its own PHP version and its own Node.js version, side by side.
- **It tells you what is wrong.** A taken port, a stale process or a broken config is found and explained, and EnvKit
  offers the repair.
- **You can bring what you have.** Import your projects from Laragon, XAMPP, WampServer or Laravel Herd. Laragon
  projects come with their databases.
- **Free means free.** No paid version, no account, no limit on sites.

## Features

### Sites

- **Trusted HTTPS.** Every site gets `https://<name>.test` with a certificate your browser accepts.
- **Any kind of project.** Laravel, WordPress, Bedrock, CodeIgniter, plain PHP, and dev servers such as Next.js, Vite,
  React and Angular with hot reload.
- **Four web servers.** nginx, Apache, Caddy or FrankenPHP, switched in Settings. On Linux, nginx or Caddy.
- **Sharing.** A public `https://<name>.envkit.net` link to show a client or test a webhook, with a Stop button.
- **Room for many projects.** Groups, sleep for sites you are not using, a Git panel, and a copy of a site with its own
  folder, database and address.

### PHP, Node.js and other runtimes

- **PHP versions side by side,** one per site if you like, with Xdebug on only when you want it.
- **Node.js per project** from `.nvmrc`, with npm, pnpm, Yarn and Bun.
- **Python, Go, Deno and Java** with one click. A version that is not in the list: type its number.
- **`envkit.json`** keeps a project's PHP extensions and `php.ini` values in Git, for the whole team.

### Databases and services

- **MySQL, MariaDB, PostgreSQL, Redis, MongoDB, Memcached, Meilisearch, MinIO and Tomcat,** installed with one click.
  MySQL and MongoDB are for Windows and macOS; Linux has MariaDB.
- **phpMyAdmin, Adminer, pgAdmin and a MongoDB web UI,** opened on your local server.
- **Backups.** Save and restore a site with its database from the site's page.

### Debugging and background work

- **Mail your sites send is caught** by Mailpit and shown in the app.
- **`dump()` output and all logs** in one place.
- **Queue workers, the Laravel scheduler, Reverb and cron jobs,** started and watched for you.

### Servers

- **SSH terminal** with tabs, split panes, snippets, jump hosts, and the server's CPU, memory and disk under each pane.
- **Files** over SFTP, FTP and S3-compatible storage, with a transfer queue you can pause and resume.
- **Secrets.** Keys and passwords per project and environment, encrypted on your computer.

The app speaks English, Arabic, German, Indonesian, Persian, Russian and Spanish, right to left where needed.

## Ask your AI assistant to do it

EnvKit has a built-in [MCP](https://modelcontextprotocol.io/) server. Switch it on in the AI page, and Claude Code, Codex,
Cursor, VS Code, PhpStorm and others can run your local stack:

```text
You:  mysql won't start, fix it
AI:   diagnose_service(mysql)      port 3306 is held by another process
      repair_service(mysql)        port freed, config fixed, started

You:  make a new Laravel site called shop with its own database
AI:   create_laravel_site(shop)
      create_database(shop)        https://shop.test is ready
```

It answers only your own computer, asks for a token, and is off until you turn it on.

## Screenshots

<table>
  <tr>
    <td width="50%"><img src="art/sites.png" alt="Sites: Laravel, WordPress and Next.js projects, each at its own .test address"><p align="center">Sites</p></td>
    <td width="50%"><img src="art/site-detail.png" alt="A Laravel site's page: PHP and Node version, workers, scheduler, logs and backups"><p align="center">One site</p></td>
  </tr>
  <tr>
    <td width="50%"><img src="art/services.png" alt="Services: web servers, PHP, databases, caches and runtimes"><p align="center">Services</p></td>
    <td width="50%"><img src="art/cron.png" alt="Cron: scheduled tasks per site, in the light theme"><p align="center">Cron, in the light theme</p></td>
  </tr>
  <tr>
    <td width="50%"><img src="art/servers.png" alt="Servers: an SSH session split into two panes, with the file panel and the server status bar"><p align="center">Servers over SSH</p></td>
    <td width="50%"><img src="art/files.png" alt="Files: a server's files over SFTP, with saved connections on the left"><p align="center">Files over SFTP</p></td>
  </tr>
</table>

## Install

### Windows

[Download the installer](https://stats.envkit.net/d/win?c=gh-readme) and run it.
Windows 10 or 11.

> [!NOTE]
> The installer and the programs it installs are signed with a Certum code-signing
> certificate. A newly signed app can still lack SmartScreen reputation, so Windows may
> warn on the first run. Click **More info > Run anyway**.

<details>
<summary>Install from PowerShell instead</summary>

```powershell
irm https://raw.githubusercontent.com/Env-Kit/envkit-releases/main/install.ps1 | iex
```

Run the same command again any time to update.

</details>

### macOS (Apple Silicon)

```bash
curl -fsSL https://raw.githubusercontent.com/Env-Kit/envkit-releases/main/install.sh | bash
```

Downloads the latest Mac build and opens it. Run it again
to update, or add `-s -- --uninstall` to remove EnvKit. macOS 12 or later on an M-series
Mac; Intel Macs are not supported.

<details>
<summary>Install with Homebrew instead</summary>

```bash
brew install --cask env-kit/tap/envkit
```

</details>

<details>
<summary>Install from the DMG instead</summary>

[Download the DMG](https://stats.envkit.net/d/mac?c=gh-readme), open it and drag
**EnvKit** to Applications. The app is signed and notarized by Apple, so it opens like any
other Mac app.

</details>

### Linux (x86_64)

[Download the AppImage](https://stats.envkit.net/d/linux?c=gh-readme), make it executable
and run it:

```bash
chmod +x EnvKit-*-x86_64.AppImage
./EnvKit-*-x86_64.AppImage
```

The AppImage updates itself from inside the app.

<details>
<summary>Install the .deb or .rpm instead</summary>

Every [release](https://github.com/Env-Kit/envkit-releases/releases/latest) also has a
`.deb` and an `.rpm`:

```bash
sudo apt install ./envkit_<version>_amd64.deb        # Debian, Ubuntu
sudo dnf install ./envkit-<version>-1.x86_64.rpm     # Fedora, RHEL
```

A `.deb` or `.rpm` install tells you when an update is out but doesn't install it: update
it with your package manager or a new download. The Linux packages are not GPG-signed;
compare a file's SHA-256 with the digest GitHub shows next to it on the release page.

</details>

Every release here carries all three platforms, and
[`/releases/latest`](https://github.com/Env-Kit/envkit-releases/releases/latest) is always
the current version.

## Quick start

1. **Open EnvKit.** The first-run wizard asks where you're coming from: **Load from
   Laragon** imports your projects and databases, **Start fresh** installs the stack you
   pick.
2. **Make your first site.** Pick a starter (a PHP or HTML page, a small Node server, or a
   new Laravel or Vite app) or link a folder you already have.
3. **Open it.** EnvKit serves it at `https://<name>.test` and opens your browser. If
   something blocks it (a busy port, an untrusted certificate, a stopped web server), the
   wizard says what and offers the fix.

Upgrading? Your sites, databases, certificates and settings carry over automatically.

## Sponsors

EnvKit has no paid version, no account and no limit on sites. Three of us build it in Egypt, and every month we pay for
the AI tools we work with, the code-signing certificates and the servers behind site sharing. Sponsors carry that
with us. If EnvKit saves you or your team time, **[sponsor it on GitHub](https://github.com/sponsors/Env-Kit)**, monthly or
once.

### Featured sponsors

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

### Thank you

To everyone who gave on [Ko-fi](https://ko-fi.com/envkit) before GitHub Sponsors was open: you paid for the
certificate that signs EnvKit on Windows. It was our first goal.
To everyone who reported a bug, translated a page or told a friend: this app is better because of you.

All sponsors, and what each tier gets: [SPONSORS.md](SPONSORS.md). No money to spare? A star on this repository
or an honest review on [AlternativeTo](https://alternativeto.net/software/envkit/about/) helps people find EnvKit.

## How it compares

|  | **EnvKit** | Laravel Herd | Laragon | XAMPP |
| --- | --- | --- | --- | --- |
| Windows, macOS **and** Linux | Yes | No | No | Yes |
| Free, no license or paid tier | Yes | No | No | Yes |
| nginx **and** Apache | Yes | No | Yes | No |
| Per-site PHP version | Yes | Yes | Partly | No |
| Trusted local HTTPS | Yes | Yes | Yes | Partly |
| MySQL, PostgreSQL, Redis included | Yes | Paid | Partly | Partly |
| MongoDB | Yes | No | Partly | No |
| Mail catcher | Yes | Paid | No | Partly |
| Node / Next.js / Vite dev sites | Yes | Partly | Partly | No |
| Import from Laragon (with databases) | Yes | No | n/a | No |
| AI control via MCP | Yes | Yes | No | No |
| Multi-language UI (with RTL) | Yes | No | Partly | No |
| Auto-update | Yes | Yes | Partly | No |

<sub>"Partly" means limited or through an add-on; "Paid" means in the paid version. Our best knowledge in late 2026. Something
wrong? [Tell us](https://github.com/Env-Kit/envkit-releases/issues/new).</sub>

In detail: [Laragon](https://envkit.net/laragon-alternative) · [Herd](https://envkit.net/herd-alternative) ·
[XAMPP](https://envkit.net/xampp-alternative) · [WampServer](https://envkit.net/wampserver-alternative) ·
[MAMP](https://envkit.net/mamp-alternative) · [DDEV](https://envkit.net/ddev-alternative)

## What EnvKit changes on your system

EnvKit runs side by side with whatever you already have. It never replaces, modifies or
uninstalls PHP, Node, PostgreSQL or nginx installed on your machine; it keeps its own copies
in its data folder.

<details>
<summary>The full list (Windows)</summary>

- **No Microsoft Defender exclusions.** Since 1.0 the installer adds none, and the app adds
  none when it runs or downloads a tool. On every install and update the installer removes
  the exclusions older versions added for the install folder and 20 process names
  (`php.exe`, `node.exe`, `mysqld.exe` and others). The classic app's exclusions for the
  `services` and `tools` data folders are not removed yet.
- **Trusted certificates.** The local CA that signs your `.test` certificates, and the
  self-signed code-signing certificate the classic EnvKit builds used (removed on uninstall
  if this installer added it).
- **hosts file.** One `127.0.0.1 <site>.test` line per site, removed with the site.
- **PATH.** The bundled tools are added to your user PATH (or machine PATH if you choose)
  and kept in sync. Settings → Environment shows the exact folders and lets you opt out.
- **No Windows services, firewall rules or drivers.** Services run under EnvKit's own
  background process and stop when you quit the app. Portable stacks that hold the same
  ports (Laragon, XAMPP, WAMP) are stopped only while EnvKit installs something.

</details>

Everything EnvKit changes on Windows, macOS and Linux, what it connects to and what
telemetry sends: [envkit.net/security](https://envkit.net/security).

## Help

- **Documentation:** [envkit.net/docs](https://envkit.net/docs), and guides on [envkit.net/blog](https://envkit.net/blog)
- **Questions:** [Discord](https://discord.gg/2ArBwMX8pV)
- **Bugs and ideas:** [open an issue](https://github.com/Env-Kit/envkit-releases/issues/new). Say which system and EnvKit
  version you have (Settings, Updates), what you did and what happened, with the log lines if a service won't start.
- **Anything else:** [info@envkit.net](mailto:info@envkit.net)

## Team

- Ziad Talaat, [@zsnakeee](https://github.com/zsnakeee)
- Kirlos Osama, [@ker00sama-dev](https://github.com/ker00sama-dev)
- Youssef Yasser, [@7aWy11](https://github.com/7aWy11)

EnvKit stands on the work of others: nginx, Apache, Caddy, FrankenPHP, PHP, MySQL, MariaDB, PostgreSQL, Redis, Mailpit, Tauri,
React and many more. Thank you to the people who make them.

## License

EnvKit is free to use, but it is not open source: all rights reserved. This repository holds the releases, the installers and
the documentation.
