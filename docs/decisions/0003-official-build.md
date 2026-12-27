# 3. The official build is this code, keys and one private part

2026-12-23, the private part added on 2026-12-26, before the first publication

**Decision.** From the first release after the opening, official releases are built from a tag of
this repository. (1.0.16 and older came from our private one.) Our private build never changes a file of this
repository. It adds:

- values through the environment (`ENVKIT_APP_SECRET`, public keys), the official name and app id from
  `desktop/tauri.official.conf.json`, and our signature;
- one private part, in folders that `.gitignore` names: the pages for the servers of a hosting partner, deploying a site
  to them or to the user's own server, and the alerts for deployed sites.

The private part plugs in through one small interface that is public: `crates/envkit-core/src/extensions.rs` and
`ui/src/extensions/slots.ts`. A build without all this calls itself EnvKit Dev and has its own data folder, so it does
not replace an installed EnvKit. The share broker, statistics and supporter codes run on our servers.

**Why.** The private part uses another company's service, name and logos, so publishing it is not only our decision.
Deploying to your own server is in it because both kinds of deploy are the same code. It may move here later.
Everything for local development and SSH is here, and so is the code for sharing. Only the `<name>.envkit.net` links
need our key; a share with a Cloudflare link or your own domain works without it.

**What we gave up.** People can no longer read all of what they download from us. So the README and
[building.md](../building.md) say what is missing. We may only combine GPL code with a closed part because the
code is ours or its authors signed the [CLA](../../CLA.md). Others may not do that with this code.
