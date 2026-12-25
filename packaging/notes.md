Write ESP32 code, draw the circuit, and run both together before you touch a wire.

**New in 0.2.0**

- **Schematics with SPICE beside them.** Draw a circuit and its SPICE code appears as you work; change either one and the other follows. ngspice simulates it, with cursors, measurements, frequency response and FFT. In the desktop app and in the terminal.
- **More languages in the editor:** Verilog, SystemVerilog, Verilog-A, Verilog-AMS and SPICE.
- **Your real Arduino libraries** are compiled in the simulator, with SPI and a colour display.
- **Step through your code in the simulator.** The circuit and the motors stop with it.
- **A fuller terminal app:** debugger, search, displays, live pins and an assistant panel.
- **Fixed:** the terminal app no longer keeps running after its window is closed. If you use 0.1.0, please update.

Schematics are new and little used, so please [report](https://github.com/vanedaltro/robo-editor/issues) what goes wrong.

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

**To simulate schematics,** it needs ngspice: `brew install ngspice` on a Mac, `sudo apt install ngspice` on Linux, and on Windows the 64-bit download from [ngspice.sourceforge.io](https://ngspice.sourceforge.io/download.html), unpacked to `C:\Spice64`.

**Only the terminal app:** it is in every package as `solder-cli`. For a Mac there is also `solder-cli-…-macos.tar.gz`.

`SHA256SUMS` has the checksums of all files.
