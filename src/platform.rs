//! OS-specific services shared by the recorder and its UI.
use fs2::FileExt;
use serde::{Deserialize, Serialize};
use std::{
    fs::{self, File, OpenOptions},
    io::{self, BufRead, BufReader, Write},
    net::{TcpListener, TcpStream},
    path::{Path, PathBuf},
    process::Command,
    sync::{
        atomic::{AtomicBool, Ordering},
        mpsc::{channel, Receiver},
        Arc,
    },
    thread::JoinHandle,
    time::Duration,
};

pub fn config_directory() -> PathBuf {
    #[cfg(target_os = "windows")]
    {
        return std::env::var_os("APPDATA")
            .map(PathBuf::from)
            .unwrap_or_else(std::env::temp_dir)
            .join("capra");
    }
    #[cfg(not(target_os = "windows"))]
    {
        std::env::var_os("XDG_CONFIG_HOME")
            .map(PathBuf::from)
            .unwrap_or_else(|| {
                std::env::var_os("HOME")
                    .map(PathBuf::from)
                    .unwrap_or_default()
                    .join(".config")
            })
            .join("capra")
    }
}
pub fn videos_directory() -> PathBuf {
    #[cfg(target_os = "windows")]
    let home = std::env::var_os("USERPROFILE");
    #[cfg(not(target_os = "windows"))]
    let home = std::env::var_os("HOME");
    home.map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("."))
        .join("Videos")
}
pub fn interactive_supported() -> bool {
    cfg!(target_os = "windows")
        || (cfg!(target_os = "linux")
            && std::env::var("XDG_SESSION_TYPE").is_ok_and(|v| v.eq_ignore_ascii_case("x11")))
}
pub fn command(tool: &str) -> Command {
    let name = if cfg!(windows) && !tool.to_ascii_lowercase().ends_with(".exe") {
        format!("{tool}.exe")
    } else {
        tool.to_string()
    };
    let bundled = std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(Path::to_path_buf))
        .and_then(|dir| {
            [dir.join(&name), dir.join("bin").join(&name)]
                .into_iter()
                .find(|p| p.is_file())
        });
    let mut result = Command::new(bundled.unwrap_or_else(|| PathBuf::from(name)));
    #[cfg(target_os = "windows")]
    {
        use std::os::windows::process::CommandExt;
        result.creation_flags(0x08000000);
    }
    // Used mutably on Windows to suppress terminal windows for media helpers.
    let _ = &mut result;
    result
}
pub fn initialize_runtime() {
    #[cfg(target_os = "windows")]
    if let Some(dir) = std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(Path::to_path_buf))
    {
        let runtime = dir.join("gstreamer");
        if runtime.is_dir() {
            let mut paths = vec![dir.clone(), runtime.join("bin")];
            if let Some(old) = std::env::var_os("PATH") {
                paths.extend(std::env::split_paths(&old));
            }
            if let Ok(paths) = std::env::join_paths(paths) {
                std::env::set_var("PATH", paths);
            }
            std::env::set_var("GST_PLUGIN_PATH_1_0", "");
            let registry = config_directory().join("gstreamer-registry-x64.bin");
            if std::fs::create_dir_all(config_directory()).is_ok() {
                std::env::set_var("GST_REGISTRY_1_0", registry);
            }
        }

        let plugins = runtime.join("lib/gstreamer-1.0");
        if plugins.is_dir() {
            std::env::set_var("GST_PLUGIN_SYSTEM_PATH_1_0", &plugins);
        }
        let scanner = runtime.join("libexec/gstreamer-1.0/gst-plugin-scanner.exe");
        if scanner.is_file() {
            std::env::set_var("GST_PLUGIN_SCANNER", scanner);
        }
    }
}
pub fn open_path(path: &Path) -> Result<(), String> {
    #[cfg(target_os = "windows")]
    {
        use std::os::windows::ffi::OsStrExt;
        let path: Vec<u16> = path.as_os_str().encode_wide().chain(Some(0)).collect();
        let operation: Vec<u16> = "open\0".encode_utf16().collect();
        let result = unsafe {
            windows_sys::Win32::UI::Shell::ShellExecuteW(
                std::ptr::null_mut(),
                operation.as_ptr(),
                path.as_ptr(),
                std::ptr::null(),
                std::ptr::null(),
                1,
            )
        };
        if result as isize <= 32 {
            return Err(format!("無法開啟項目 ({})", result as isize));
        }
        Ok(())
    }
    #[cfg(not(target_os = "windows"))]
    {
        Command::new("xdg-open")
            .arg(path)
            .spawn()
            .map(|_| ())
            .map_err(|e| e.to_string())
    }
}
pub fn sync_file(path: &Path) -> io::Result<()> {
    OpenOptions::new()
        .read(true)
        .write(true)
        .open(path)?
        .sync_all()
}
pub fn sync_directory(path: &Path) -> io::Result<()> {
    #[cfg(not(target_os = "windows"))]
    {
        File::open(path)?.sync_all()
    }
    #[cfg(target_os = "windows")]
    {
        if path.is_dir() {
            Ok(())
        } else {
            Err(io::Error::new(io::ErrorKind::NotFound, "目錄不存在"))
        }
    }
}
#[cfg(target_os = "windows")]
fn move_file(source: &Path, target: &Path, replace: bool) -> io::Result<()> {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::Storage::FileSystem::{
        MoveFileExW, MOVEFILE_REPLACE_EXISTING, MOVEFILE_WRITE_THROUGH,
    };
    let from: Vec<u16> = source.as_os_str().encode_wide().chain(Some(0)).collect();
    let to: Vec<u16> = target.as_os_str().encode_wide().chain(Some(0)).collect();
    let flags = MOVEFILE_WRITE_THROUGH
        | if replace {
            MOVEFILE_REPLACE_EXISTING
        } else {
            0
        };
    if unsafe { MoveFileExW(from.as_ptr(), to.as_ptr(), flags) } == 0 {
        Err(io::Error::last_os_error())
    } else {
        Ok(())
    }
}
pub fn publish_no_replace(source: &Path, target: &Path) -> io::Result<()> {
    #[cfg(not(target_os = "windows"))]
    {
        fs::hard_link(source, target)
    }
    #[cfg(target_os = "windows")]
    {
        move_file(source, target, false)
    }
}
pub fn replace_file(source: &Path, target: &Path) -> io::Result<()> {
    #[cfg(not(target_os = "windows"))]
    {
        fs::rename(source, target)
    }
    #[cfg(target_os = "windows")]
    {
        move_file(source, target, true)
    }
}

