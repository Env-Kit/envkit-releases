# What EnvKit changes and what it sends

## On your computer

EnvKit keeps its programs, settings and databases in its own data folder and leaves the PHP,
Node.js and databases you already have alone. Outside that folder it changes:

- the hosts file or local DNS rules, so that `.test` names lead to your computer;
- the trust store: a certificate authority made on your computer, so that browsers accept the sites. On Linux also the
  certificate stores of Firefox and Chromium in your home folder;
- PATH, for the tools you tick in Tools → Environment (PATH); on macOS and Linux, a marked block in your shell profiles;
- on Linux, a copy of the web server that may use ports 80 and 443;
- files in your projects, when you create a site or switch a feature on for it (for example `.env`);
- on Windows, the Microsoft Visual C++ runtime when a service needs it, and nvm-windows if you install it;
- on Linux, when you ask for it, a package from your distribution (pgvector);
- when you ask for it: starting at login, the settings of AI clients, and passwords in the system's credential store;
- also only when you ask: a star on GitHub through your own `gh` login, and ending the web and PHP servers (never the
  databases) of Laragon, XAMPP, WampServer, MAMP or Herd to free their ports.

## The certificate authority

**The certificate authority can sign for any website, not only `.test`,** because a site in EnvKit can also have a domain
of your own. Its key is the file `certs/ca.key` in the data folder. A program that runs as you, such as an install script
of a package, can read it and then make certificates for any site that your browsers accept. You can limit it to local
names (and `envkit.net`, for sites you share): before the first start, create `config.toml` in the data folder with these lines.

```toml
[general]
ca_name_constraints = true
```

EnvKit reads this only when it makes the authority; one that exists stays as it is. With the limit, a domain of your own
shows a warning until it has a Let's Encrypt certificate. The folder is `%LOCALAPPDATA%\envkit` on Windows,
`~/Library/Application Support/envkit` on macOS and `~/.local/share/envkit` on Linux, unless you choose another one in
the Windows installer.

## Statistics

**Statistics are on by default in the official app.** They go to our server, `stats.envkit.net`:

- a random id for this computer and one for this installation;
- the EnvKit version, how it was installed and from which link, the system, processor, graphics card, memory and language;
- what is used: names of pages, commands and tools, services with their versions, and results such as "a Laravel site was
  created" or "MySQL did not start";
- error messages. Your home folder, passwords in addresses and everything after a `?` in an address are removed first.
  Other paths, and the names of sites and databases, can still be in one;
- what you send yourself: a rating with its text, a vote in a poll, a suggestion.

Our server also sees your IP address, as every server does, and works out the country from it. Turn all of this off in
Settings → General → About, or set `ENVKIT_NO_TELEMETRY=1`. The code is in
[telemetry.rs](../crates/envkit-core/src/app/telemetry.rs) and
[error_report.rs](../crates/envkit-core/src/app/error_report.rs). A build you make yourself sends none.

When you uninstall the official app on Windows, a page on envkit.net opens and asks why. Its address carries the version.
It does not open with statistics off or in a silent uninstall.

## The part that is not in this repository

In the official app you can also order and manage servers of a hosting partner,
deploy a site to one of them or to a server of your own, and get alerts for the deployed sites. A discount offer
of the partner shows in a few places of the app, and its order link carries our referral code. Turn it off with
"Show partner offers" in Settings → General → About. A build you make yourself has none of this
([why](decisions/0003-official-build.md)).

## The support button

The button leads to [Ko-fi](https://ko-fi.com/envkit), and supporters get extra themes and app icons.
[Sponsors](../README.md#sponsors) on GitHub get them too.

More: [envkit.net/security](https://envkit.net/security) and
[our servers that EnvKit talks to](../ARCHITECTURE.md#talking-to-our-servers).
