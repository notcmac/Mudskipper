//! 2026-12-17. Only start the optional helper built for this exact kit.
//! No startup downloads or Windows shell lookup of executables.
use windows_sys::Win32::Foundation::HWND;

pub(super) fn open(window: HWND) {
    if let Err(reason) = start() {
        tracing::warn!("Ready Check component manager: {reason}");
        super::window::say(
            window,
            &format!("Could not open the component manager. {reason}"),
        );
    }
}

fn start() -> std::io::Result<()> {
    let path = std::env::current_exe()?.with_file_name("Components.exe");
    let hash = blake3::hash(&std::fs::read(&path)?).to_hex();
    if Some(hash.as_str()) != option_env!("MUD_COMPONENTS_HASH") {
        return Err(std::io::Error::other(
            "missing or mismatched component manager",
        ));
    }
    let mut child = std::process::Command::new(path).spawn()?;
    std::thread::spawn(move || {
        let _ = child.wait();
    });
    Ok(())
}
