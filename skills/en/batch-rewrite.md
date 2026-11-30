# Batch rewriting safely

Goal: rewrite many content files in one pass while proving that locked fields stayed untouched, with a repeatable verification trail.

## Workflow

1. Take a snapshot: `snapshot --workspace <workspace> --out before.json --json`.
2. Edit only the prose fields that need improvement. Leave file names, reference keys, and answer fields alone.
3. Run `compare`. Exit code 1 means a locked field changed or a file was removed. Read `locked_changes` and `errors`; do not overwrite the snapshot.
4. Once the comparison is clean, run `check`. Run `build` only when a bundle is needed.
5. Run `compare` again. The same snapshot can be reused and should give the same result.

## Commands

```sh
reinforce-kit snapshot --workspace <workspace> --out before.json --json
# Rewrite TOML files under content/ here
reinforce-kit compare --workspace <workspace> --snapshot before.json --json
reinforce-kit check <workspace> --json
reinforce-kit build <workspace> --out <bundle-dir> --json
```

## Reading the result

- `changed_files`: content changed, which is not necessarily a problem.
- `added_files`: new files have no baseline and do not fail the comparison.
- `removed_files` and `locked_changes`: need action. `errors` names the file, field, and old/new values.
- `ok: false` with exit code 1 is a comparison failure, not a crash. Exit code 3 means a bad path or snapshot format.

## Avoid

- Do not change answers or verification state “while you are already there”.
- Do not delete the snapshot to hide a difference.
- Do not put absolute work paths or personal data into commit messages. Skill files and examples use relative paths and obvious placeholders.
