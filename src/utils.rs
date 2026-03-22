use anyhow::{bail, Result};
use std::path::{Path, PathBuf};
use std::process::Command;

pub struct ToolPaths {
    pub dism: PathBuf,
    pub oscdimg: Option<PathBuf>,
    pub seven_zip: Option<PathBuf>,
    pub innoextract: Option<PathBuf>,
}

impl ToolPaths {
    pub fn detect() -> Self {
        ToolPaths {
            dism: find_dism(),
            oscdimg: find_oscdimg(),
            seven_zip: find_7zip(),
            innoextract: find_innoextract(),
        }
    }

    pub fn missing_tools_message(&self) -> String {
        let mut missing = Vec::new();
        if self.oscdimg.is_none() {
            missing.push("oscdimg (install Windows ADK)");
        }
        if self.seven_zip.is_none() {
            missing.push("7-Zip (needed for .exe driver extraction)");
        }
        if self.innoextract.is_none() {
            missing.push("innoextract (needed for Inno Setup driver installers)");
        }
        if missing.is_empty() {
            String::new()
        } else {
            format!("Missing tools: {}", missing.join(", "))
        }
    }
}

fn find_dism() -> PathBuf {
    let system = std::env::var("SystemRoot").unwrap_or_else(|_| r"C:\Windows".to_string());
    PathBuf::from(system).join("System32").join("dism.exe")
}

fn find_oscdimg() -> Option<PathBuf> {
    let candidates = [
        r"C:\Program Files (x86)\Windows Kits\10\Assessment and Deployment Kit\Deployment Tools\amd64\Oscdimg\oscdimg.exe",
        r"C:\Program Files\Windows Kits\10\Assessment and Deployment Kit\Deployment Tools\amd64\Oscdimg\oscdimg.exe",
    ];
    for path in &candidates {
        let p = PathBuf::from(path);
        if p.exists() {
            return Some(p);
        }
    }
    which_in_path("oscdimg.exe")
}

fn find_7zip() -> Option<PathBuf> {
    let candidates = [
        r"C:\Program Files\7-Zip\7z.exe",
        r"C:\Program Files (x86)\7-Zip\7z.exe",
    ];
    for path in &candidates {
        let p = PathBuf::from(path);
        if p.exists() {
            return Some(p);
        }
    }
    which_in_path("7z.exe")
}

fn find_innoextract() -> Option<PathBuf> {
    // Check common winget install location
    if let Ok(local_app_data) = std::env::var("LOCALAPPDATA") {
        let winget_path = PathBuf::from(&local_app_data)
            .join(r"Microsoft\WinGet\Packages");
        if winget_path.exists() {
            // Search for innoextract.exe under the winget packages dir
            for entry in walkdir::WalkDir::new(&winget_path)
                .max_depth(3)
                .into_iter()
                .filter_map(|e| e.ok())
            {
                if entry.file_name().to_str() == Some("innoextract.exe") {
                    return Some(entry.path().to_path_buf());
                }
            }
        }
    }
    which_in_path("innoextract.exe")
}

fn which_in_path(name: &str) -> Option<PathBuf> {
    let output = Command::new("where").arg(name).output().ok()?;
    if output.status.success() {
        let stdout = String::from_utf8_lossy(&output.stdout);
        let first_line = stdout.lines().next()?;
        let p = PathBuf::from(first_line.trim());
        if p.exists() {
            return Some(p);
        }
    }
    None
}

pub fn validate_iso(path: &Path) -> Result<()> {
    if !path.exists() {
        bail!("ISO file not found: {}", path.display());
    }
    match path.extension().and_then(|e| e.to_str()) {
        Some(ext) if ext.eq_ignore_ascii_case("iso") => Ok(()),
        _ => bail!("File does not have .iso extension: {}", path.display()),
    }
}

pub fn create_work_dir() -> Result<tempfile::TempDir> {
    let dir = tempfile::Builder::new()
        .prefix("grusty_")
        .tempdir()?;
    Ok(dir)
}
