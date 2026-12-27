# Security

## Report a problem

Please do not open a public issue. Use "Report a vulnerability" on the
[Security page](https://github.com/Env-Kit/envkit-releases/security) of this repository, or write to
[info@envkit.net](mailto:info@envkit.net) with "Security" in the subject.

Tell us the EnvKit version, the operating system, and the steps. We confirm that we got it, keep you
informed, and name you in the release notes if you want that.

Test only on your own computer. Do not test our servers (`envkit.net` and everything under it) or sites that
other people share, without asking us first.

## Which versions get fixes

The latest release. EnvKit offers its updates in the app, so a fix goes out as a new release.

## What matters most here

- Anything that makes `envkit-helper`, which runs as administrator or root, do more than its fixed
  list of actions, or that makes EnvKit start another program with those rights.
- Reading or using the local certificate authority's private key from another user account, a website or the network.
- A website or another user on the computer reaching the daemon, the MCP server or the saved
  servers and passwords.
- Installing a service or an update whose checksum or signature does not match.
- Leaving a shared site open after sharing was stopped.

Services that EnvKit installs, such as PHP or MySQL, have their own security teams. Tell us if we
offer a version with a known problem and do not say so.

What EnvKit changes on a computer and what it connects to: [docs/privacy.md](docs/privacy.md)
and [envkit.net/security](https://envkit.net/security).

## Known limits

- **The certificate authority is not limited to local names.** Whoever has its key can make certificates that your browsers
  accept for any website, and every program that runs as you can read the key (`certs/ca.key` in the data folder).
  `ca_name_constraints = true` under `[general]` in `config.toml`, set before the first start, makes one for local names
  only. [How, and what it costs](docs/privacy.md#the-certificate-authority). If you think the key was read: remove
  "EnvKit Local CA" from the trust store, quit EnvKit, and delete `ca.crt` and `ca.key`. The next start makes a new one.
- **The helper can't tell who made a certificate.** It installs only a certificate authority that has EnvKit's name, and
  any program can use that name. If the system asks for administrator rights for EnvKit's certificate and you did not just
  start EnvKit or ask for it, say no.
