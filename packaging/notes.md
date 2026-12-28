Write ESP32 code, draw the circuit, and run both together before you touch a wire.

**New in 0.7.0**

- **Break it on purpose:** loosen or cut a wire, drain the battery, block a motor or make a sensor noisy while you simulate, and see what your program does. Robot tests can do it too. [How it works](https://github.com/vanedaltro/robo-editor/blob/main/docs/guide.md#break-it-on-purpose)
- **Compare with the real robot:** Solder draws what your robot really did behind the simulated curves, and finds motor settings that bring the two together. [How it works](https://github.com/vanedaltro/robo-editor/blob/main/docs/guide.md#compare-with-the-real-robot)
- **Battery life:** see how long a battery lasts, also for sketches that sleep and wake by a timer or a pin. [How it works](https://github.com/vanedaltro/robo-editor/blob/main/docs/guide.md#batteries-and-sleep)
- **Networking:** simulated Arduino sketches reach real servers with web requests, MQTT and secure connections that check who answers. [How it works](https://github.com/vanedaltro/robo-editor/blob/main/docs/guide.md#the-network)
- **Signal generator:** sine, square, triangle and sawtooth waves for trying filters, inputs and interrupts.
- **Schematics from the breadboard, and for KiCad:** one click draws your circuit as a schematic. Every schematic can go to KiCad 8 or later, and there is a list of the parts to buy. [How it works](https://github.com/vanedaltro/robo-editor/blob/main/docs/guide.md#as-a-schematic)

Good to know: the comparison was tried with recordings from the simulator, not yet with a real motor, and battery and sleep figures were not checked against a real board. The current of the radio is not counted. Before you make a board in KiCad, choose footprints and compare the pins with the data sheets. Most of the new parts were used in the browser version, not yet in the desktop window. Please [report](https://github.com/vanedaltro/robo-editor/issues) what goes wrong.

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