#[derive(Serialize, Deserialize)]
struct Endpoint {
    port: u16,
    token: String,
}
pub enum InstanceResult {
    Primary(Instance),
    Forwarded,
}
pub struct Instance {
    pub events: Receiver<String>,
    lock: File,
    endpoint: PathBuf,
    shutdown: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}
impl Instance {
    pub fn start(directory: &Path, action: &str) -> Result<InstanceResult, String> {
        fs::create_dir_all(directory).map_err(|e| e.to_string())?;
        let lock = OpenOptions::new()
            .create(true)
            .truncate(false)
            .read(true)
            .write(true)
            .open(directory.join("instance.lock"))
            .map_err(|e| e.to_string())?;
        let endpoint = directory.join("instance.json");
        if let Err(error) = lock.try_lock_exclusive() {
            if error.kind() != io::ErrorKind::WouldBlock
                && error.raw_os_error() != fs2::lock_contended_error().raw_os_error()
            {
                return Err(format!("無法鎖定程式實例: {error}"));
            }
            // Another owner may be starting: bounded retries, never steal a live lock.
            for _ in 0..25 {
                if let Ok(data) = fs::read(&endpoint) {
                    if let Ok(ep) = serde_json::from_slice::<Endpoint>(&data) {
                        if let Ok(mut stream) = TcpStream::connect_timeout(
                            &([127, 0, 0, 1], ep.port).into(),
                            Duration::from_millis(200),
                        ) {
                            stream
                                .set_write_timeout(Some(Duration::from_secs(1)))
                                .map_err(|e| e.to_string())?;
                            if writeln!(stream, "{} {}", ep.token, action).is_ok() {
                                return Ok(InstanceResult::Forwarded);
                            }
                        }
                    }
                }
                std::thread::sleep(Duration::from_millis(40));
            }
            return Err("另一個 capra 實例正在啟動或暫時無回應".into());
        }
        let listener = TcpListener::bind(("127.0.0.1", 0)).map_err(|e| e.to_string())?;
        listener.set_nonblocking(true).map_err(|e| e.to_string())?;
        let mut random = [0u8; 32];
        getrandom::fill(&mut random).map_err(|e| e.to_string())?;
        let token = random
            .iter()
            .map(|v| format!("{v:02x}"))
            .collect::<String>();
        let ep = Endpoint {
            port: listener.local_addr().map_err(|e| e.to_string())?.port(),
            token: token.clone(),
        };
        let temporary = endpoint.with_extension(format!("tmp-{}", std::process::id()));
        let mut options = OpenOptions::new();
        options.create(true).truncate(true).write(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        let mut file = options.open(&temporary).map_err(|e| e.to_string())?;
        file.write_all(&serde_json::to_vec(&ep).map_err(|e| e.to_string())?)
            .and_then(|_| file.sync_all())
            .map_err(|e| e.to_string())?;
        drop(file);
        replace_file(&temporary, &endpoint).map_err(|e| e.to_string())?;
        let (tx, events) = channel();
        let shutdown = Arc::new(AtomicBool::new(false));
        let quit = shutdown.clone();
        let thread = std::thread::spawn(move || {
            while !quit.load(Ordering::Relaxed) {
                match listener.accept() {
                    Ok((stream, _)) => {
                        // Winsock inherits the listener's nonblocking mode; Unix accept does not.
                        // Read a complete authenticated message before closing the connection.
                        if stream.set_nonblocking(false).is_err() {
                            continue;
                        }
                        let _ = stream.set_read_timeout(Some(Duration::from_millis(200)));
                        let mut line = String::new();
                        use std::io::Read;
                        if BufReader::new(stream)
                            .take(256)
                            .read_line(&mut line)
                            .is_ok()
                        {
                            if let Some((secret, action)) = line.trim().split_once(' ') {
                                if secret == token && matches!(action, "focus" | "toggle") {
                                    let _ = tx.send(action.to_string());
                                }
                            }
                        }
                    }
                    Err(e) if e.kind() == io::ErrorKind::WouldBlock => {
                        std::thread::sleep(Duration::from_millis(20))
                    }
                    Err(_) => break,
                }
            }
        });
        Ok(InstanceResult::Primary(Self {
            events,
            lock,
            endpoint,
            shutdown,
            thread: Some(thread),
        }))
    }
}
impl Drop for Instance {
    fn drop(&mut self) {
        self.shutdown.store(true, Ordering::Relaxed);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
        let _ = fs::remove_file(&self.endpoint);
        let _ = FileExt::unlock(&self.lock);
    }
}

pub fn install_application_shortcut(exe: &Path) -> Result<(), String> {
    #[cfg(target_os = "windows")]
    {
        let script = r#"$ErrorActionPreference='Stop';$shell=New-Object -ComObject WScript.Shell;$dir=Join-Path ([Environment]::GetFolderPath('Programs')) 'capra';New-Item -ItemType Directory -Force $dir | Out-Null;$link=$shell.CreateShortcut((Join-Path $dir 'capra.lnk'));$link.TargetPath=$env:CAPRA_EXE;$link.WorkingDirectory=[IO.Path]::GetDirectoryName($env:CAPRA_EXE);$link.IconLocation=$env:CAPRA_EXE+',0';$link.Save()"#;
        let out = command("powershell")
            .args(["-NoProfile", "-NonInteractive", "-Command", script])
            .env("CAPRA_EXE", exe)
            .output()
            .map_err(|e| e.to_string())?;
        if out.status.success() {
            Ok(())
        } else {
            Err(String::from_utf8_lossy(&out.stderr).into_owned())
        }
    }
    #[cfg(not(target_os = "windows"))]
    {
        let _ = exe;
        Err("此平台請使用應用程式選單安裝功能".into())
    }
}

#[cfg(target_os = "windows")]
pub struct GlobalShortcut {
    thread_id: u32,
    handle: Option<JoinHandle<()>>,
}
#[cfg(not(target_os = "windows"))]
pub struct GlobalShortcut;
impl GlobalShortcut {
    pub fn register(binding: &str) -> Result<Self, String> {
        #[cfg(not(target_os = "windows"))]
        {
            let _ = binding;
            Err("請使用 GNOME 全域快捷鍵設定".into())
        }
        #[cfg(target_os = "windows")]
        {
            use windows_sys::Win32::{
                System::Threading::GetCurrentThreadId,
                UI::{Input::KeyboardAndMouse::*, WindowsAndMessaging::*},
            };
            let mut mods = MOD_NOREPEAT;
            let normalized = binding
                .replace("<Control>", "Ctrl+")
                .replace("<Alt>", "Alt+")
                .replace("<Shift>", "Shift+")
                .replace("<Super>", "Win+");
            let parts: Vec<_> = normalized.split('+').map(str::trim).collect();
            for part in &parts[..parts.len().saturating_sub(1)] {
                mods |= match part.to_ascii_lowercase().as_str() {
                    "ctrl" | "control" => MOD_CONTROL,
                    "alt" => MOD_ALT,
                    "shift" => MOD_SHIFT,
                    "win" | "super" => MOD_WIN,
                    _ => return Err("不支援的快捷鍵修飾鍵".into()),
                };
            }
            let key = parts.last().ok_or("快捷鍵不可空白")?.to_uppercase();
            let vk = if let Some(n) = key
                .strip_prefix('F')
                .and_then(|s| s.parse::<u32>().ok())
                .filter(|n| (1..=24).contains(n))
            {
                VK_F1 as u32 + n - 1
            } else if key.len() == 1 && key.as_bytes()[0].is_ascii_alphanumeric() {
                key.as_bytes()[0] as u32
            } else {
                return Err("請使用 F1–F24 或英數按鍵組合".into());
            };
            let (tx, rx) = channel();
            let handle = std::thread::spawn(move || unsafe {
                let tid = GetCurrentThreadId();
                let mut message = std::mem::zeroed::<MSG>();
                PeekMessageW(&mut message, std::ptr::null_mut(), 0, 0, PM_NOREMOVE);
                if RegisterHotKey(std::ptr::null_mut(), 79, mods, vk) == 0 {
                    let _ = tx.send(Err(format!(
                        "無法註冊快捷鍵，可能已被其他程式使用: {}",
                        io::Error::last_os_error()
                    )));
                    return;
                }
                let _ = tx.send(Ok(tid));
                while GetMessageW(&mut message, std::ptr::null_mut(), 0, 0) > 0 {
                    if message.message == WM_HOTKEY && message.wParam == 79 {
                        let _ = Instance::start(&config_directory(), "toggle");
                    }
                }
                UnregisterHotKey(std::ptr::null_mut(), 79);
            });
            match rx
                .recv_timeout(Duration::from_secs(5))
                .map_err(|e| e.to_string())?
            {
                Ok(thread_id) => Ok(Self {
                    thread_id,
                    handle: Some(handle),
                }),
                Err(error) => {
                    let _ = handle.join();
                    Err(error)
                }
            }
        }
    }
}
#[cfg(target_os = "windows")]
impl Drop for GlobalShortcut {
    fn drop(&mut self) {
        unsafe {
            windows_sys::Win32::UI::WindowsAndMessaging::PostThreadMessageW(
                self.thread_id,
                windows_sys::Win32::UI::WindowsAndMessaging::WM_QUIT,
                0,
                0,
            );
        };
        if let Some(h) = self.handle.take() {
            let _ = h.join();
        }
    }
}
