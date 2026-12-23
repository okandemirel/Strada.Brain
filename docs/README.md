# Documentation Guide

Use these files as the authoritative source for current runtime behavior, environment variables, and security defaults:

- [README.md](../README.md)
- [SECURITY.md](../SECURITY.md)
- [src/config/README.md](../src/config/README.md)
- [src/channels/README.md](../src/channels/README.md)
- [src/dashboard/README.md](../src/dashboard/README.md)
- [vault.md](vault.md) — Codebase Memory Vault (hybrid retrieval, symbol graph, SelfVault, HTTP API)
- [model-selection.md](model-selection.md) — how models are found, probed, tried and chosen, and the owner's limits
- [eval/north-star-scorecard.md](eval/north-star-scorecard.md) — read-only scorecard of the north-star rungs, from the databases and a project tree

This `docs/` folder is intentionally small. Historical audit notes, remediation plans, and one-off design snapshots are not kept as permanent product documentation. If a behavior matters today, it must be reflected in the authoritative docs above.
