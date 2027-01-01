# cargo-wavesnap

With this tool you review the recordings of [`wavesnap`](https://crates.io/crates/wavesnap), which tests how a system
behaves over time. When such a test fails, it writes the new recording next to the accepted one. `cargo wavesnap review`
shows you both, and you accept or reject the new one:

![](../docs/media/review.gif)

```sh
cargo install cargo-wavesnap
```

## Commands

| Command | What it does |
|---|---|
| `cargo wavesnap review` | goes through all recordings that wait for a review. `?` shows the keys |
| `cargo wavesnap review --plain` | the same without keys: it shows one after the other and asks |
| `cargo wavesnap report --open` | writes a web page with all of them and opens it |
| `cargo wavesnap pending` | lists them |
| `cargo wavesnap accept [FILTER]` | accepts all of them, or only those with `FILTER` in their path |
| `cargo wavesnap reject [FILTER]` | rejects them |
| `cargo wavesnap show FILE` | draws a `.wave` file |
| `cargo wavesnap diff OLD NEW` | draws the differences between two `.wave` files. The exit code is 1 if there are any |

`review`, `report` and `pending` can also [compare a branch](#review-a-branch) with another one.

## The web page

`cargo wavesnap report` writes one HTML file that looks like a pull request. Move the mouse over a plot to read the values
at a time, and drag to zoom in:

![](../docs/media/report.gif)

There are four ways to look at a difference. You can switch with these keys:

| Key | View | |
|---|---|---|
| `1` | Overlay | both recordings in one plot. `f` flips between them, and with the slider one of them fades |
| `2` | Unified | the accepted one above the new one |
| `3` | Split | both side by side |
| `4` | Data | the changed lines of the `.wave` file, as in `git diff` |

`l` and `h` go to the next and the previous recording, `v` marks one as viewed, and `?` shows all keys.

## Review a branch

If a colleague or an agent has changed the code, they have usually accepted the new recordings already. The tests pass, and
nothing waits for your review. In this case, compare their branch with `main`:

```sh
cargo wavesnap review --base main
cargo wavesnap report --base main --open
```

Both run the tests of the branch, but compare them with the recordings that `main` had when the branch started. Your files
stay as they are.

First you see where the branch checks less than before. No failing test tells you about these:

- a tolerance is larger. You see the largest difference it hides, and where the test would have failed before
- a signal is no longer recorded, or a recording ends earlier
- a recording is no longer checked by any test

After that come the recordings that have changed or are new.

With `--strict`, `report` and `pending` fail if the branch checks less than before. Arguments for `cargo test` go at the
end, such as `cargo wavesnap report --base main -- --all-features`.

### In a pull request

CI can attach the web page to every pull request. On GitHub, it opens in the browser:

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

cargo-wavesnap needs Rust 1.88 or newer.

## License

Licensed under either of [Apache License, Version 2.0](LICENSE-APACHE) or
[MIT license](LICENSE-MIT) at your option.
