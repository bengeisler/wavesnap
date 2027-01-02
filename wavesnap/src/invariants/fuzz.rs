//! Tries the [rules](super::rules) with the bytes of a fuzzer. It looks for bytes that get to other places in the code.

use super::exact::{self, Path};
use super::program::{Edit, Program};
use super::{rules, types};
use crate::render::{TermOptions, document_diff, terminal_diff};
use crate::{Table, View, diff};

/// Takes numbers from the bytes. After the last one, they are all 0.
struct Bytes<'a>(std::slice::Iter<'a, u8>);

impl Bytes<'_> {
    fn below(&mut self, count: usize) -> usize {
        self.byte() % count
    }

    fn byte(&mut self) -> usize {
        self.0.next().copied().unwrap_or(0).into()
    }

    fn is(&mut self) -> bool {
        self.byte() % 2 == 1
    }

    /// Small ones and large ones.
    fn number(&mut self) -> u32 {
        let [high, low] = [self.byte(), self.byte()];
        u32::try_from(if high < 128 {
            low % 20
        } else {
            (high - 128) << 8 | low
        })
        .unwrap()
    }

    fn program(&mut self, has: fn(&types::Field) -> bool) -> Program {
        let all = types::all();
        let possible: Vec<usize> = (0..all.len()).filter(|i| has(&all[*i])).collect();
        let mut fields: Vec<usize> = (0..=self.below(4))
            .map(|_| possible[self.below(possible.len())])
            .collect();
        fields.sort_unstable();
        fields.dedup();
        let cycles = (0..=self.below(7))
            .map(|_| fields.iter().map(|i| self.below(all[*i].count)).collect())
            .collect();
        Program { fields, cycles }
    }

    fn edit(&mut self) -> Edit {
        Edit {
            cycle: self.byte(),
            field: self.byte(),
            value: self.byte(),
        }
    }

    fn path(&mut self) -> Path {
        let falls = self.is();
        let steps: Vec<(u32, u32)> = (0..=self.below(6))
            .map(|_| (self.number(), self.number()))
            .collect();
        Path::new(&steps, falls)
    }

    fn delay(&mut self) -> Option<usize> {
        self.below(5).checked_sub(1)
    }
}

/// Panics if wavesnap does something wrong. The first byte says which rule this tries.
pub fn check(data: &[u8]) {
    let mut bytes = Bytes(data.iter());
    match bytes.below(13) {
        0 => {
            let old = bytes.program(|_| true);
            let edits: Vec<Edit> = (0..bytes.below(4)).map(|_| bytes.edit()).collect();
            rules::exactly_what_differs_fails(&old, &edits);
        }
        1 => rules::one_value_is_one_line(&bytes.program(|_| true), &bytes.edit()),
        2 => rules::the_past_stays(&bytes.program(|_| true), bytes.byte()),
        3 => rules::signals_are_independent(&bytes.program(|_| true), bytes.byte()),
        4 => {
            let program = bytes.program(|field| field.sample.is_some());
            let (edit, delays) = (bytes.edit(), std::array::from_fn(|_| bytes.delay()));
            let (delay, changes_arrival) = (bytes.delay(), bytes.is());
            rules::exactly_this_message_fails(&program, &edit, &delays, delay, changes_arrival);
        }
        5 => {
            let (field, values) = (bytes.byte(), [bytes.byte(), bytes.byte()]);
            let later = i64::try_from(bytes.below(9)).unwrap() - 4;
            rules::a_step_can_be_a_bit_later(field, values, later, bytes.below(4) as u64);
        }
        6 => {
            rules::nobody_knows_how_long_it_waited(&bytes.program(|_| true), bytes.below(5) as u64);
        }
        7 => {
            let program = bytes.program(|_| true);
            let gaps = std::array::from_fn(|_| bytes.below(29) as u64 + 1);
            let start = u64::from(bytes.number()) * 1_001;
            rules::nobody_knows_the_start_of_the_clock(&program, &gaps, start);
        }
        8 => {
            let path = bytes.path();
            let period = 1 + path.least_step() + bytes.number();
            let trigger = bytes.is().then(|| bytes.number().into());
            exact::time_stamps(&path, period.into(), trigger);
        }
        9 => {
            let path = bytes.path();
            let step = path.least_step() + bytes.number();
            let (is_back, is_duration) = (bytes.is(), bytes.is());
            let piece = bytes.is().then(|| [bytes.number(), bytes.number()]);
            exact::over_a_signal(&path, step, is_back, is_duration, piece);
        }
        10 => {
            let sign = if bytes.is() { 1 } else { -1 };
            let [old, apart, percent, allowed] = [(); 4].map(|()| bytes.number());
            let (old, apart) = (old.cast_signed(), apart.cast_signed());
            let [percent, allowed] = [percent, allowed].map(|x| u16::try_from(x).unwrap());
            exact::tolerance(old * sign, old * sign + apart, percent % 10_001, allowed);
        }
        11 => {
            let mut points: Vec<u32> = (0..3 + bytes.below(5)).map(|_| bytes.number()).collect();
            points.sort_unstable();
            points.dedup();
            let more = points.swap_remove(bytes.below(points.len()));
            points.sort_unstable();
            if !points.is_empty() {
                rules::points_are_independent(&points, more, bytes.is());
            }
        }
        _ => {
            // Nothing is known about the pictures here, except that there is always one.
            let old = bytes.program(|_| true);
            let edits: Vec<Edit> = (0..bytes.below(4)).map(|_| bytes.edit()).collect();
            let (a, b) = (
                old.run(),
                old.with(&edits)
                    .up_to(1 + bytes.below(old.cycles.len()))
                    .run(),
            );
            let d = diff(&a, &b);
            let _ = document_diff(&a, &b, &d, &View::default());
            let _ = terminal_diff(&a, &b, &d, &View::of(Table::all()), &TermOptions::default());
        }
    }
}
