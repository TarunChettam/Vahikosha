# VahiKosha Agent Collaboration Workflow

## Ownership
| Work | Implementer | Reviewer |
|---|---|---|
| Product/architecture decisions | Claude + product architect | Owner |
| UI/UX specification | Claude UI/UX agent | Owner |
| Frontend | Claude or Copilot (one only) | Other agent/human |
| Backend/SQLite | Claude or Copilot (one only) | Other agent/human |
| Tally integration | Assigned specialist | QA + owner for live posting |
| Offline sync | Assigned specialist | QA + security |
| Security | Security reviewer (read-only) | Human owner |
| Release/deployment | Human-approved workflow | Human owner |

## One task, one implementer
Every issue names one implementer: Claude Code or GitHub Copilot. The other may review/test but must not edit the same task/branch. Never run agents concurrently on overlapping files.

## Branch and PR policy
Verify the base branch; do not assume `main`. Use `feat/<issue>-short-name`, `fix/<issue>-short-name`, `docs/<issue>-short-name` or `chore/<short-name>`. No direct pushes to protected base. Require CI. Owner approval is required for architecture, migrations, auth, permissions, encryption, sync semantics, Tally posting, backup/restore, licensing, releases and merges.

## Issue requirements
Problem/user outcome; context/files; scope/non-goals; acceptance criteria; schema/data impact; permission/workspace impact; offline/sync impact; tests; risks/rollback; named implementer.

## Handoff
Implementer reports summary, files, decisions, tests/commands/results, migration/security impact, limitations and follow-ups. Reviewer reports verdict, blocking findings with file/line, suggestions, missing tests and regression risks.

## CI
Bootstrap workflow is hygiene-only. Add real lint/typecheck/test/build jobs only after verifying actual manifests and lockfiles. Never create a green result by skipping required checks.
