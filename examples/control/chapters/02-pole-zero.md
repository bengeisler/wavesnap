# 2. The Pole-Zero plot (*Pol-Nullstellenplot*)

**Control engineering:** A transfer function `G(s) = num(s) / den(s)` is characterized by its **poles** (roots of `den(s)`, drawn as `×`) and **zeros** (roots of `num(s)`, drawn as `○`) in the complex `s`-plane. The real part `-sigma` sets how fast oscillations decay, and the imaginary part `±wd` sets how fast they oscillate. Every pole must stay in the left half-plane (`Re(s) < 0`) for the system to be stable.

**wavesnap:** We build our first custom diagram type, `PoleZeroPlot`, by implementing `Representation` with `row.xy_points`, `Symbol::Cross`, `Symbol::Circle`, `.reference` and `.window`. When poles move in a diff, wavesnap connects the old `×` to the new `×` with a thin line.

## Concept

Look at the two complex poles of the PT2 plant from Chapter 1 (`wn = 20 rad/s`):

- At `zeta = 0.70`, the poles sit at `-14.00 ± 14.28j 1/s`—right on the `±45°` damping cone (`zeta = 0.707`).
- Lowering `zeta` swings the poles along a circle of radius `20 1/s` towards the imaginary axis `Re(s) = 0`.
- Crossing `Re(s) = 0` into the right half-plane makes the system unstable.

## Build `PoleZeroPlot` as a custom `Representation`

`PoleZeroPlot` takes signal prefixes for poles (`["p0", "p1"]`), zeros (`["z0"]`), and an optional guide curve (`"zeta_07"`). Because every signal ends in `.re` and `.im` with unit `1/s`, wavesnap labels the axes `re [1/s]` and `im [1/s]`, keeps both axes at equal scale, and puts `p0`, `p1`, `z0` and `zeta_07` next to their shapes:

```rust
impl Representation for PoleZeroPlot {
    fn output(&self) -> Output {
        Output::Drawing
    }

    fn draw(&self, _: &Section, row: &mut Row) {
        let Some((&first, rest)) = self.poles.split_first() else {
            return;
        };
        let mut plane = row.xy_points(
            &format!("{first}.re"),
            &format!("{first}.im"),
            Symbol::Cross,
        );
        for pole in rest {
            plane = plane.points(&format!("{pole}.re"), &format!("{pole}.im"), Symbol::Cross);
        }
        for zero in &self.zeros {
            plane = plane.points(&format!("{zero}.re"), &format!("{zero}.im"), Symbol::Circle);
        }
        if let Some(guide) = self.reference {
            plane = plane.reference(&format!("{guide}.re"), &format!("{guide}.im"));
        }
        if let Some([x, y]) = self.window {
            plane.window(x, y);
        }
    }

    fn check(&self, _: &Recording) -> Result<(), String> {
        if self.poles.is_empty() {
            return Err("a pole-zero plot needs at least one pole".into());
        }
        Ok(())
    }
}
```

Here is the accepted `s`-plane plot for `wn = 20 rad/s`, `zeta = 0.70`, and a zero at `-15`:

![](../tests/snapshots/ch02_pole_zero__s_plane_pz.svg)

The `.wave` file stores only the complex coordinates—the `×` and `○` symbols belong to `PoleZeroPlot`:

```text
@0
  p0.im=14.28
  p0.re=-14.00
  p1.im=-14.28
  p1.re=-14.00
  z0.im=0.00
  z0.re=-15.00
```

## What goes wrong 1: lower damping pulls poles towards `Re(s) = 0`

When `zeta` drops from `0.70` to `0.18` (the ringing step response from Chapter 1), `p0` and `p1` move from `-14.00 ± 14.28j` to `-3.60 ± 19.67j`, leaving the `zeta = 0.707` cone. In the diff, a line connects each old red `×` to its new green `×`:

![](../changes/ch02_poles_shift.svg)

## What goes wrong 2: crossing into the right half-plane

With negative damping (`zeta = -0.10`), both poles cross `Re(s) = 0` to `+2.00 ± 19.90j`—an unstable system whose oscillations grow without bound:

![](../changes/ch02_unstable_poles.svg)

---

[Previous: 1. Step response and damping](01-time-domain.md) | [Index](../README.md) | [Next: 3. Root Locus](03-root-locus.md)
