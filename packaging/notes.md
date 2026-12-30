Write ESP32 or Arduino code, draw the circuit, and run both together before you touch a wire.

**New in 0.14.0**: writing code in the desktop app is quicker.

- **Search and commands.** Search in all files with Ctrl+Shift+F, and find every command by its name with Ctrl+Shift+P. Ctrl+P goes to a file by part of its name. [All keys](https://github.com/vanedaltro/robo-editor/blob/main/docs/guide.md#shortcuts)
- **Parameters while you type.** After the `(` of a call, Solder shows what the function takes, and marks the parameter you are at. The terminal app shows it in its bottom line. [How to](https://github.com/vanedaltro/robo-editor/blob/main/docs/guide.md#completion-definitions-and-live-mistakes)
- **Several cursors.** Ctrl+D selects a word, then also the next place with it, and Ctrl+Shift+L selects all of them. What you type then changes every one. [How to](https://github.com/vanedaltro/robo-editor/blob/main/docs/guide.md#several-cursors)
- **History.** A new tab shows what you changed, keeps versions of a project, and goes back to one that worked. It uses git on your computer, and nothing is sent anywhere. [How to](https://github.com/vanedaltro/robo-editor/blob/main/docs/guide.md#versions-of-a-project)

On a Mac, press Cmd instead of Ctrl.

Good to know: the desktop app cannot replace a text in all files yet; the terminal app can. Accents typed with a separate key go to one cursor only. Automatic tests cover the new features. Search, parameters and cursors were also tried in a browser build, but none of this was tried by hand in the desktop window yet. Please [report](https://github.com/vanedaltro/robo-editor/issues) what goes wrong.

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
