# Desktop and terminal compared

What each app can do, checked in the code and in the terminal app's tests in December 2026. "Command" is `solder-cli` outside the editor. Size is a guess at the work that is left: small is hours, medium a day or two, large more.

| Feature | Desktop | Terminal editor | Command | Gap |
| --- | --- | --- | --- | --- |
| Edit, save, highlight, find in a file | Yes | Yes | | |
| Replace in a file | Yes, in the find bar | Only in all files at once | | Small |
| Files over 2,500 lines | With colours | Without colours, since termite needs seconds for each key otherwise | | Belongs in termite |
| Several cursors | Yes | No | | Belongs in termite |
| Search in all files | Cmd/Ctrl+Shift+F, with case and whole words | Ctrl+L | | Small: case and whole words in the terminal |
| Replace in all files | Cmd/Ctrl+Shift+H, with a tick for each file | Ctrl+P, "replace in all files"; every file at once | | Small: choosing the files |
| All commands by name | Cmd/Ctrl+Shift+P or F1 | Ctrl+P | | |
| Versions with git | History tab: changes, keep a version, go back | No; use `git` beside it | | Small |
| Several open files | Tabs | F4 and Ctrl+O; Ctrl+W closes | | |
| Completion, definition | Yes | Yes | | |
| Parameters of a call | Above the line | In the status line | | |
| Explain a name | Hover | Hint in the status line, Alt+H for all of it | | |
| Mistakes beside the text | Underlined | At the end of the line and in the margin | `check` | |
| Ask about a mistake | Button | Command list | `ask` | |
| Mouse | Yes | Files, tabs, margin, circuit, lists | | |
| Circuit editing, undo | Yes | Yes | | |
| Schematics (`*.schem`) | Yes: parts list, wiring, sheets, undo, mistakes in place, SVG export | Alt+C: drawing, wiring, sheets, undo, mistakes in place | `spice check`, `netlist`, `import` | |
| SPICE code beside the drawing | Yes, values can be changed in it | Yes, values can be changed in it | `spice netlist` | |
| State machines (`*.fsm`) | Drawing, details, code beside it, live state while simulating | As text; saving writes the code and names mistakes | `machine new`, `check`, `generate`, `draw` | Large |
| Robot builder | A panel beside the robot in 3D | Alt+W, `b`: a list | `robot` | Small |
| The robot's world | Plan and 3D, both to build in; sensors' beams, the way driven | Alt+W: the same with keys and mouse; lines get their points from the file or an assistant | `world`, `simulate` | Small |
| Compare with a recording, match the motors | Plotter: dashed curves, buttons | Command list; the measured curves are dimmed | `monitor --record`, `compare` | |
| Go back in a simulation | Time bar, with the variables beside the plot | Alt+Z: the same, with the variables in a panel | | |
| Break things on purpose | Menu beside the circuit | `x`, `X` in the circuit | `simulate --break` | |
| Robot tests (`tests.json`) | Tests tab | Alt+T | `test` | |
| Finding the best values | Tests tab, with a chart of the tries; writes all values at once | Command list; moves the sliders, each is written by itself | `tune --write` | Small |
| Your own parts (`parts/*.toml`) | Yes; **New part** makes a file with an example | Yes; you make the file yourself | `check`, `simulate` | Small |
| Blocks in Verilog on the breadboard | **New block** in the parts list | Command list, "new block" | `check`, `simulate` | |
| Simulate a schematic | F5, and again after each change if wanted; sliders for values | F5 | `spice run` | |
| Run a schematic with the program | The button with the chip | Ctrl+P, "run it with the program" | `simulate` takes it along | |
| Choose the simulator | The arrow beside Run | Ctrl+P, "choose the simulator" | `--simulator` | |
| Buses for Verilog vectors | Thick wires, their number, a curve for it | The same, with heavy lines | `--plot "bus(q[3:0])"` | |
| Parts from a Verilog, Verilog-A or SPICE file | Part from a file, in the list of parts | Ctrl+P, "part from a Verilog" | `.hdl`, `.include` in the file | |
| Curves of a simulation | Cursors, Bode, FFT, measurements, probing by click, CSV | Cursors, Bode, measurements, CSV | `spice run --plot`, `--measure`, `--csv` | |
| Build, clean, upload, cancel | Yes | Yes | `build`, `upload` | |
| Install PlatformIO | Offers it | Says which command does it | `install-platformio` | Small, useful |
| Flash and memory use | Gauges | In the build output | `build` | Small |
| Port, monitor speed | Menus | Lists | `--port`, `--baud` | |
| Hold, clear or copy the monitor | Yes | No | | Small, useful |
| Export plot or scope | CSV, VCD | No | `scope --csv`, `--vcd` | Small |
| Choose the plot's curves | Yes | No | | Small |
| New project, recent ones, folder | Welcome page | Command list | `new` | |
| Change the board | Menu | Command list | | |
| Debug on a board | Yes | Ctrl+D. Not tried on a board, as on the desktop | `debug` | |
| Debug in the simulator | Yes | Ctrl+D | `debug --simulate` | |
| Breakpoint rules, run to a line, change and open values, stop at a pin | Yes | Alt+K, Alt+R, `e`, Enter, `i` | `debug`: `b … if`, `u`, `set`, `o`, `pins` | |
| Assistant | Panel | Ask panel | `ask`, `undo` | |
| Hand the scope's signals to the assistant | Yes | No; it can record its own | | Small |
| Set up key, model and address | Panel | No | `key`, `assistant` | Small. The commands do it |
| Let other assistants in (MCP) | Yes, asks | No | `mcp`, which leaves asking to the client | Medium, useful |
| Tuning sliders | Yes | Yes | | |
| Displays | On the canvas | Alt+D | `simulate --seconds` | |
| Live pins, simulated or with the helper | Yes | On the circuit, and as a table with Alt+D | `pins` | |
| Add the live-pins helper | Button | No | `pins --add-helper` | Small |
| Live pins of a second ESP32 | Yes | No | `pins --probe` | Medium |
| Scope of the simulation | Yes | Yes | `scope` | |
| Scope of a second ESP32 | Yes | No | `scope --port` | Medium, the most useful gap left |
| Cursors, decoding, single runs | Yes | Single runs only | `scope --decode` | Medium |
| Set up the second ESP32 | Yes | No | `instrument` | Rarely needed; the command does it |
| What is on this board | Yes | No | `identify` | Medium. The command does it, but does not add parts to the circuit |

## The basics

| | Now | Before |
| --- | --- | --- |
| One key in a file of 10,000 lines | 0.05 to 0.1 s in a debug build | 2 to 10 s |
| Bytes for one typed letter | 130 to 200 | not measured |
| Bytes while nothing happens | None | 200 a second |
| Bytes with a simulated motor running, 120x40 | About 11,000 a second | not measured |
| 256 colours, none (`NO_COLOR`), `TERM=dumb` | Follows the terminal | Always full colour |
| Copy | Reaches your own clipboard, if the terminal allows it (OSC 52) | Stayed inside Solder |
| After a crash | The terminal is restored, the reason shown, unsaved text kept in `.solder/rescued` | Reason and text lost |
| After a lost connection | Unsaved text kept in `.solder/rescued` | Text lost |
