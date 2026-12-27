# Installing a version that is not in the list

The page of each service lists the versions EnvKit offers. There are two ways to get another one.

## Type the number

For Bun, Caddy, Deno, Mailpit, Mercure, Node.js and RustFS: open **Services**, open the service and
type the version under **Custom version**.

EnvKit downloads it from the project's own releases (Node.js from nodejs.org). It checks the file
against the checksum published there. Without a checksum it installs nothing.

## Add the folder yourself

This works for every other service too, with a build you downloaded somewhere else.

1. Extract it.
2. Put the folder into `services/<service>/` in EnvKit's data folder, and name it after the version,
   for example `services/php/8.4.21/`. The service's page shows the full path under
   **Add a version manually**.
3. Open the service again and switch to the new version.

EnvKit does not check a folder you add yourself. Take it from a source you trust.

Each version has its own folder, and nothing is overwritten. Databases also keep separate data for
each version. Switching never moves that data; where EnvKit can copy your databases into the new
version, it asks first.
