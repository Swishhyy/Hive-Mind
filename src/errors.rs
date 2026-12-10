use std::{fs, io::Write, path::Path};

#[derive(Debug, Clone, Copy)]
pub enum Code {
    Startup = 1001,
    Configuration = 1002,
    Storage = 1003,
    Provider = 2001,
    Task = 2002,
    Tool = 3001,
    Panic = 9001,
}
impl Code {
    pub fn label(self) -> String { format!("HM-{:04}", self as u32) }
}
pub fn record(root: &Path, code: Code, message: &str) -> String {
    let report = format!("{}: {}", code.label(), message);
    let dir = root.join(".hive");
    if fs::create_dir_all(&dir).is_ok() {
        if let Ok(mut file) = fs::OpenOptions::new().create(true).append(true).open(dir.join("errors.log")) {
            let _ = writeln!(file, "{:?} {}", std::time::SystemTime::now(), report);
        }
    }
    report
}
#[cfg(feature = "desktop")]
pub fn popup(report: &str) {
    let _ = rfd::MessageDialog::new().set_title("Hive-Mind error")
        .set_level(rfd::MessageLevel::Error).set_description(report).show();
}
