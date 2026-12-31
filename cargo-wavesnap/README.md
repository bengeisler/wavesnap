# cargo-wavesnap

Reviews the snapshots of [`wavesnap`](https://crates.io/crates/wavesnap), snapshot
testing for signals over time. A failing `assert_snapshot` writes the new recording next to the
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
| `cargo wavesnap report [--open]` | write one HTML page with all of them, see [below](#the-report) |
| `cargo wavesnap review --base main` | review what a branch has changed, even if it is accepted already; also for `pending` and `report` |
| `cargo wavesnap show FILE` | draw a snapshot file |
| `cargo wavesnap diff OLD NEW` | draw the differences between two files; exit code 1 if they differ |

## The report

One HTML file with all snapshots there are to review, arranged like a pull request. In a plot, the mouse shows the
values at a time, and dragging measures a stretch and zooms in. What is too small to see is shown again as a close-up.

| Key | View | |
|---|---|---|
| `1` | Overlay | the accepted and the new in one graph. With the slider or `a` `s` `d`, one of them becomes faint; `f` flips between them |
| `2` | Unified | the accepted above the new |
| `3` | Split | side by side |
| `4` | Data | the differences in the `.wave` file, as in `git diff` |

`l` and `h` go to the next and the previous snapshot, `v` marks one as viewed, and `?` shows all keys.

## Reviewing a branch

If someone else wrote the code, a colleague or an agent, they have accepted their snapshots already: the
tests pass and nothing is pending. Compare with the branch `main` instead:

```sh
cargo wavesnap review --base main
cargo wavesnap report --base main --open
```

Both run the tests against the snapshots where the branch started from `main`, whatever it has accepted since, and
change no files of the project. First comes what is checked less than before, which no failing test tells:

- a larger tolerance, with the largest difference it hides. The picture has the old tolerance, and marks where
  the test would have failed with it
- a signal that is no longer recorded, or a recording that ends earlier
- a snapshot that no test checks any more

Then come changed and new snapshots. With `--strict`, `report` and `pending` fail (exit code 1) if something is
checked less. Arguments for `cargo test` go at the end: `cargo wavesnap report --base main -- --all-features`.

### In a pull request

The report is one HTML file, so CI can attach it. On GitHub it opens in the browser:

```yaml
on: pull_request
jobs:
  snapshots:
    runs-on: ubuntu-latest
    steps:
      - uses: actions/checkout@v7
        with:
          fetch-depth: 0 # the whole history, to find where the branch started
      - run: cargo install cargo-wavesnap
      - run: cargo wavesnap report --base origin/${{ github.base_ref }}
      - uses: actions/upload-artifact@v7
        with:
          path: target/wavesnap/report.html
          archive: false
```

On Bitbucket:

```yaml
pipelines:
  pull-requests:
    '**':
      - step:
          image: rust
          clone:
            depth: full
          script:
            - git fetch origin "+refs/heads/$BITBUCKET_PR_DESTINATION_BRANCH:refs/remotes/origin/base"
            - cargo install cargo-wavesnap
            - cargo wavesnap report --base origin/base
          artifacts:
            - target/wavesnap/report.html
```

Needs Rust 1.88 or newer.

## License

Licensed under either of [Apache License, Version 2.0](LICENSE-APACHE) or
[MIT license](LICENSE-MIT) at your option.
