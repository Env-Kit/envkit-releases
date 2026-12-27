# Packaging

`node packaging/build.mjs` makes an unsigned EnvKit Dev for the system it runs on. [docs/building.md](../docs/building.md)
explains it.

Only our release scripts, which are not in this repository, use these:

| File | What for |
|---|---|
| `windows/hooks.nsh` | Steps of the official installer: stops and replaces an older EnvKit, also the Electron app |
| `macos/squirrel-relaunch/` | Opens the new app after the old Electron app has updated itself to it |
| `linux/build-deb.sh`, `linux/net.envkit.helper.policy` | The official `.deb`, and the text of its administrator prompt |

`check-identity.sh` makes sure that a build is either EnvKit or EnvKit Dev. Both kinds of build use it.
