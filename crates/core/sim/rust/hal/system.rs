/// Restarts the program, as the chip would.
pub fn software_reset() -> ! {
    solder_runtime::restart()
}
