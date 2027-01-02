# Changelog

The changes of `wavesnap` and `cargo-wavesnap`, which are released together. The format follows
[Keep a Changelog](https://keepachangelog.com/en/1.1.0/), the versions follow
[Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [Unreleased]

The first release.

- `wavesnap` records signals, messages and log entries over time, and compares them with an accepted recording. It shows them,
  and what has changed, as curves, as states with arrows between them, as an XY plot, as a table, as a sequence diagram, or in a way that you define yourself. One recording can
  have several pictures, and they can also be part of your documentation. Instead of over time, it can also compare over a signal, such as the position of a press.
  Measurements with time stamps can be recorded as well, and a trigger says where a recording starts and ends. Two recordings
  can also be compared with each other, such as the measurement of a machine and its simulation. Numbers can have a tolerance,
  also as a percentage.
- `cargo-wavesnap` reviews new recordings in the terminal or as a web page. It can also review a branch whose recordings are
  already accepted, and shows where it checks less than before.
