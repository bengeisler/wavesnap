# cargo-wavesnap

The review tool for [`wavesnap`](https://crates.io/crates/wavesnap), which makes snapshot tests for systems that change over time.

A test compares a new recording with the accepted one. If they differ, it fails, and the new recording waits for a review. There
are two ways out: you accept it, and it replaces the accepted one, or you reject it, and it is deleted. `cargo wavesnap review`
shows you both recordings and lets you decide:

![](../docs/media/review.gif)

If a test compares two recordings with [`assert_agree`](https://docs.rs/wavesnap/latest/wavesnap/fn.assert_agree.html), there
is nothing to accept. You can look at them with the same commands, but the test only passes again if they agree.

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
| `2` | Stacked | the accepted one above the new one |
| `3` | Split | both side by side |
| `4` | Data | the changed lines of the `.wave` file, as in `git diff` |

If a test names the bits of a status word with `View::name_bits`, you see what they mean when you point at the number.

In a long diagram or table, a gray band stands for the rows without a difference. `↑ 10` shows the last ten of them, and `↓ 10` the
first ten.

If signals or messages differ that aren't in the picture, a line below it names them. `show` opens their curves and a sequence
diagram.

`l` and `h` go to the next and the previous recording, `v` marks one as viewed, and `?` shows all keys.

## Review a branch

With `--base`, the recordings of a branch are compared with those of another one, even if they are accepted already. You need
this to review the work of a colleague or an agent: they have usually accepted their recordings, so the tests pass and nothing
waits for a review.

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
