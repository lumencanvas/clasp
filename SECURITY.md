# Security Policy

## Reporting a problem

Please do not open a public issue with details of a vulnerability.

Report it privately through GitHub: on the [Security tab](https://github.com/lumencanvas/clasp/security) choose **Report a vulnerability**. If that button is missing, open an issue that says only that you have a security report, and a maintainer will arrange a private channel.

Useful to include: the version, how the relay is started (with tokens removed), what an attacker can do, and steps to reproduce it.

## Supported versions

| Version | Security fixes |
|---------|----------------|
| 5.x | Yes |
| 4.x | No. 4.5 and earlier have known access control problems that 5.0 fixes. See [Upgrading to 5.0](docs/reference/upgrading-to-5.0.md) |

## What to know before you deploy

A relay accepts everyone until you turn auth on. The [security model](docs/concepts/security-model.md) describes what each setting protects, and the [production checklist](docs/deployment/production-checklist.md) is the list to follow before a relay faces the internet. [Limits](docs/concepts/limits.md) says what CLASP does not do.

CLASP has not had an independent security audit.
