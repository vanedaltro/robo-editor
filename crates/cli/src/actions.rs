//! Everything the editor can do, in one table. The keys, the command list and
//! its search all come from here, so a new action is found as soon as it exists.

use termite::{BindingScope, Error, KeyBinding, KeySymbol, Modifiers, Session, Shortcut};

pub const SAVE: u64 = 1;
pub const BUILD: u64 = 2;
pub const UPLOAD: u64 = 3;
pub const SIMULATE: u64 = 4;
pub const CONNECT: u64 = 5;
pub const NEXT_PANEL: u64 = 6;
pub const FOCUS_FILES: u64 = 7;
pub const NEXT_FILE: u64 = 8;
pub const FIND: u64 = 9;
pub const FIND_NEXT: u64 = 10;
pub const NEW_FILE: u64 = 11;
pub const PORT: u64 = 12;
pub const RESET: u64 = 13;
pub const RAISE: u64 = 14;
pub const LOWER: u64 = 15;
pub const QUIT: u64 = 16;
pub const SHOW_CIRCUIT: u64 = 17;
pub const NEXT_VALUE: u64 = 18;
pub const COMMANDS: u64 = 19;
pub const CLOSE_FILE: u64 = 20;
pub const OPEN_FILE: u64 = 21;
pub const GO_TO_LINE: u64 = 22;
pub const SEARCH: u64 = 23;
pub const REPLACE: u64 = 24;
pub const CLEAN: u64 = 25;
pub const BAUD: u64 = 26;
pub const BOARD: u64 = 27;
pub const NEW_PROJECT: u64 = 28;
pub const RECENT: u64 = 29;
pub const OPEN_FOLDER: u64 = 30;
pub const HOVER: u64 = 31;
pub const PAGE_UP: u64 = 32;
pub const PAGE_DOWN: u64 = 33;
pub const FILE_START: u64 = 34;
pub const FILE_END: u64 = 35;
pub const SAVE_ALL: u64 = 36;
pub const DEFINITION: u64 = 40;
pub const COMPLETE: u64 = 41;
pub const OUTLINE: u64 = 42;
pub const DEBUG: u64 = 50;
pub const BREAKPOINT: u64 = 51;
pub const STEP_OVER: u64 = 52;
pub const STEP_INTO: u64 = 53;
pub const STEP_OUT: u64 = 54;
pub const PAUSE: u64 = 55;
pub const STOP_DEBUG: u64 = 56;
pub const WATCH: u64 = 57;
pub const SHOW_SCREENS: u64 = 58;
pub const ASK: u64 = 60;
pub const ASK_PROBLEM: u64 = 61;
pub const STOP_ASK: u64 = 62;
pub const NEW_TALK: u64 = 63;
pub const UNDO_ASK: u64 = 64;
pub const SHOW_SCHEMATIC: u64 = 70;
pub const NEW_SCHEMATIC: u64 = 71;
pub const IMPORT_SCHEMATIC: u64 = 72;
pub const NEW_SHEET: u64 = 73;
pub const SIMULATOR: u64 = 85;
pub const PART_FILE: u64 = 86;
pub const BESIDE: u64 = 87;
pub const NEW_BLOCK: u64 = 88;
/// Tab and Shift+Tab in a schematic.
pub const NEXT_PIN: u64 = 74;
pub const LAST_PIN: u64 = 75;
pub const RULE: u64 = 76;
pub const RUN_TO: u64 = 77;
pub const PINS: u64 = 78;
pub const TEST: u64 = 80;
pub const TUNE: u64 = 81;
pub const WEAK: u64 = 84;
pub const KEEP: u64 = 82;
pub const MATCH: u64 = 83;
pub const SHOW_WORLD: u64 = 79;
pub const REWIND: u64 = 89;

type Key = (KeySymbol, Modifiers);

pub struct Action {
    pub id: u64,
    pub name: &'static str,
    /// The key as people read it. Empty if there is none.
    pub key: &'static str,
    keys: Vec<Key>,
}

