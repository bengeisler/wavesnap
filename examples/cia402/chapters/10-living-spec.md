# 10. Living drive specifications

**CiA 402:** Drive parameters, state transitions and safety timings often live in spreadsheets or PDFs that drift away from the firmware and PLC code.

**wavesnap:** Accepted snapshots and pictures are plain files in the repository. `cargo wavesnap` reviews changes in the terminal or browser, `--base` and `--strict` guard pull requests in CI, and `cargo doc` embeds the verified tables and SVGs directly into your API documentation.

## Review in the terminal and in the browser

When a drive change makes a test fail, wavesnap writes `.wave.new`, the new picture, and a `.diff.svg` next to the accepted snapshot. Run:

```sh
cargo test -p cia402
cargo wavesnap review
```

Inside `cargo wavesnap review`:

- Move through time and zoom into any signal.
- Press `p` to switch between the pictures of a multi-picture view (`View::also`, as in Chapters 2, 7 and 9).
- Press `a` to accept the new recording (all of its pictures are accepted together), or `r` to reject it.

For a standalone HTML page that you can open in a browser or attach to a pull request, run:

```sh
cargo wavesnap report
```

## Review a whole branch and catch loosened checks in CI

If someone already accepted new snapshots on a feature branch, `cargo test` passes and nothing is pending. Compare the branch against its base instead:

```sh
cargo wavesnap review --base main
```

In CI, add `--strict`:

```sh
cargo wavesnap report --base origin/main --strict
```

`--strict` fails the build if a test now checks *less* than before—for example, if someone widened the following-error tolerance in Chapter 8 (`ch08_csp_and_bus__pp_vs_csp.agree`) or deleted a snapshot test.

## Embed verified pictures in `cargo doc`

Because every accepted snapshot has a `.md` table or `.svg` image next to it—and every `.svg` carries a data mark verified by the test—you can include them straight in rustdoc. In [`src/drive.rs`](../src/drive.rs):

```rust
/// A simulated `CiA` 402 drive with PDS state machine, HM, PP, CSP and holding brake.
///
/// The drive starts in `NotReadyToSwitchOn` and reaches `OperationEnabled` through the
/// standard `CiA` 402 sequence (`0x0006` -> `0x0007` -> `0x000F`):
///
#[cfg_attr(doc, doc = include_str!("../tests/snapshots/ch01_state_machine__power_on.md"))]
///
/// When a mechanical obstacle blocks the axis, the drive reacts to the following error and
/// requires a rising edge on bit 7 of `0x6040` to leave `Fault`:
///
#[cfg_attr(doc, doc = include_str!("../tests/snapshots/ch03_faults_and_brake__fault_reset.svg"))]
```

Build the documentation to inspect them:

```sh
cargo doc -p cia402 --no-deps --open
```

## Verify the tutorial itself

Every Rust snippet, `.wave` excerpt, `.agree` excerpt, Markdown table and image link across all ten chapters is checked by [`tests/ch10_docs.rs`](../tests/ch10_docs.rs). If the drive model or a snapshot changes, the documentation test fails until the prose and pictures match again.

---

[Previous: 9. Torque–speed envelope and position domain](09-envelope-and-position.md) | [Index](../README.md)
