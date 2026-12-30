# Changelog

The changes of `wavesnap` and `cargo-wavesnap`, which are released together. The format follows
[Keep a Changelog](https://keepachangelog.com/en/1.1.0/), the versions follow
[Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [Unreleased]

The first release.

- `wavesnap`: record signals over time, compare them with an accepted snapshot
  (`assert_snapshot`), and draw waveforms and their differences for the terminal and as SVG. How a
  recording is shown (`View`) never makes a test fail. Images can be embedded in the documentation.
- `cargo-wavesnap`: review pending snapshots interactively, with a prompt, or as an HTML report.
