Write ESP32 or Arduino code, draw the circuit, and run both together before you touch a wire.

**New in 0.10.0**

- **Schematics simulate with nothing to install.** The simulator [Ohmic](https://github.com/CyberdyneCorp/ohmic), written in Rust, is now part of Solder. It works in the [browser demo](https://vanedaltro.github.io/robo-editor/demo/) too.
- **Verilog in a circuit:** a module in Verilog, SystemVerilog, Verilog-A or Verilog-AMS can be a part of the schematic, beside resistors and transistors. [How to](https://github.com/vanedaltro/robo-editor/blob/main/docs/guide.md#verilog-in-a-circuit)
- **A second opinion:** if you have ngspice, choose it with the arrow beside **Run**, or with `solder-cli spice run --simulator ngspice`. [What each one can do](https://github.com/vanedaltro/robo-editor/blob/main/docs/guide.md#a-second-simulator)
- **If you used ngspice until now:** Ohmic is the new default. Choose ngspice once, and Solder remembers it. Circuits with `.control` scripts or compiled models still need it.
- **Fixed:** `pulseIn()` in the simulator could be more than 100 µs off on a busy computer. `solder-cli machine new` could write into a folder above when a circuit file was there.

Good to know: the program of your ESP32 and an Ohmic circuit do not run in one simulation yet. Ohmic is young, so ask ngspice as well when a result matters. On the six examples of Solder both agree. The list for choosing the simulator was not yet tried by hand in the desktop window. Please [report](https://github.com/vanedaltro/robo-editor/issues) what goes wrong.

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
