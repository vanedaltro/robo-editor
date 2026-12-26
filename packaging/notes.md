Write ESP32 code, draw the circuit, and run both together before you touch a wire.

**New in 0.4.0**

- **State machines:** draw states and transitions, and Solder writes clean C++ or C for your sketch. It finds mistakes such as a state that nothing leads to, never overwrites your own files, and lights up the current state while you simulate. In the terminal, `solder-cli machine` does the same from a file.
- **Debugging in the simulator:** breakpoints can have a condition, a count or a text to write, and they are kept with the project. Run to the cursor, see values beside the code, change variables, and stop when a pin changes.
- **Easier schematic wiring:** place junctions on a wire and start new wires from them. Wires find pins that are close by.
- **Your own parts:** describe a missing sensor or module in one small file and share it.

State machines and schematics have been drawn in the browser version only, not yet in the desktop window, and the generated code has not run on a real board yet. Please [report](https://github.com/vanedaltro/robo-editor/issues) what goes wrong.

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
