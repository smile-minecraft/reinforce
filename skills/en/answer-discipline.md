# Answer discipline during rewrites

Goal: let a batch rewrite improve prose without silently changing answers, accepted answers, grading, or verification state.

## Workflow

1. Snapshot before editing. The snapshot records SHA-256 digests for every file under `content/` and `assets/`, plus the locked fields of each entity.
2. After editing, run `compare`. It checks fields such as `answer`, `accepted_answers`, `answer_source_kind`, `answer_basis`, `question_type`, `grading_mode`, and `verification`. Any change is reported with its file and field and exits 1.
3. Ordinary prose edits appear in `changed_files` but do not fail the comparison.
4. If an answer really must change, treat it as a separate auditable edit: collect source evidence first, change the field, and explain why in the commit message.

## Commands

```sh
# Before editing
reinforce-kit snapshot --workspace <workspace> --out before.json --json

# After editing content files
reinforce-kit compare --workspace <workspace> --snapshot before.json --json

# Final workspace validation
reinforce-kit check <workspace> --json
```

A clean comparison has `ok: true` and exit code 0. A locked-field change has `ok: false`, lists `file:field` entries in `locked_changes`, and exits 1.

## Boundaries

- Never rewrite the snapshot to make a comparison pass; it is the baseline.
- Keep answers in structured fields, not inside Markdown prose. Record the reason in `answer_basis`.
- When the source is unclear, leave the answer untouched and flag it for review rather than presenting a guess as verified.
