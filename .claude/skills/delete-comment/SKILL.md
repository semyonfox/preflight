---
name: delete-comment
description: Use when asked to audit, delete or move source comments in preflight. Keep local decisions and record any change to the checked-in comment counts.
---

# Audit source comments

1. Read the README and existing ADRs. Inspect the tracked source and tests.
   Skip generated or vendored files, fixtures and migration directories.
   Leave applied migrations alone.
2. Delete comments that repeat the code or describe behaviour that has changed.
   If a comment excuses a workaround, delete it and record a follow-up issue
   when authorised. Group trivial workarounds that share a fix.
3. Keep security, deploy-safety, authentication and data-safety reasoning at
   the code it protects. Keep other local decisions in one or two lines.
   Move longer decisions, or decisions shared across files, to the ADRs in
   `docs/adr/`. Leave a short `ADR-NNNN` pointer where the reason matters.
   Preserve doc comments that supply CLI help at runtime.
4. Run `python3 scripts/check-comments.py --update` and review
   `scripts/comment-baseline.json`. Counts should fall as comments are removed.
   Adding comment lines requires increasing the affected file's count in the
   same PR. Keep that edit visible for review. Tool directives, licence
   headers, shebangs and ADR pointers are exempt.
5. Run `python3 scripts/check-comments.py` and the checks for the affected
   code. Report the blocks reviewed by category, comment lines removed,
   retained reasons and any follow-up issues.
