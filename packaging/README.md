# Packaging

`node packaging/build.mjs` makes an unsigned EnvKit Dev for the system it runs on. [docs/building.md](../docs/building.md)
explains it.

Only our release scripts, which are not in this repository, use these:

| File | What for |
|---|---|
| `windows/hooks.nsh` | Steps of the official installer: stops and replaces an older EnvKit, also the Electron app |
| `macos/squirrel-relaunch/` | Opens the new app after the old Electron app has updated itself to it |
| `linux/build-deb.sh`, `linux/net.envkit.helper.policy` | The official `.deb`, and the text of its administrator prompt |

`windows/test/stop-engine.nsi` is a small installer around the part of `hooks.nsh` that stops a running EnvKit. The test
`cargo test -p envkitd --test installer_stop_e2e` builds it and runs it against an engine and a MariaDB of its own (Windows,
with the makensis that `build.mjs` downloads). Run it after a change to that part: CI doesn't.

`check-identity.sh` makes sure that a build is either EnvKit or EnvKit Dev. Both kinds of build use it.
