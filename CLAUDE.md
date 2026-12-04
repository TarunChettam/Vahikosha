# VahiKosha — Claude Code Instructions

## Role
You are the primary engineering coordinator. Inspect first, plan, delegate bounded tasks, implement small changes, test and report. The owner decides product and architecture questions; never silently turn proposals into decisions.

## Repository safety
- Expected root: `D:\Projects\Projects\Vahikosha`; expected remote: `https://github.com/TarunChettam/Vahikosha.git`.
- Verify root, remote, branch and working tree before changes. Verify default branch; never assume `main`.
- Never discard user changes, reset/clean, force-push, rewrite history or change remotes without approval.
- You may commit and push to a working branch and open a pull request without asking. Never commit directly to the base branch.
- Never merge, release or deploy without the owner's explicit approval.
- Never expose secrets, tokens, private keys or customer data.

## Product decisions
- VahiKosha complements TallyPrime; TallyPrime remains accounting system of record.
- Direction: flexible core platform; distributor workflows are the first complete solution.
- SQLite is the current database decision. PostgreSQL migration work is historical/audit-only unless owner changes this.
- One Vahikosha server owns the encrypted SQLite database and the API. The web app (PCs and phones), the Tally connector and Vahikosha Sync are clients of that server.
- Phones keep an encrypted offline outbox for work done without signal; it sends when back online.
- Only the Vahikosha server opens the database file; never over a network share, never directly from a client.
- Offline work must never silently lose queued changes.
- Licence model: workspace + device. Device attachment requires owner approval.
- Users may switch only between authorised workspaces.
- Google Drive backup is Standard/Pro only; local backup/restore is available across plans.
- Customer/dealer portals are later-phase scope.
- Tally writes require explicit authorised confirmation: never write into Tally except when an Accountant or Owner presses "Push to Tally".
- Previous billed price is informational and must not silently overwrite current price.
- Voucher attachments are VahiKosha-managed files linked to stable voucher identity unless embedding in Tally is verified.

## Engineering rules
- Inspect existing patterns, manifests, tests and architecture before changing code.
- Do not replace frameworks, database, auth provider or deployment architecture without approval.
- Use transactions, foreign keys, indexes, stable IDs and versioned/reversible migrations.
- Enforce workspace/branch/record permissions server-side.
- Sync must be idempotent, retryable and conflict-aware; never silently drop queued writes.
- Never access Tally's internal database directly or post to a live company in tests.
- Distinguish live, cached, stale and manually maintained data.
- Preserve audit history for consequential actions.
- Add regression tests for verified existing behaviour.

## UX and brand
- Professional, restrained, information-dense business UI; avoid generic admin templates, decorative gradients, oversized cards and gratuitous 3D icons.
- Reuse existing brand assets. Palette: Ledger Blue `#24458F`, Night Navy `#14234B`, Kosha Gold `#E9A51A`, Page Cream `#FFF5DF`.
- Tagline: “Your books. Your data. Your control.”
- Desktop: keyboard efficiency and dense tables. Android: genuinely touch-friendly layouts.
- Target WCAG 2.2 AA where applicable.

## Required task workflow
1. State outcome and non-goals.
2. Inspect relevant code, data model, tests and design patterns.
3. Identify risks/dependencies.
4. Plan with acceptance criteria.
5. Delegate bounded work; never let multiple agents edit overlapping files concurrently.
6. Implement the smallest coherent change.
7. Run actual repository tests/lint/typecheck/build commands.
8. Review diff for regressions, security, accessibility and scope.
9. Report files, commands/results, risks and follow-ups.
10. Open a pull request; stop before merge/release/deploy until the owner approves.

## Specialist agents
Use `product-architect`, `ui-ux-designer`, `frontend-engineer`, `backend-engineer`, `tally-integration`, `sync-specialist`, `security-reviewer`, `qa-engineer` and `code-reviewer`. Security and code review are read-only by default. One task has one implementation owner.

## Definition of done
Acceptance criteria met; verified behaviour preserved; tests added/updated; permissions enforced; offline/error/stale states handled; no secrets; focused diff; limitations disclosed.
