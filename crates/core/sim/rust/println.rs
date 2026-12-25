//! Solder's stand-in for esp-println: text goes to the simulated monitor.
use core::fmt;

#[cfg(feature = "defmt-espflash")]
compile_error!("The simulator cannot show defmt messages. Use esp_println::println! or the log crate instead.");

#[doc(hidden)]
pub fn __print(args: fmt::Arguments<'_>, end: &str) {
    if cfg!(not(feature = "no-op")) {
        // Formatted first: a Display of the program's own may print too.
        solder_runtime::print(&format!("{args}{end}"));
    }
}

#[macro_export]
macro_rules! println {
    () => { $crate::__print(::core::format_args!(""), "\n") };
    ($($arg:tt)*) => { $crate::__print(::core::format_args!($($arg)*), "\n") };
}

#[macro_export]
macro_rules! print {
    ($($arg:tt)*) => { $crate::__print(::core::format_args!($($arg)*), "") };
}

#[macro_export]
macro_rules! dbg {
    () => { $crate::println!("[{}:{}]", ::core::file!(), ::core::line!()) };
    ($val:expr $(,)?) => {
        match $val {
            tmp => {
                $crate::println!("[{}:{}] {} = {:#?}", ::core::file!(), ::core::line!(), ::core::stringify!($val), &tmp);
                tmp
            }
        }
    };
    ($($val:expr),+ $(,)?) => { ($($crate::dbg!($val)),+,) };
}

pub struct Printer;

impl Printer {
    pub fn write_bytes(bytes: &[u8]) {
        if cfg!(not(feature = "no-op")) {
            solder_runtime::print_bytes(bytes);
        }
    }
}
impl fmt::Write for Printer {
    fn write_str(&mut self, s: &str) -> fmt::Result {
        Self::write_bytes(s.as_bytes());
        Ok(())
    }
}

#[cfg(feature = "log-04")]
pub mod logger {
    use log::{LevelFilter, Metadata, Record};

    struct Logger {
        /// `ESP_LOG`: a level, or `target=level` parts separated by commas.
        filter: Option<&'static str>,
    }

    impl Logger {
        fn limit(&self, target: &str) -> LevelFilter {
            let Some(filter) = self.filter else { return LevelFilter::Trace };
            // The longest matching target wins.
            let rule = filter.split(',').filter_map(|part| {
                let (name, level) = part.split_once('=').unwrap_or(("", part));
                let level = level.trim().parse::<LevelFilter>().ok()?;
                target.starts_with(name.trim()).then_some((name.trim().len(), level))
            });
            rule.max_by_key(|(length, _)| *length).map_or(LevelFilter::Off, |(_, level)| level)
        }
    }

    impl log::Log for Logger {
        fn enabled(&self, metadata: &Metadata) -> bool {
            metadata.level() <= self.limit(metadata.target())
        }
        fn log(&self, record: &Record) {
            if self.enabled(record.metadata()) {
                crate::println!("{} - {}", record.level(), record.args());
            }
        }
        fn flush(&self) {}
    }

    pub fn init_logger(level: LevelFilter) {
        log::set_logger(&Logger { filter: None }).unwrap();
        log::set_max_level(level);
    }

    /// Uses the `ESP_LOG` that was set when the program was built.
    pub fn init_logger_from_env() {
        const FILTER: &str = match option_env!("ESP_LOG") {
            Some(f) => f,
            None => "",
        };
        log::set_logger(&Logger { filter: Some(FILTER) }).unwrap();
        log::set_max_level(LevelFilter::Trace);
    }
}
