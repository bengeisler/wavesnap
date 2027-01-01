<!-- written by wavesnap -->

**One recording: state table and PDO handshake**

| @ \[ms\] | for \[ms\] | controlword | statusword | state | brake_opens |
|---:|---:|---:|---:|---|---|
| 0 | 19 | 0x0000 | 0x0210 | NotReadyToSwitchOn | 0 |
| 19 | 1 |  | 0x0250 | SwitchOnDisabled |  |
| 20 | 1 | 0x0006 |  |  |  |
| 21 | 1 |  | 0x0231 | ReadyToSwitchOn |  |
| 22 | 9 | 0x0007 |  |  |  |
| 31 | 1 |  | 0x0233 | SwitchedOn |  |
| 32 | 41 | 0x000f |  |  |  |
| 73 | 20 |  |  |  | 1 |
| 93 | 27 |  | 0x0637 | OperationEnabled |  |
| 120 | ■ |  |  |  |  |
