An EnvKit (Electron) install as the Electron app's own code leaves it, for migration_e2e:
written by that code itself (LOCALAPPDATA=<root>/base, HOME=<root>/home)
on Linux/WSL. `@ROOT@` is the folder it was made in; the test puts its own folder there.
The certs/ folder (for shop.test) was made for the tests.
share.json and analytics.json are plain stand-ins (their writers need Electron itself).
The CA and leaf are throwaway test material, never trusted anywhere.
