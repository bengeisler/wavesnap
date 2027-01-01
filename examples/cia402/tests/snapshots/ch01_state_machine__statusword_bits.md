<!-- written by wavesnap -->

**Statusword bits (0x6041) during power-on**

0x6041 = drive.statusword

| @ \[ms\] | for \[ms\] | 0x6041 | drive.state |
|---:|---:|---:|---|
| 0 | 19 | 0b0000_0010_0001_0000 | NotReadyToSwitchOn |
| 19 | 2 | 0b0000_0010_0101_0000 | SwitchOnDisabled |
| 21 | 10 | 0b0000_0010_0011_0001 | ReadyToSwitchOn |
| 31 | 62 | 0b0000_0010_0011_0011 | SwitchedOn |
| 93 | 27 | 0b0000_0110_0011_0111 | OperationEnabled |
| 120 | ■ |  |  |

not shown: plc.controlword, drive.brake_opens
