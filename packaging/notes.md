Write ESP32 or Arduino code, draw the circuit, and run both together before you touch a wire.

**New in 0.9.0**

- **Robot builder:** choose wheels, motors, a battery and sensors, and see the robot stand on the floor. Solder wires it to pins that suit your board and writes functions such as `drive()` and `readDistance()`. [Follow the tutorial](https://vanedaltro.github.io/robo-editor/robot-builder.html) or [read how it works](https://github.com/vanedaltro/robo-editor/blob/main/docs/robot.md)
- **Arduino boards:** Uno, Nano, Mega 2560, Uno R4 Minima and WiFi, Due, Zero and Nano ESP32, each with its own pins, volts and limits, in the editor and in the simulator. [How they differ](https://github.com/vanedaltro/robo-editor/blob/main/docs/guide.md#arduino-boards)
- **Change the board of a robot,** and it is wired again for the new one.
- **For assistants and scripts:** the tools `read_robot` and `build_robot`, and `solder-cli robot wheels=4 line=yes`.
- **Fixed:** stopping the assistant in the terminal app could still send one more request to the model.

Good to know: no robot from the builder has been built for real yet, and no program made with Solder has run on a real Arduino board. All of it was compiled with the real compilers and driven in the simulator. The builder writes Arduino C++ and does not work with the ESP32-CAM. Its panel was used in the browser version, not yet in the desktop window. Please [report](https://github.com/vanedaltro/robo-editor/issues) what goes wrong.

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
