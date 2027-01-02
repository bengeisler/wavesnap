//! A simulated `CiA` 402 vertical servo axis (1 ms cycle) for the flagship wavesnap tutorial.
//!
//! Each cycle, the drive works on the `RxPDO` that the controller sent in the previous cycle.
//! This models the 1-cycle transport delay of a real `EtherCAT` or `CANopen` fieldbus.

mod drive;
pub mod od;
mod planner;

pub use drive::{Drive, DriveConfig};
pub use od::{Mode, QuickStopOption, RxPdo, State, TxPdo};
pub use planner::Planner;

/// Seconds per fieldbus cycle (1 ms).
pub const DT: f64 = 0.001;

/// A `CiA` 402 drive coupled to a 1-cycle fieldbus delay.
#[derive(Debug)]
pub struct Axis {
    pub drive: Drive,
    /// `RxPDO` arriving at the drive in the next cycle.
    in_flight: RxPdo,
    /// Most recent `TxPDO` produced by the drive.
    pub tx: TxPdo,
}

impl Axis {
    #[must_use]
    pub fn new(config: DriveConfig) -> Self {
        let drive = Drive::new(config);
        let tx = drive.tx_pdo();
        Self {
            drive,
            in_flight: RxPdo::default(),
            tx,
        }
    }

    /// Runs one 1 ms bus cycle: the drive processes the previous cycle's `rx`, and `next_rx`
    /// is queued for the next cycle.
    pub fn cycle(&mut self, next_rx: RxPdo) -> TxPdo {
        self.drive.cycle(self.in_flight);
        self.in_flight = next_rx;
        self.tx = self.drive.tx_pdo();
        self.tx
    }

    /// Brings the drive from `NotReadyToSwitchOn` to `OperationEnabled` in `mode`.
    ///
    /// # Panics
    /// If the drive does not reach `OperationEnabled` within 500 ms.
    pub fn enable(&mut self, mode: Mode) -> u64 {
        let mut t = 0;
        let mut rx = RxPdo {
            mode,
            ..RxPdo::default()
        };
        while self.drive.state != State::OperationEnabled || self.drive.mode_display != mode {
            rx.controlword = match self.drive.state {
                State::NotReadyToSwitchOn => 0x0000,
                State::ReadyToSwitchOn => od::cw::SWITCH_ON_CMD,
                State::SwitchedOn | State::OperationEnabled => od::cw::ENABLE_OP_CMD,
                _ => od::cw::SHUTDOWN,
            };
            self.cycle(rx);
            t += 1;
            assert!(
                t < 500,
                "drive failed to enable in state {:?}",
                self.drive.state
            );
        }
        t
    }
}
