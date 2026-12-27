# Contributing

Thank you for helping. For a question, use [Discord](https://discord.gg/2ArBwMX8pV). For a security
problem, read [SECURITY.md](SECURITY.md) and do not open an issue. Everyone here follows the
[code of conduct](CODE_OF_CONDUCT.md).

## What you can do today

> **We cannot merge pull requests from outside yet.** Every author has to sign the
> [contributor agreement](CLA.md) first, and the check that asks for it on a pull request is not set up. We have no date for it yet. You
> can open one, but it waits until that works. Issues, ideas and tests of a release help now.

- **A bug:** open an issue with the steps. If you write a fix, add a test that fails without it.
- **A feature:** open an issue before you write code. We may already be working on it, or have a reason
  against it, and we do not want you to lose a weekend to that.
- **A translation:** the texts are in `ui/src/lib/locales/`. Every language has the same keys; a test
  checks it. To try a language without building anything, use Settings → General → Open language files.

## Build it

[docs/building.md](docs/building.md) lists the tools, the commands for each system, and how to run EnvKit from
source without touching the one you have installed. Read that part before you start it: EnvKit changes
system settings.

## Pull requests

1. Read [AGENTS.md](AGENTS.md). It is short, and the review follows it.
2. Keep it to one purpose. Small ones are reviewed sooner.
3. Say what you tested, on which system, and what you could not test.
4. Sign the [contributor agreement](CLA.md) when you are asked. You do this once.
5. When the pull request is not a draft, an automatic review (CodeRabbit) comments on it. It can be
   wrong: fix what is right, and answer the rest with your reason. A person decides and merges,
   after CI passed and every comment is resolved.

### Why there is an agreement

You keep the copyright of what you write. The agreement lets us publish it under GPL-3.0-only and also
under other licences, for example for a company that cannot use the GPL. That is how we hope to pay
for the work on EnvKit. A version published under GPL-3.0-only stays under it for everyone who has it,
and we cannot take that back.

## Licence

EnvKit is licensed under [GPL-3.0-only](LICENSE). The name and logo are not part of that: a changed
version that you publish needs its own name and icon. See [TRADEMARK.md](TRADEMARK.md).
