# Spike packaging: sparse identity package

`stnu-spike.exe` needs **package identity** plus the `userNotificationListener`
capability before Windows lets it read notifications. We get both without a full
MSIX installer by using a **sparse package** ("packaging with external
location"): a tiny signed `.msix` that holds only `AppxManifest.xml` and points
at the folder where the real exe lives.

| File | Purpose |
|---|---|
| `AppxManifest.xml` | Identity package manifest (name, publisher, capability) |
| `stnu-spike.exe.manifest` | Embedded into the exe by `build.rs`; its `<msix>` element links the exe to the package |
| `register-dev.ps1` | Build, sign (self-signed dev cert), and register for the current user |
| `unregister-dev.ps1` | Undo registration (`-RemoveCert` also deletes the dev cert) |
| `send-test-toast.ps1` | Post toasts from Windows PowerShell so there's something to watch or remove |

## Register for local testing

```powershell
cd D:\STNU\spike
powershell -ExecutionPolicy Bypass -File .\packaging\register-dev.ps1
```

What it changes on your PC:

- Adds a self-signed code-signing certificate `CN=STNU Dev` to `Cert:\CurrentUser\My`.
- Trusts its **public** part in `Cert:\CurrentUser\TrustedPeople` **and**
  `Cert:\LocalMachine\TrustedPeople`. The machine store needs **one UAC prompt**.
  Microsoft's docs say per-user trust is enough, but on build 28000
  `Add-AppxPackage` rejected it with `0x800B0109`. Packages signed by this cert
  are then trusted for every user on the PC.
- Registers package `ShadowHawkX.STNU.Spike` with
  `-ExternalLocation D:\STNU\spike\target\release`.

The private key never leaves the cert store. No `.pfx` file is written.

## Identity rules that must stay in sync

`AppxManifest.xml` ↔ `stnu-spike.exe.manifest`:

| AppxManifest | exe manifest `<msix>` |
|---|---|
| `Identity/@Name` = `ShadowHawkX.STNU.Spike` | `packageName` |
| `Identity/@Publisher` = `CN=STNU Dev` | `publisher` |
| `Application/@Id` = `STNUSpike` | `applicationId` |

The exe must run from the **registered external location**. If you copy it
elsewhere, it loses its identity.

## Production note

A self-signed cert only works on machines that trust it. A public release
needs a real code-signing certificate (for example Azure Trusted Signing), and the
`Publisher` must equal that certificate's subject. See spec open question 4.

## Remove everything

```powershell
powershell -ExecutionPolicy Bypass -File .\packaging\unregister-dev.ps1 -RemoveCert
```
