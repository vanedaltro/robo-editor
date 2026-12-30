Write ESP32 or Arduino code, draw the circuit, and run both together before you touch a wire.

**New in 0.12.0**

- **Write a chip and wire it to your program.** A file in Verilog, SystemVerilog, Verilog-A or Verilog-AMS is now a part on the breadboard: its ports are legs, and its parameters are dials. Your program can be its clock and read what it does, also with interrupts. Start from the new example "Verilog block". [How to](https://github.com/vanedaltro/robo-editor/blob/main/docs/parts.md#a-part-in-verilog)
- **New block:** describe a module in one line, such as `counter(clk) -> q[3:0]`, and Solder writes a first version that works. The button is in the parts list of the breadboard and over a schematic, and the terminal app has it in its command list. [How to](https://github.com/vanedaltro/robo-editor/blob/main/docs/guide.md#verilog-in-a-circuit)
- **In the browser too:** a program and a schematic run together in the [browser demo](https://vanedaltro.github.io/robo-editor/demo/).

Good to know: a chip in Verilog with a clock of 20 kHz or more can run slower than real time. Stepper motor drivers, LED strips and text displays listen only to pins of the board, not to such a chip. When a schematic goes back onto the breadboard, your own parts are left out, and Solder says so. Automatic tests cover the new features, and they were tried in a browser build. They were not tried by hand in the desktop window yet. Please [report](https://github.com/vanedaltro/robo-editor/issues) what goes wrong.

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
