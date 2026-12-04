# VahiKosha Copilot Instructions

VahiKosha complements TallyPrime; TallyPrime remains the accounting system of record. Product direction is a flexible core with distributor workflows first.

Current decisions:
- SQLite is the selected database. PostgreSQL migration work is historical/audit-only unless owner changes this.
- One Vahikosha server owns the encrypted SQLite database and the API; the web app (PCs and phones), the Tally connector and Vahikosha Sync are its clients.
- Phones keep an encrypted offline outbox for work done without signal.
- Only the Vahikosha server opens the database file; never over a network share or directly from a client.
- Workspace + device is the licence model; device attachment requires owner approval.
- Workspace switching is limited to authorised workspaces.
- Google Drive backup is Standard/Pro only; local backup/restore is available across plans.
- Customer/dealer portals are later-phase scope.
- Tally writes require explicit authorised confirmation.
- Previous billed price is informational and must not silently overwrite current price.
- Voucher attachments are VahiKosha-managed and linked to stable voucher identity unless Tally embedding is verified.

Inspect current architecture, manifests and tests before editing. Do not replace frameworks, databases, auth providers or deployment architecture without approval. Enforce workspace/record permissions server-side. Use transactions and reversible migrations. Sync must be idempotent and never silently discard queued changes. Never access Tally's internal database or post to live Tally in tests. Never commit secrets or customer data. Keep PRs scoped, add tests and report exact commands/results.

Use existing VahiKosha design tokens/assets. Palette: `#24458F`, `#14234B`, `#E9A51A`, `#FFF5DF`. Prefer restrained, information-dense, accessible UI with real mobile adaptation. PRs must state problem, scope, acceptance criteria, tests, data/security impact, screenshots for UI changes, limitations and rollback.
