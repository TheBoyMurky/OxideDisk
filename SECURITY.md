# Security

Use the repository's private security reporting feature when available. Include the affected revision, platform, expected behavior, and a sanitized reproduction. Keep device identifiers and diagnostic reports out of public reports until you have reviewed them.

The standalone CLI runs with the invoking user's credentials and does not expose a network or IPC interface. See the [threat model](docs/security/threat-model.md) for implemented boundaries and planned release gates.

The GTK4 application rejects root execution and delegates to the same local diagnostic adapters used by the CLI. It uses the desktop file chooser for explicit report exports. Exported reports can include private storage identifiers.
