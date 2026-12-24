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

## Branches

Commit and push directly to `main`. Do not create or push `claude/...` working branches,
even when a session is started on one: switch to `main` first
(`git fetch origin main && git checkout -B main origin/main`).

## Releases

1. Bump `version` in the root `Cargo.toml` (workspace version), run `cargo update -w`,
   commit `chore(release): X.Y.Z` and push to `main`.
2. Wait until CI on that commit is green.
3. Run the **Release** workflow (`release.yml`) on `main` via `workflow_dispatch` with
   input `version` = `X.Y.Z`. It refuses a version that does not match `Cargo.toml`, an
   existing tag, or a commit whose CI is not green; then it builds
   everything, tags `vX.Y.Z` and publishes the GitHub Release.

Cloud sessions cannot push tags themselves, so always release through the workflow.

The workflow also publishes the server image `ghcr.io/stevy2191/opnterm-server:X.Y.Z` (and
`:latest`, not for a pre-release) for amd64 and arm64, after the GitHub Release is out.

Releases are signed: the workflow refuses to run without the `MINISIGN_SECRET_KEY`
repository secret (the secret half of `packaging/release-signing.pub`), and the app
refuses updates whose `SHA256SUMS.minisig` does not verify against that key.

## Project checks

Run these before pushing (CI runs the same):

```sh
cargo fmt --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
```

Use conventional commit messages (`feat:`, `fix:`, `docs:`, `chore:`). Every source file
starts with `// SPDX-License-Identifier: GPL-3.0-or-later`.

Exception: the server, `apps/opnterm-server`, is AGPL-3.0-or-later. Its files start with
`// SPDX-License-Identifier: AGPL-3.0-or-later`, and the server's shell, YAML and
Dockerfile files (`deploy/`) with `# SPDX-License-Identifier: AGPL-3.0-or-later`.
Everything else stays GPL-3.0-or-later.

## Current work

The 0.6.0 layout redesign is in progress. Start with
`docs/superpowers/plans/HANDOFF-2026-12-16.md`: state, order of work, and how to build.
