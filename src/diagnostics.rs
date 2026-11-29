//! Small, local lifecycle logs. Logging must never block a Stop click.
use std::{
    fmt,
    fs::{self, OpenOptions},
    io::{self, Write},
    path::{Path, PathBuf},
    sync::{mpsc, OnceLock},
};

static LOGGER: OnceLock<mpsc::SyncSender<String>> = OnceLock::new();

pub fn initialize(config: &Path) -> io::Result<PathBuf> {
    let directory = config.join("diagnostics");
    fs::create_dir_all(&directory)?;
    let stamp = chrono::Local::now().format("%Y%m%d_%H%M%S_%f");
    let path = directory.join(format!("capra-{stamp}-{}.log", std::process::id()));
    let mut file = OpenOptions::new()
        .create_new(true)
        .write(true)
        .open(&path)?;
    let (sender, receiver) = mpsc::sync_channel::<String>(128);
    std::thread::Builder::new()
        .name("capra-diagnostics".into())
        .spawn(move || {
            while let Ok(message) = receiver.recv() {
                if writeln!(file, "{message}").is_err() {
                    break;
                }
            }
        })?;
    let _ = LOGGER.set(sender);
    Ok(path)
}

pub(crate) fn record(message: fmt::Arguments<'_>) {
    if let Some(sender) = LOGGER.get() {
        let stamp = chrono::Local::now().format("%Y-%m-%dT%H:%M:%S%.3f%:z");
        // A full queue or a failed disk must not hold the recording controls.
        let _ = sender.try_send(format!("{stamp} {message}"));
    }
}
