Write ESP32 code, draw the circuit, and run both together before you touch a wire.

**New in 0.5.0**

- **A world for the robot:** build a floor with walls, boxes, ramps, lines and lamps, as a plan or in 3D. The motors of your simulated circuit drive the robot through it, and its distance, line, light and motion sensors see what is around it. You can pick up the running robot and put it elsewhere. [How it works](https://github.com/vanedaltro/robo-editor/blob/main/docs/world.md)
- **A new template, Line follower:** a robot that drives around a track, ready to tune.
- **In the terminal too:** Alt+W shows the world, `solder-cli world` describes it, and `solder-cli simulate` tells where the robot drove and what it touched.
- **For assistants:** they can build a world, simulate, and hear how well the robot did.

The robot is one stiff body: it slides and climbs ramps, but does not tip over, and it has no arms yet. The numbers for its tyres are typical ones, so expect to tune again on the real floor. The World tab has been used in the browser version only, not yet in the desktop window. Please [report](https://github.com/vanedaltro/robo-editor/issues) what goes wrong.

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
