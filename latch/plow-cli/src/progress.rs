//! What `plow setup` shows while it works: at a terminal a spinner beside
//! each step, then a ✓ line. What installers and other programs print goes
//! to a log file instead, and so does a failure's whole error, so the
//! screen shows one line and where to read the rest.

use std::fs::File;
use std::io::{IsTerminal, Write};
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
use std::path::Path;
use std::process::Stdio;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, OnceLock};
use std::thread::JoinHandle;
use std::time::Duration;

use crate::failure::{FAILED, Failure};
use crate::paint::{self, AMBER, DIM, RED, SHINE, VOLT};

/// The log, and its path as shown.
static LOG: OnceLock<(File, String)> = OnceLock::new();

/// Opens `~/Library/Logs/Plow/setup.log`, adding to what earlier runs left.
pub fn open_log(home: &Path) -> Result<(), Failure> {
    let path = home.join("Library/Logs/Plow/setup.log");
    let opened = std::fs::create_dir_all(path.parent().expect("a folder")).and_then(|()| {
        let mut options = File::options();
        // Never a link: setup would change and write to whatever it leads to.
        options.custom_flags(libc::O_NOFOLLOW);
        options.create(true).append(true).mode(0o600).open(&path)
    });
    // Only the person's, one an earlier setup left too: installers and
    // failures can say private things.
    let private = std::fs::Permissions::from_mode(0o600);
    let opened = opened.and_then(|file| file.set_permissions(private).map(|()| file));
    // A log that can't take this line can't take what installers print.
    let opened = opened.and_then(|mut file| {
        writeln!(file, "\n=== plow setup, {}", jiff::Zoned::now()).map(|()| file)
    });
    let file =
        opened.map_err(|e| Failure::new(FAILED, format!("Can't write {}: {e}", path.display())))?;
    let shown = format!("~/{}", path.strip_prefix(home).expect("in home").display());
    let _ = LOG.set((file, shown));
    Ok(())
}

pub fn log(text: &str) {
    if let Some((file, _)) = LOG.get() {
        let mut file: &File = file;
        let _ = writeln!(file, "{}", text.trim_end());
    }
}

/// Where a program's output goes: the log.
pub fn to_log() -> Stdio {
    let file = LOG.get().and_then(|(file, _)| file.try_clone().ok());
    file.map_or_else(Stdio::null, Stdio::from)
}

/// Runs `work` with a spinner saying what it does, cleared when it ends.
pub fn spin<T>(doing: &str, work: impl FnOnce() -> T) -> T {
    let _spinner = Spinner::start(doing);
    work()
}

/// A spinner on its own thread while it lives; nothing when stdout is no
/// terminal.
pub struct Spinner(Option<(Arc<AtomicBool>, JoinHandle<()>)>);

impl Spinner {
    pub fn start(doing: &str) -> Spinner {
        if !std::io::stdout().is_terminal() {
            return Spinner(None);
        }
        let stop = Arc::new(AtomicBool::new(false));
        let (stopped, doing) = (stop.clone(), doing.to_string());
        let thread = std::thread::spawn(move || {
            for frame in ["⠋", "⠙", "⠹", "⠸", "⠼", "⠴", "⠦", "⠧", "⠇", "⠏"]
                .iter()
                .cycle()
            {
                if stopped.load(Ordering::Relaxed) {
                    break;
                }
                print!("\r  {} {doing}", paint::fg(frame, VOLT));
                let _ = std::io::stdout().flush();
                std::thread::sleep(Duration::from_millis(80));
            }
            print!("\r\x1b[2K");
            let _ = std::io::stdout().flush();
        });
        Spinner(Some((stop, thread)))
    }
}

impl Drop for Spinner {
    fn drop(&mut self) {
        if let Some((stop, thread)) = self.0.take() {
            stop.store(true, Ordering::Relaxed);
            let _ = thread.join();
        }
    }
}

pub fn done(text: &str) {
    say(&format!("  {} {text}", paint::bold("✓", VOLT)));
}

/// Something that didn't work, which setup goes on without.
pub fn warn(text: &str) {
    say(&format!("  {} {text}", paint::bold("!", AMBER)));
}

pub fn heading(title: &str) {
    say(&format!("\n  {}", paint::bold(title, SHINE)));
}

pub fn dim(text: &str) -> String {
    paint::fg(text, DIM)
}

/// The failure a person reads: its message, where the details are, and
/// what to do, which is to run setup `again` unless it says otherwise.
pub fn failed(failure: &Failure, again: &str) {
    eprintln!("  {} {}", paint::bold("✗", RED), failure.message);
    if let Some((_, shown)) = LOG.get() {
        eprintln!("    {} {shown}", dim("Details:"));
    }
    match failure.error()["next"].as_str() {
        Some(next) => eprintln!("    Next: {next}"),
        None => eprintln!("    Next: run {again}"),
    }
}

pub fn say(text: &str) {
    crate::output::print_text(&format!("{text}\n"));
}
