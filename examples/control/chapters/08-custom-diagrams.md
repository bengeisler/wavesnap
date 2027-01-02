# 8. Building your own diagram type

This chapter sums up how `PoleZeroPlot`, `RootLocus`, `BodePlot`, `MarginTable` and `NyquistPlot` were built in [`tests/diagrams/mod.rs`](../tests/diagrams/mod.rs), and the rules to keep in mind when you write your own `Representation`.

## Why declarative blocks instead of raw SVG

Every `Representation` implements at most four methods:

| Method | Purpose |
|---|---|
| `output(&self) -> Output` | `Output::Table` (rows of cells) or `Output::Drawing` (curves, XY planes or message arrows). |
| `sections(&self, recording: &Recording) -> Vec<Cut>` | Where each row starts (only needed for tables or message diagrams). |
| `draw(&self, section: &Section, row: &mut Row)` | Names the signals and options via `Row` blocks (`curve`, `xy`, `xy_points`, `value`, `note`, `bar`, `marker`, `ruler`, ...). |
| `check(&self, recording: &Recording) -> Result<(), String>` | Optional validation of your diagram's own configuration (panics early if a test configures it wrongly). |

You never format numbers, compute SVG coordinates, or draw diff colors yourself. Because wavesnap owns the rendering of every block:

- Your diagram works in **SVG**, in the **terminal**, and in **`cargo wavesnap report`** automatically.
- Snapshot diffs, tolerances, close-ups and `assert_agree` pairs work with zero extra code.
- A bug in your `Representation` can never draw a false value or hide a data difference—what you leave out (or clip with `.window(...)`) is always reported below the picture.

## Combining building blocks on a 2D plane

One `row.xy(x, y)` or `row.xy_points(x, y, symbol)` call creates one 2D coordinate plane. Chaining methods adds more series to **that same plane**:

| Method on `Xy` | Use it for |
|---|---|
| `.path(x, y)` | Another trajectory on the same plane (Root Locus branches `p1`, `p2`). |
| `.points(x, y, Symbol::Cross \| Circle \| Dot)` | Disconnected symbols without a connecting line (poles `×`, zeros `○`, Nyquist critical point `(-1, 0)`). |
| `.reference(x, y)` | Thin guide curve with its own `x` and `y` (unit circle `|z| = 1`, `|L| = 1`, `zeta = 0.707` damping rays). |
| `.window([x0, x1], [y0, y1])` | Fixed view window that clips far-away points (Type-1 Nyquist integrator tail) and falls back to curves if a failure lies outside. |
| `.range_x` / `.range_y` | Minimum axis extent that expands if data goes beyond it (cannot be combined with `.window`). |

Every second `row.xy(...)` call creates a separate stacked plane below the first.

## Signal naming conventions that pay off

1. **Shared suffixes (`L.re` / `L.im`, `p0.re` / `p0.im`, `unit.re` / `unit.im`):** When every signal on a 2D plane ends with the same two suffixes, wavesnap labels the axes `re` and `im` and puts the prefix (`L`, `p0`, `unit`) directly next to each curve or point.
2. **Equal aspect ratio:** Give both axes the same unit (`1/s` in the `s`-plane) or no unit at all (Nyquist and `z`-plane). wavesnap then keeps both axes at the same scale so circles stay round.
3. **Stable signal names across sweeps:** Because wavesnap compares signals by name, keep each pole on its own signal (`p0`, `p1`, `p2`) using deterministic ordering or branch tracking (`match_branches`) so roots never swap between runs.
4. **Reference geometry is recorded data:** Record the unit circle, damping rays, `0 dB` / `-180°` limits and `(-1, 0)` as signals rather than hardcoding magic lines in the view. That way the view stays a pure lens on the recording.

## Pairing diagrams with `View::also`

One recording can feed several custom diagrams at once:

```rust
fn bode_and_margins_view() -> View {
    View::of(BodePlot)
        .also("margins", MarginTable)
        .also("nyquist", NyquistPlot::window([-2.2, 1.2], [-2.2, 1.2]))
        .title("Open-loop PI + PT2: Bode plot, stability margins, and Nyquist diagram")
}
```

The `.wave` file is stored once, one review accepts all three pictures, and signals shown in one picture are not listed as missing below the others.

---

[Previous: 7. One bug in four views](07-four-views.md) | [Index](../README.md)