const fn control(c: char) -> Key {
    (KeySymbol::Character(c), Modifiers::CONTROL)
}

const fn function(n: u8) -> Key {
    (KeySymbol::Function(n), Modifiers::NONE)
}

/// All actions, in the order the command list shows them. Function keys repeat
/// the letters because some terminals and multiplexers keep Ctrl+letter for themselves.
/// Ctrl+H, I, J and M are other keys in a terminal, so they are never used.
pub fn all() -> Vec<Action> {
    let a = |id, name, key, keys: &[Key]| Action { id, name, key, keys: keys.to_vec() };
    let alt = |c| (KeySymbol::Character(c), Modifiers::ALT);
    vec![
        a(SAVE, "Save", "Ctrl+S", &[control('s')]),
        a(SAVE_ALL, "Save all", "", &[]),
        a(BUILD, "Build, or cancel what is running", "F7", &[function(7), control('b')]),
        a(UPLOAD, "Upload to the board", "F8", &[function(8), control('u')]),
        a(SIMULATE, "Simulate, or stop the simulation", "F5", &[function(5), control('r')]),
        a(TEST, "Test the robot, or stop the runs", "Alt+T", &[alt('t')]),
        a(TUNE, "Find the best values for the robot, or stop", "", &[]),
        a(WEAK, "Find the weak spots of the robot, or stop", "", &[]),
        a(KEEP, "Keep the plot as measured on the real robot", "", &[]),
        a(MATCH, "Match the motors to what was measured, or stop", "", &[]),
        a(CONNECT, "Monitor: connect or disconnect the board", "F9", &[function(9), control('t')]),
        a(RESET, "Restart the board", "F10", &[function(10)]),
        a(CLEAN, "Clean build files", "", &[]),
        a(DEBUG, "Debug, or go on after a stop", "Ctrl+D", &[control('d')]),
        a(BREAKPOINT, "Breakpoint on this line: set or remove", "Ctrl+K", &[control('k')]),
        a(RULE, "Breakpoint on this line: condition, count or text", "Alt+K", &[alt('k')]),
        a(STEP_OVER, "Debug: next line", "F10", &[]),
        a(STEP_INTO, "Debug: step into the function", "F11", &[function(11)]),
        a(STEP_OUT, "Debug: step out of the function", "", &[]),
        a(RUN_TO, "Debug: run to this line", "Alt+R", &[alt('r')]),
        a(PINS, "Debug: stop when a pin changes", "", &[]),
        a(PAUSE, "Debug: pause", "", &[]),
        a(WATCH, "Debug: watch a value", "", &[]),
        a(STOP_DEBUG, "Debug: end", "", &[]),
        a(ASK, "Assistant: ask, or answer its question", "Alt+A", &[alt('a')]),
        a(ASK_PROBLEM, "Assistant: explain the problem on this line", "", &[]),
        a(STOP_ASK, "Assistant: stop", "Alt+S", &[alt('s')]),
        a(NEW_TALK, "Assistant: new conversation", "", &[]),
        a(UNDO_ASK, "Assistant: take back its last change", "", &[]),
        a(OPEN_FILE, "Open a file of the project by name", "Ctrl+O", &[control('o')]),
        a(NEXT_FILE, "Next open file", "F4", &[function(4)]),
        a(CLOSE_FILE, "Close this file", "Ctrl+W", &[control('w')]),
        a(NEW_FILE, "New file", "Ctrl+N", &[control('n')]),
        a(FOCUS_FILES, "Go to the file tree", "Ctrl+E", &[control('e')]),
        a(FIND, "Find in this file", "Ctrl+F", &[control('f')]),
        a(FIND_NEXT, "Find next", "F3", &[function(3)]),
        a(SEARCH, "Search in all files", "Ctrl+L", &[control('l')]),
        a(REPLACE, "Replace in all files", "", &[]),
        a(GO_TO_LINE, "Go to line", "Ctrl+G", &[control('g')]),
        a(COMPLETE, "Complete the word", "F1", &[function(1), control(' '), (KeySymbol::Null, Modifiers::NONE)]),
        a(DEFINITION, "Go to the definition", "F12", &[function(12)]),
        a(OUTLINE, "Outline of a Verilog or SPICE file", "Alt+O", &[alt('o')]),
        a(HOVER, "Explain the name under the cursor", "Alt+H", &[alt('h')]),
        a(SHOW_CIRCUIT, "Circuit, or back to the code", "F2", &[function(2)]),
        a(SHOW_SCREENS, "Displays and live pins, or back to the code", "Alt+D", &[alt('d')]),
        a(SHOW_WORLD, "The robot's world, or back to the code", "Alt+W", &[alt('w')]),
        a(REWIND, "Go back in the simulation", "Alt+Z", &[alt('z')]),
        a(SHOW_SCHEMATIC, "Schematic, or back to the code", "Alt+C", &[alt('c')]),
        a(NEW_SCHEMATIC, "New schematic, empty or from an example", "", &[]),
        a(IMPORT_SCHEMATIC, "Schematic: make one from this SPICE or KiCad file", "", &[]),
        a(NEW_SHEET, "Schematic: new sheet to use as a part", "", &[]),
        a(NEW_BLOCK, "New block in Verilog, Verilog-A or Verilog-AMS, for the circuit or a schematic", "", &[]),
        a(PART_FILE, "Schematic: part from a Verilog, Verilog-A or SPICE file", "", &[]),
        a(BESIDE, "Schematic: run it with the program, or not", "", &[]),
        a(SIMULATOR, "Schematic: choose the simulator, Ohmic or ngspice", "", &[]),
        a(NEXT_PANEL, "Next panel", "F6", &[function(6)]),
        a(PORT, "Choose the port", "", &[]),
        a(BAUD, "Choose the monitor's speed (baud)", "", &[]),
        a(BOARD, "Choose the project's board", "", &[]),
        a(NEW_PROJECT, "New project from a template", "", &[]),
        a(RECENT, "Open a recent project", "", &[]),
        a(OPEN_FOLDER, "Open another project folder", "", &[]),
        a(COMMANDS, "All commands", "Ctrl+P", &[control('p'), alt('x')]),
        a(QUIT, "Quit", "Ctrl+Q", &[control('q')]),
    ]
}

