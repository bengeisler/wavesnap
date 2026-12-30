# cargo-wavesnap

Reviews the waveform snapshots of [`wavesnap`](https://crates.io/crates/wavesnap), snapshot
testing for signals over time. A failing `assert_snapshot` writes the new waveform next to the
accepted one; this tool shows both and accepts or rejects the change.

```sh
cargo install cargo-wavesnap
cargo wavesnap review
```

| Command | |
|---|---|
| `cargo wavesnap pending` | list the snapshots waiting for review |
| `cargo wavesnap review` | review them interactively: list, diff, time cursor, zoom (`?` shows the keys) |
| `cargo wavesnap review --plain` | one diff at a time with a prompt |
| `cargo wavesnap accept [FILTER]` | accept all whose path contains `FILTER` |
| `cargo wavesnap reject [FILTER]` | delete them instead |
| `cargo wavesnap report [--open]` | write one HTML page with all of them |
| `cargo wavesnap show FILE` | draw a snapshot file |
| `cargo wavesnap diff OLD NEW` | draw the differences between two files; exit code 1 if they differ |

Needs Rust 1.88 or newer.

## License

Licensed under either of [Apache License, Version 2.0](LICENSE-APACHE) or
[MIT license](LICENSE-MIT) at your option.
