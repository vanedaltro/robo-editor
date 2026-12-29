Write ESP32 or Arduino code, draw the circuit, and run both together before you touch a wire.

**New in 0.11.0**

- **Your program and a schematic in one simulation.** Name a net after a pin, such as `GPIO25`, and press the button with the chip over the drawing. The program then drives the circuit and reads its voltages, also through a module in Verilog. Start from the new example "Program and circuit". [How to](https://github.com/vanedaltro/robo-editor/blob/main/docs/guide.md#together-with-your-program)
- **Buses:** a Verilog vector such as `q[7:0]` can be one thick wire that shows its number, such as `0x2A`. A click with the probe plots it. [How to](https://github.com/vanedaltro/robo-editor/blob/main/docs/guide.md#buses)
- **Fixed:** a net between two digital modules showed 0 to 1 V. It shows the volts of the modules now.

Good to know: the program sees what the circuit did about 4 to 8 ms later, so a faster reaction belongs into the circuit. The two do not run together in the browser demo yet. An older Solder cannot open a schematic with buses. Automatic tests cover both new features, and buses were also tried in the browser build. Neither was tried by hand in the desktop window yet. Please [report](https://github.com/vanedaltro/robo-editor/issues) what goes wrong.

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
