<!-- written by wavesnap -->

**PDS boot sequence: 0x0006 -\> 0x0007 -\> 0x000F**

0x6040 = plc.controlword, 0x6041 = drive.statusword

| @ \[ms\] | for \[ms\] | 0x6040 | 0x6041 | drive.state | drive.brake_opens |  |  |
|---:|---:|---:|---:|---|---|---|---|
| 0 | 19 | 0x0000 | 0x0210 | NotReadyToSwitchOn | 0 |  |  |
| 19 | 1 |  | 0x0250 | SwitchOnDisabled |  |  |  |
| 20 | 1 | 0x0006 |  |  |  |  |  |
| 21 | 1 |  | 0x0231 | ReadyToSwitchOn |  |  | ┐ power on 72 ms |
| 22 | 9 | 0x0007 |  |  |  |  | │ |
| 31 | 1 |  | 0x0233 | SwitchedOn |  |  | │ |
| 32 | 41 | 0x000f |  |  |  |  | │ |
| 73 | 20 |  |  |  | 1 | ◂ brake opens | ┘ |
| 93 | 27 |  | 0x0637 | OperationEnabled |  |  |  |
| 120 | ■ |  |  |  |  |  |  |
