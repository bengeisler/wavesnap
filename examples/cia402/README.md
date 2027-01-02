# CiA 402 with wavesnap

This tutorial teaches two things at once: the CiA 402 drive profile (IEC 61800-7-201) and every feature of wavesnap. Each chapter introduces one part of CiA 402 and the wavesnap view that makes it easy to read. It then breaks one subtle rule of the standard and shows the failure as a picture.

The system under test is a simulated vertical servo axis in [`src`](src) with a 1 ms fieldbus cycle. The drive executes the RxPDO from the previous cycle, as on EtherCAT or CANopen. Every code block, table and picture in the chapters comes directly from the tests in [`tests`](tests).

## Chapters

| # | Chapter | CiA 402 | wavesnap |
|---:|---|---|---|
| 1 | [The PDS state machine](chapters/01-state-machine.md) | `0x6040` / `0x6041`, boot sequence `0x0006` -> `0x0007` -> `0x000F` | `Recorder`, `sample!`, groups, `Table`, `Radix::Hex` & `Bin`, `abbreviate` |
| 2 | [The master–drive handshake](chapters/02-handshake.md) | PDO latency, lost PDO frame, statusword masks, DC-bus voltage check | `Register`, `SequenceDiagram`, `send_with`/`arrive`, `explain_states`, `explain`, `ruler`, `Table::all`, `View::also` |
| 3 | [Faults, reset and the holding brake](chapters/03-faults-and-brake.md) | `FaultReactionActive`, `0x603F`, bit-7 rising-edge reset, vertical brake hold | `log`, `Register` parts in `Plot::of`, `Edge::rise`/`becomes` on bits & states, `trigger`, close-ups |
| 4 | [Quick Stop and `0x605A`](chapters/04-quick-stop.md) | Active-low bit 2, option codes `0`, `2` and `6` (coast, ramp, stay and resume) | `Plot::of`, `reference`, `range`, `Interpolation::Linear`, `Edge::fall` on a register bit |
| 5 | [Modes of operation](chapters/05-modes.md) | `0x6060` request vs. `0x6061` confirmation, switching only at standstill | Custom `Output::Drawing` `Representation`, `Section::real`, signal markers next to arrows |
| 6 | [Homing mode (`HM`)](chapters/06-homing.md) | Mode 6, Method 17, `0x607C` home offset, unhomed position, bit 12 and bit 13 | `Option<f64>` (`x`), `Edge::defined`, `View::explain` |
| 7 | [Profile Position (`PP`)](chapters/07-profile-position.md) | Mode 1, bit 4 <-> bit 12 set-point handshake, bit 5 `change_set_immediately` | Custom `Output::Table` `Representation`, `Section::int`, `row.note`, `row.bar`, mode-extended `Register`, `View::also` |
| 8 | [Cyclic Synchronous Position (`CSP`) and bus traffic](chapters/08-csp-and-bus.md) | Mode 8 vs. Mode 1, transport lag, lost cyclic PDO frames | `assert_agree`, tolerances, `Plot::difference`, `document_pair`, >100 messages with custom columns |
| 9 | [Torque–speed envelope and position domain](chapters/09-envelope-and-position.md) | Datasheet torque curve, mechanical bind at any speed, modulo 360° axis | `XyPlot` (`reference`, `range_x`/`y`, `marker`, `ruler`, `polar`), `Plot::xy`, `Recorder::over` (`every`, `modulo`, `hold`) |
| 10 | [Living drive specifications](chapters/10-living-spec.md) | Keeping drive behavior verified in pull requests and documentation | `cargo wavesnap review`, `report`, `--base`, `--strict`, `cargo doc` embedding |

## Run it yourself

```sh
cargo test -p cia402
cargo doc -p cia402 --no-deps --open
```

To see a review in action, change a default in [`DriveConfig::default()`](src/drive.rs) (for example `brake_opens_after` or `gain`), run `cargo test -p cia402`, and inspect the result with `cargo wavesnap review`.
