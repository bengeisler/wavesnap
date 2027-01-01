<!-- written by wavesnap -->

| @ \[ms\] | for \[ms\] | step | state | brake_opens |  |
|---:|---:|---|---|---|---|
| 0 | 24 | SwitchOn | NotReadyToSwitchOn | 0 |  |
| 24 | 1 |  | SwitchOnDisabled |  |  |
| 25 | 10 |  | ReadyToSwitchOn |  |  |
| 35 | 41 |  | SwitchedOn |  |  |
| 76 | 20 |  |  | 1 |  |
| 96 | 562 | FindSwitch | OperationEnabled |  | ┐ homing 734 ms |
| 658 | 172 | LeaveSwitch |  |  | ┘ |
| 830 | 695 | Move |  |  | ◂ the axis is at zero |
| 1525 | 200 | InPosition |  |  |  |
| 1725 | 1 | Stopped |  |  |  |
| 1726 | 274 |  | ReadyToSwitchOn | 0 |  |
| 2000 | ■ |  |  |  |  |