pub fn bind(session: &mut Session) -> Result<(), Error> {
    for action in all() {
        for (key, modifiers) in action.keys {
            let binding = KeyBinding::new(Shortcut { key, modifiers }, action.id, action.name).with_priority(10);
            session.bind_key(BindingScope::Global, binding)?;
        }
    }
    Ok(())
}

/// Keys the mounted text editor lacks. They last as long as it does.
pub fn bind_editor(session: &mut Session, editor: u64) -> Result<(), Error> {
    for (key, modifiers, action, name) in [
        (KeySymbol::PageUp, Modifiers::NONE, PAGE_UP, "Page up"),
        (KeySymbol::PageDown, Modifiers::NONE, PAGE_DOWN, "Page down"),
        (KeySymbol::Home, Modifiers::CONTROL, FILE_START, "Start of the file"),
        (KeySymbol::End, Modifiers::CONTROL, FILE_END, "End of the file"),
    ] {
        session.bind_key(BindingScope::Component(editor), KeyBinding::new(Shortcut { key, modifiers }, action, name).with_repeat(true))?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn no_key_or_number_is_used_twice_and_none_is_another_key_in_disguise() {
        let all = all();
        let mut ids: Vec<u64> = all.iter().map(|a| a.id).collect();
        ids.sort();
        ids.dedup();
        assert_eq!(ids.len(), all.len());
        let mut keys: Vec<String> = Vec::new();
        for a in &all {
            for k in &a.keys {
                let k = format!("{k:?}");
                assert!(!keys.contains(&k), "{k} is used twice, also for {}", a.name);
                keys.push(k);
            }
            for c in ['h', 'i', 'j', 'm', '['] {
                assert!(!a.keys.contains(&control(c)), "a terminal sends another key for Ctrl+{c}");
            }
        }
    }
}
