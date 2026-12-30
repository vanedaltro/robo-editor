# State machines

A state machine is a program that is always in one of a few states, such as `Closed`, `Opening` and `Open`, and changes from one to another when something happens. Solder keeps it in a small text file that ends in `.fsm`, draws it, and writes clean C++ or C for it beside that file. Or it writes [a chip in SystemVerilog](#a-chip-in-systemverilog).

```toml
solder_machine = 1
name = "Door"                 # the class in C++, and door.h and door.cpp
language = "C++"              # or "C" or "SystemVerilog"
start = "Closed"              # the first state
events = ["Button"]           # what your program can tell the machine
includes = ["motor.h"]        # headers that the code below needs
variables = """
int openings = 0;"""
begin = "pinMode(4, INPUT_PULLUP);"   # once, before the first state

[[state]]
name = "Closed"
enter = "motorStop();"        # once, when the state begins

[[state]]
name = "Opening"
enter = """
openings++;
motorUp();"""
during = "blink();"           # on every update() while it lasts
exit = "motorStop();"         # once, when it ends

[[state]]
name = "Open"

[[transition]]
from = "Closed"
to = "Opening"
event = "Button"              # when the program sent this event
when = "!locked()"            # and this is true

[[transition]]
from = "Opening"
to = "Open"
after = "3000"                # and the state lasts this many milliseconds

[[transition]]
from = "*"                    # from every state
to = "Closed"
when = "emergency()"
do = 'Serial.println("!");'   # between the end of one state and the start of the other
```

`do`, `enter`, `during`, `exit` and `begin` can hold several lines between `"""`. Only `solder_machine`, `name`, `start` and the names of states and transitions are needed. States without `at = [x, y]` get a place by themselves.

## In your sketch

```cpp
#include "door.h"

Door door;

void setup() {
  door.begin();
}

void loop() {
  if (digitalRead(4) == LOW) door.send(Door::Event::Button);
  door.update();
}
```

In C there is one machine per file, and the functions are `door_begin()`, `door_update()`, `door_send(DOOR_EVENT_BUTTON)`, `door_state()`, `door_elapsed()` and `door_state_name(state)`.

## What happens when

- Each `update()` makes at most one change. First come the transitions from every state, then those of the current one, in the order of the file. The first whose event, condition and time are all true wins.
- With a change, the code runs in this order: `exit` of the old state, `do` of the transition, `enter` of the new state.
- Without a change, `during` runs.
- An event waits for the next `update()` and is then forgotten, whether it changed something or not. Send events from the same task that calls `update()`, not from an interrupt.
- `after` counts from the start of the state. It does not block, and it survives the overflow of `millis()`. It can be an expression, such as `timeout * 2`.
- A transition from `*` does not leave the state that it leads to.
- A transition from a state to itself ends it and begins it again.

The code in the machine can use `elapsed()` and, to send an event to itself, `send(Event::Button)`. In C these are `door_elapsed()` and `door_send(DOOR_EVENT_BUTTON)`. In C++ the variables are members of the class, so `door.openings` works from outside. In C they are private to the file.

The code files begin with a line that says where they come from. Solder writes them again each time the machine is saved, so change the machine and not them. It never writes over a file of yours.

## A chip in SystemVerilog

With `language = "SystemVerilog"` the machine becomes a module. In a project it goes into the `parts` folder, so it is [a chip on the breadboard](parts.md#a-part-in-verilog) and a part for [schematics](guide.md#verilog-in-a-circuit). Elsewhere it goes beside the `.fsm` file.

```toml
solder_machine = 1
name = "Door"                 # the module door, in door.sv
language = "SystemVerilog"
style = "Moore"               # or "Mealy"
note = "opens on a button"    # becomes a comment, here and in states and transitions
start = "Closed"
events = ["Button"]           # an input button. The event is the moment when it rises
inputs = ["locked", "level[7:0]"]
outputs = ["motor", "speed[3:0] = 2"]   # 0 while nothing else is said, or this
clock = 1000                  # clocks in a second, for the times
variables = "logic [7:0] openings = 0;"

[[state]]
name = "Closed"
note = "Nobody comes in"

[[state]]
name = "Opening"
during = "motor = 1;"         # outputs, with =
enter = "openings <= openings + 1;"     # variables, with <=

[[transition]]
from = "Closed"
to = "Opening"
event = "Button"
when = "!locked && level > 8'd3"

[[transition]]
from = "Opening"
to = "Closed"
after = "3000"                # milliseconds
```

| | Moore | Mealy |
| --- | --- | --- |
| The outputs depend on | the state | the state and the inputs |
| They change | with the clock | at once when an input changes, also between two clocks |
| Where they get a value | `during` of a state | `during` of a state, and `do` of a transition, which wins |

- The module also has the inputs `clk` and `rst`. While `rst` is high, each clock leads back to the first state. It works without a reset too.
- `enter`, `exit` and `begin` change variables, with `<=`, at the clock that changes the state. Outputs get no value there. An output can show a variable, such as `count[7:0] = openings`.
- Transitions are tried in the same order as in C++. One from `*` comes first.
- Times are counted in clocks. If your program gives another clock than 1000 in a second, set `clock`, or `CLOCK_HZ` with the dial of the chip. `ticks` has the clocks since the state began.
- The names of states and events, all notes and all transitions are comments in the module.
- Solder checks the module with the simulator Ohmic and tells what it does not understand. It was not tried on an FPGA yet. There, inputs from outside need two flip-flops before the machine.
