Write ESP32 code, draw the circuit, and run both together before you touch a wire.

**New in 0.3.0**

- **Many more robot parts:** stepper motors with their drivers, addressable LED strips, laser distance sensors, text displays, line sensors, relays, voltage regulators, logic chips and shift registers. Each comes with checks that explain wiring mistakes.
- **Their usual libraries work:** NeoPixel, FastLED, AccelStepper, LiquidCrystal, LiquidCrystal_I2C, and the VL53L0X libraries of Pololu and Adafruit.
- **Fixed:** libraries with a C file that includes `Arduino.h`, such as the real Adafruit NeoPixel, did not compile in the simulator. If you use 0.1.0 or 0.2.0, please update.
- **The web demo runs more sketches,** for example loops such as `for (int pin : {4, 5})`.

The new parts follow their data sheets but have not been compared with real ones yet, so please [report](https://github.com/vanedaltro/robo-editor/issues) what differs.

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
