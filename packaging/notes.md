Write ESP32 code, draw the circuit, and run both together before you touch a wire.

**New in 0.8.0**

- **Weak spots:** Solder fails each wire, sensor and motor once and tells you which failures your robot does not survive. [How it works](https://github.com/vanedaltro/robo-editor/blob/main/docs/tests.md#find-the-weak-spots)
- **Rewind:** drag the time bar back to the moment it went wrong, and see the circuit, pins, curves and variables as they were. [How it works](https://github.com/vanedaltro/robo-editor/blob/main/docs/guide.md#rewind)
- **Guided wiring:** one part or wire at a time to plug in on the real breadboard. [How it works](https://github.com/vanedaltro/robo-editor/blob/main/docs/guide.md#build-it-for-real)
- **ESP32-CAM:** a simulated camera sees the 3D world. The new Camera robot template follows a line with it. [How it works](https://github.com/vanedaltro/robo-editor/blob/main/docs/world.md#a-camera-on-the-robot)
- **Your real robot beside the simulated one,** moving in the same 3D world. [How it works](https://github.com/vanedaltro/robo-editor/blob/main/docs/world.md#the-real-robot-beside-it)
- **Schematics from KiCad, and onto the breadboard:** open a schematic of KiCad 6 or later, and let Solder build it with real parts and jumper wires. [How it works](https://github.com/vanedaltro/robo-editor/blob/main/docs/guide.md#from-a-schematic-to-the-breadboard)
- **New parts:** op-amps, a comparator, the 555 timer and coils, so filters, oscillators and switching converters work on the breadboard. [How they work](https://github.com/vanedaltro/robo-editor/blob/main/docs/guide.md#op-amps-comparators-and-the-555)

Good to know: the camera code has not run on a real ESP32-CAM, and the 3D world has not shown a real robot yet, only recorded wheel steps from the simulator. Guided wiring does not check what you plugged in, so compare it with the drawing before you connect power. Going back in time is in the desktop app and the browser demo, not in the terminal. Most of the new parts were used in the browser version, not yet in the desktop window. Please [report](https://github.com/vanedaltro/robo-editor/issues) what goes wrong.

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
