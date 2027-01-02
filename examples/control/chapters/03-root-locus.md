# 3. Root Locus (*Wurzelortskurve*)

**Control engineering:** Closing a feedback loop with scalar gain `K` moves the closed-loop poles along continuous curves in the `s`-plane: the roots of `den(s) + K * num(s) = 0`. A **Root Locus** plots those branches as `K` increases from `0` to high gain, showing at a glance whether high gain drives the loop unstable.

**wavesnap:** Recording `over("K")` compares poles at equal controller gain `K`. Our custom `RootLocus` `Representation` draws multiple simultaneous pole branches on one shared plane via `row.xy(...).path(...)`, marks open-loop zeros with `.points(..., Symbol::Circle)`, and places `K` markers on every branch.

## Concept

Consider the third-order open-loop plant `G(s) = 1 / (s * (s + 4) * (s + 20))`:

- With pure proportional feedback (`K * 12`), two branches start at `0` and `-4`, break away from the real axis, and eventually cross `Re(s) = 0` into the unstable right half-plane.
- Adding a PD zero at `s = -12` (`K * (s + 12)`) attracts the third branch to `-12` and bends the complex pair back to the left, keeping the loop stable at every gain `K`.

## Track branches consistently over `K`

Because wavesnap compares signals by name (`p0.re`, `p1.re`, `p2.re`), each branch must keep its own name from one `K` step to the next. `match_branches` orders each step's roots to minimize total distance from the previous step:

```rust
    let mut rec = Recorder::new(Timebase::ticks());
    rec.over("K");
    let mut prev = tf.closed_loop_poles(0.0);

    for t in 0..=240_u32 {
        // Cubic spacing gives fine steps near K = 0 and reaches high gains smoothly.
        let k = (f64::from(t) / 240.0).powi(3) * 260.0;
        let poles = match_branches(&prev, &tf.closed_loop_poles(k));
        prev.clone_from(&poles);
```

## Build `RootLocus` as a custom `Representation`

`RootLocus` starts one 2D plane with `row.xy("p0.re", "p0.im")`, adds the remaining branches with `.path(...)`, adds open-loop zeros with `.points(..., Symbol::Circle)`, and attaches `Edge::above("K", k)` markers—which wavesnap automatically places on *every* branch:

```rust
impl Representation for RootLocus {
    fn output(&self) -> Output {
        Output::Drawing
    }

    fn draw(&self, _: &Section, row: &mut Row) {
        let Some((&first, rest)) = self.branches.split_first() else {
            return;
        };
        let mut plane = row.xy(&format!("{first}.re"), &format!("{first}.im"));
        for branch in rest {
            plane = plane.path(&format!("{branch}.re"), &format!("{branch}.im"));
        }
        for zero in &self.zeros {
            plane = plane.points(&format!("{zero}.re"), &format!("{zero}.im"), Symbol::Circle);
        }
        if let Some([x, y]) = self.window {
            plane.window(x, y);
        }
        for &k in &self.gain_marks {
            row.marker(&format!("K = {k}"), Edge::above("K", k));
        }
    }

    fn check(&self, _: &Recording) -> Result<(), String> {
        if self.branches.is_empty() {
            return Err("a root locus needs at least one pole branch".into());
        }
        Ok(())
    }
}
```

With the D-zero at `-12`, `p2` moves from `-20` into the zero at `-12`, while `p0` and `p1` curve left around it and stay safely in the left half-plane at both `K = 20` and `K = 120`:

![](../tests/snapshots/ch03_root_locus__root_locus.svg)

## What goes wrong: removing the D-zero

Without the zero at `-12`, `p0` and `p1` bend right instead of left and cross `Re(s) = 0` at `K = 160` (marked right on the crossing). Because `zero.re` and `zero.im` were removed from the recording, wavesnap also reports them below the diagram:

![](../changes/ch03_root_locus_unstable.svg)

---

[Previous: 2. The Pole-Zero plot](02-pole-zero.md) | [Index](../README.md) | [Next: 4. Frequency response and the Bode plot](04-bode.md)
