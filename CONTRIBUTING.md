# Contributing to CopyCraft

Thank you for helping. Bug reports, results from other drives, translations and code are all welcome.

## Report a problem

Use the [issue forms](https://github.com/christianerbsmehl/CopyCraft/issues/new/choose). For a wrong or strange rip, the log that lies beside the files and the model of the drive help most. Look through the log before you post it. Vulnerabilities go [here](SECURITY.md) instead.

## Before you write code

Open an issue first for anything bigger than a small fix, so that nobody works in vain. `docs/spec.md` and `docs/kernel-spec.md` (German) say how things should behave; questions in English are fine. [CONTEXT.md](CONTEXT.md) explains the terms.

## Rules

- **Only your own work, or work with a compatible license.** Do not contribute code, texts, graphics or data from proprietary software, and nothing derived from decompiling it. Name the source and license of anything you did not write.
- **No real services in tests.** Answers from CTDB, MusicBrainz or AccurateRip are made up in the tests. AccurateRip stays off until its operator agrees.
- **No music.** Never commit audio, covers or database dumps.
- **`unsafe` only in `crates/scsi-win`**, with a `SAFETY` comment. `crates/rip` stays free of Windows and SCSI. Tests check both.
- **Never show a result as surer than it is.** Equal readings are not proof.
- New behavior of the engine needs a test with the simulated drive.
- Code, comments and commits are in English. Texts of the app exist in English and German.

## Set up and check

You need Rust (stable), Node.js 24 and, on Windows, the Visual Studio Build Tools with the C++ workload.

```
cargo fmt --all --check
cargo clippy --workspace --all-targets --locked -- -D warnings
cargo test --workspace --locked
cd apps/desktop
npm ci
npm run check
npm run lint
```

On Linux, add `--exclude copycraft-scsi-win --exclude copycraft-app` to clippy and test.

The tests of the app rewrite `apps/desktop/src/bindings`. Commit that file if it changed. If you touch the app, also run its tests on Windows with `npm run app` and `npm run e2e`.

## Pull requests

1. Fork the repository and branch from `main`.
2. Keep one topic per pull request. The title follows [Conventional Commits](https://www.conventionalcommits.org/), for example `fix(rip): keep confirmed tracks`.
3. The checks *CI passed* and *Security passed* must be green. ARM64 and the tests of the app run after the merge, to keep pull requests quick.
4. Pull requests are squashed, so the title becomes the commit.

You contribute under the license of the project, [GPL-3.0-or-later](LICENSE), and keep the copyright to your work.

If you used AI tools, say so, and only submit what you understand and have tested.

## Releases (maintainers)

1. Set `version` in `Cargo.toml`, `apps/desktop/package.json` and both lock files, and describe the release in `CHANGELOG.md`.
2. Merge that and wait for a green CI on `main`.
3. Tag the commit: `git tag v0.1.0`, then `git push origin v0.1.0`. The release workflow builds the programs and publishes them.
