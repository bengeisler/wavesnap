# Changelog

The changes of `wavesnap` and `cargo-wavesnap`, which are released together. The format follows
[Keep a Changelog](https://keepachangelog.com/en/1.1.0/), the versions follow
[Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [Unreleased]

The first release.

- `wavesnap`: record signals and messages over time, compare them with an accepted snapshot
  (`assert_snapshot`), and show them and their differences as curves (`Plot`), as a table with a row per
  change (`Table`), as a sequence diagram (`Sequence`), or with a `Representation` of your own. How a recording is shown (`View`) never
  makes a test fail. The pictures can be embedded in the documentation.
- `cargo-wavesnap`: review pending snapshots interactively, with a prompt, or as an HTML page with overlay, unified and
  split views, where one can zoom and read values. `--base main` shows
  everything a branch has changed, even if it is accepted already, and what it checks less than before.
