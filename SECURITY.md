# Security Policy

## Supported Versions

Only the latest release on `main` receives security fixes.

| Version | Supported |
| ------- | --------- |
| 0.3.x   | Yes       |
| < 0.3.0 | No        |

## Reporting a Vulnerability

Please **do not** open a public GitHub issue for security vulnerabilities.

Instead, report vulnerabilities privately through **GitHub Security Advisories**
on this repository (`Security` → `Advisories` → `Report a vulnerability`).

Please include:
- A clear description of the issue and its potential impact.
- Steps to reproduce (or a proof of concept).
- Your Windows version and STNU version.

We aim to acknowledge reports within 72 hours and keep you updated on a fix
and disclosure timeline.

## Privacy & Trust Model

- **Local-only processing:** STNU makes no network requests. Notification
  content never leaves your PC.
- **No sensitive logging:** Log files (`%LOCALAPPDATA%\STNU\logs`) record app
  names, counts, reasons, and executable paths — never notification titles,
  bodies, or matched VIP keywords.
- **Optional persistence:** Held notifications stay in memory by default. Only
  when `persist_held = true` are they written to `%LOCALAPPDATA%\STNU\held.json`
  (turning it back off removes that file).
- **Fail open:** On listener errors, invalid config edits, pauses, or crashes,
  STNU stops suppressing notifications so Windows behaves normally.
- **Code signing:** Local development and self-signed builds embed a public
  certificate (`STNU.cer`) that the installer only adds to
  `LocalMachine\TrustedPeople` after explicit user confirmation and a UAC
  prompt. Always verify release SHA-256 hashes and certificate publisher
  details before trusting a self-signed certificate.
