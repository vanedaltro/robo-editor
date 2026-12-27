Write ESP32 code, draw the circuit, and run both together before you touch a wire.

**New in 0.6.0**

- **Tests for the robot:** write rules such as `always robot.line < 40` or `always abs(target - rpm) < 12 after 3 s`, and Solder checks them on the simulated robot. The Line follower and Motor speed templates come with a test. [How it works](https://github.com/vanedaltro/robo-editor/blob/main/docs/tests.md)
- **Automatic tuning:** Solder tries many settings of the values you marked with `@tune` and keeps the best one that still passes every test. A chart shows each try, and **Write to code** puts the values into your files.
- **On every push:** `solder-cli test` fails when a rule is broken, so it can guard your repository. The guide has a ready file for GitHub Actions.
- **In the terminal too:** Alt+T runs the tests, and `solder-cli tune --write` finds the best values and writes them.
- **For assistants:** they can write tests, run them, and search for better values.

Tuned values are the best for the simulated robot, so try them on the real one before you trust them. Rust programs, and sketches with libraries that the quick simulator does not know, are tested in real time and cannot be tuned. The Tests tab has been used in the browser version only, not yet in the desktop window. Please [report](https://github.com/vanedaltro/robo-editor/issues) what goes wrong.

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
