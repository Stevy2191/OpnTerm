# CLAUDE.md

## Git identity

Commits in this repo must be authored by the repo owner, never by "Claude".

- **Cloud sessions** (claude.ai/code; `CLAUDE_CODE_REMOTE=true` is set): before the first
  commit, run
  `git config user.name "Stevy2191"` and
  `git config user.email "sstevens@washingtoncountytx.gov"`.
- **Owner's own machine** (not a cloud session): commit as
  `Stevy2191 <sstevens117@protonmail.com>`.

Check with `git config user.email` before committing; fix it if it shows
`noreply@anthropic.com`.

Do not add `Co-Authored-By: Claude` or `Claude-Session:` trailers to commit messages, and do
not add "Generated with Claude Code" lines to pull request descriptions.

## Project checks

Run these before pushing (CI runs the same):

```sh
cargo fmt --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
```

Use conventional commit messages (`feat:`, `fix:`, `docs:`, `chore:`). Every source file
starts with `// SPDX-License-Identifier: GPL-3.0-or-later`.
