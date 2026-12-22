# STNU packaging

These files give `stnu.exe` a **package identity** without moving it: a "sparse
package" (packaging with external location) whose manifest points at
`target\release` (dev) or `%LOCALAPPDATA%\Programs\STNU` (installed). Identity unlocks the `NotificationChanged` event, so
STNU removes held toasts in ~0.45 s instead of ~1 s by polling (see NOTES.md).
STNU still works without it (polling fallback).

| File | Purpose |
|---|---|
| `AppxManifest.xml` | Identity `ShadowHawkX.STNU`, app id `STNU`, capability `userNotificationListener` |
| `register-dev.ps1` | Build, write placeholder logos, sign with the `CN=STNU Dev` dev cert, register |
| `unregister-dev.ps1` | Remove the registration (`-RemoveCert` also deletes the dev cert; one UAC prompt) |
| `build-package.ps1` | Release: `dist\STNU-Setup-<version>.exe` (see below) |
| `common.ps1` | Shared helpers: SDK tools, dev cert, pack, sign |

The `<msix>` element in `../app.manifest` (embedded into the exe by `build.rs`)
must match `Identity/@Name`, `Identity/@Publisher` and `Application/@Id` here.

The dev cert is shared with the Phase 0 spike and is already trusted on this PC
(`CurrentUser\TrustedPeople` and `LocalMachine\TrustedPeople`), so re-running
`register-dev.ps1` needs no UAC prompt. On a fresh PC it asks once.

```powershell
# Optional, if Rust/MSVC are in custom locations:
# . .\dev-env.ps1
powershell -ExecutionPolicy Bypass -File .\packaging\register-dev.ps1
.\target\release\stnu-cli.exe access   # expect: package identity YES, access Allowed
```

## Release: one setup file

`build-package.ps1` signs the identity package and `stnu.exe`, then builds
`stnu-setup.exe` with both (and, for the self-signed dev cert, `STNU.cer`)
embedded, and signs that as `dist\STNU-Setup-<version>.exe`. The release copy of
the manifest leaves out the `STNUCli` app, since the setup ships only `stnu.exe`.
For a production certificate, keep `Identity/@Publisher` and `PublisherDisplayName`
in `AppxManifest.xml`, `msix/@publisher` in `app.manifest` and `cli.manifest`, and
`PUBLISHER` in `src/installer.rs` in sync (`build-package.ps1` checks publisher and
version alignment automatically).
What the setup does at install time is described in `src/installer.rs`.

Note: on current Windows builds any copy of an exe whose manifest names a
registered package gets that identity, wherever the copy is (the external
location is not enforced). So the dev registration and an installed copy share
one package: installing replaces the dev registration, and `register-dev.ps1`
replaces the installed one. Use one or the other on a machine.
