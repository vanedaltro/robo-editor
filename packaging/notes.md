Write ESP32 or Arduino code, draw the circuit, and run both together before you touch a wire.

**New in 0.13.0**

- **Motors, sensors and batteries by their equations.** Describe one in Verilog-A, and the motor turns a wheel of the simulated robot, and the sensor sees what is in front of it. **New block** in the parts list of the breadboard has a gear motor, an infrared distance sensor and a battery to begin with. Drivers with PWM, transistors and diodes work with them. [How to](https://github.com/vanedaltro/robo-editor/blob/main/docs/parts.md#motors-sensors-and-batteries-in-verilog-a)
- **Draw a chip.** The state machine editor writes SystemVerilog too, as a Moore or a Mealy machine, with the names and notes of your drawing as comments. The module is then a chip on the breadboard and a part for schematics. [How to](https://github.com/vanedaltro/robo-editor/blob/main/docs/machines.md#a-chip-in-systemverilog)

Version 0.12.0 came shortly before, with [chips in Verilog on the breadboard](https://github.com/vanedaltro/robo-editor/blob/main/docs/parts.md#a-part-in-verilog) and new blocks from one line.

Good to know: a state machine in SystemVerilog does not light up its state while it runs, and its modules were not tried on an FPGA yet. A motor in Verilog-A needs a way to the board's ground. Automatic tests cover the new features, and they were tried in a browser build. They were not tried by hand in the desktop window yet. Please [report](https://github.com/vanedaltro/robo-editor/issues) what goes wrong.

| Your computer | Download |
| --- | --- |
| **Mac** (Apple or Intel, macOS 12 or newer) | `solder-…-macos.dmg` |
| **Windows** 10 or 11 | `solder-…-windows-x64-setup.exe`, or the `.zip` without installing |
| **Ubuntu, Debian** | `solder-…-linux-amd64.deb` |
| **Raspberry Pi and other ARM Linux**, 64-bit | `solder-…-linux-arm64.deb` |
| **Other Linux** | `solder-…-linux-….tar.gz` |

**The first start.** The programs are not signed with a paid certificate, so your computer warns you once:

- **Mac:** open Solder, close the warning, then press **Open Anyway** in System Settings, Privacy & Security.
- **Windows:** press **More info**, then **Run anyway**.

**To simulate,** Solder needs a C++ compiler: `xcode-select --install` on a Mac, `sudo apt install clang` on Linux, and `winget install BrechtSanders.WinLibs.POSIX.UCRT` on Windows. To upload to a board, Solder offers to install PlatformIO.

**Only the terminal app:** it is in every package as `solder-cli`. For a Mac there is also `solder-cli-…-macos.tar.gz`.

`SHA256SUMS` has the checksums of all files.
