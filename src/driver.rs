use anyhow::{bail, Context, Result};
use std::path::{Path, PathBuf};
use std::process::Command;
use walkdir::WalkDir;

#[derive(Debug, Clone)]
pub struct DriverInfo {
    pub name: String,
    pub path: PathBuf,
    pub driver_type: DriverType,
    pub inf_files: Vec<PathBuf>,
}

#[derive(Debug, Clone, PartialEq)]
pub enum DriverType {
    Inf,
    Exe,
    Folder,
}

impl DriverType {
    pub fn as_str(&self) -> &str {
        match self {
            DriverType::Inf => "inf",
            DriverType::Exe => "exe",
            DriverType::Folder => "folder",
        }
    }
}

pub fn identify_driver(path: &Path) -> Result<DriverType> {
    if path.is_dir() {
        return Ok(DriverType::Folder);
    }
    match path.extension().and_then(|e| e.to_str()) {
        Some(ext) if ext.eq_ignore_ascii_case("inf") => Ok(DriverType::Inf),
        Some(ext) if ext.eq_ignore_ascii_case("exe") => Ok(DriverType::Exe),
        _ => bail!(
            "Unsupported file type: {}. Expected .inf, .exe, or a folder.",
            path.display()
        ),
    }
}

/// Archive extensions that may contain nested driver files.
const NESTED_ARCHIVE_EXTS: &[&str] = &["cab", "msi", "zip", "7z", "rar"];

pub fn extract_exe_driver(
    exe_path: &Path,
    seven_zip: Option<&Path>,
    innoextract: Option<&Path>,
    work_dir: &Path,
    log: &dyn Fn(&str),
) -> Result<PathBuf> {
    let extract_dir = work_dir.join(
        exe_path
            .file_stem()
            .unwrap_or_default()
            .to_string_lossy()
            .to_string()
            + "_extracted",
    );
    std::fs::create_dir_all(&extract_dir)?;

    // Strategy 1: Try innoextract first (handles Inno Setup installers)
    let mut extracted = false;
    if let Some(inno) = innoextract {
        log("Trying innoextract...");
        let output = Command::new(inno)
            .arg("-d")
            .arg(&extract_dir)
            .arg("-e")
            .arg(exe_path)
            .output()
            .context("Failed to run innoextract")?;
        if output.status.success() {
            log("innoextract succeeded");
            extracted = true;
        } else {
            log("Not an Inno Setup installer, trying other methods...");
        }
    }

    // Strategy 2: Try 7-Zip
    if !extracted {
        if let Some(sz) = seven_zip {
            log("Trying 7-Zip extraction...");
            let output = Command::new(sz)
                .arg("x")
                .arg(exe_path)
                .arg(format!("-o{}", extract_dir.display()))
                .arg("-y")
                .output()
                .context("Failed to run 7z.exe")?;
            if output.status.success() {
                log("7-Zip extraction succeeded");
                extracted = true;
            } else {
                let stderr = String::from_utf8_lossy(&output.stderr);
                log(&format!("7-Zip extraction failed: {}", stderr));
            }
        }
    }

    if !extracted {
        bail!(
            "Could not extract {}. Ensure 7-Zip or innoextract is installed.",
            exe_path.display()
        );
    }

    // Extract any nested archives (.cab, .msi, .zip, etc.)
    if let Some(sz) = seven_zip {
        extract_nested_archives(&extract_dir, sz, log)?;
    }

    Ok(extract_dir)
}

/// Recursively extract nested archives found within an already-extracted directory.
fn extract_nested_archives(
    dir: &Path,
    seven_zip: &Path,
    log: &dyn Fn(&str),
) -> Result<()> {
    let archives: Vec<PathBuf> = WalkDir::new(dir)
        .into_iter()
        .filter_map(|e| e.ok())
        .filter(|e| {
            e.path()
                .extension()
                .and_then(|ext| ext.to_str())
                .map(|ext| {
                    NESTED_ARCHIVE_EXTS
                        .iter()
                        .any(|a| ext.eq_ignore_ascii_case(a))
                })
                .unwrap_or(false)
        })
        .map(|e| e.path().to_path_buf())
        .collect();

    for archive in archives {
        let dest = archive.with_extension(
            archive
                .extension()
                .unwrap_or_default()
                .to_string_lossy()
                .to_string()
                + "_extracted",
        );
        log(&format!(
            "Extracting nested archive: {}",
            archive.file_name().unwrap_or_default().to_string_lossy()
        ));
        std::fs::create_dir_all(&dest)?;
        let output = Command::new(seven_zip)
            .arg("x")
            .arg(&archive)
            .arg(format!("-o{}", dest.display()))
            .arg("-y")
            .output();
        if let Ok(out) = output {
            if out.status.success() {
                // Recurse into newly extracted directory
                extract_nested_archives(&dest, seven_zip, log)?;
            }
        }
    }
    Ok(())
}

pub fn find_inf_files(dir: &Path) -> Vec<PathBuf> {
    WalkDir::new(dir)
        .into_iter()
        .filter_map(|e| e.ok())
        .filter(|e| {
            e.path()
                .extension()
                .and_then(|ext| ext.to_str())
                .map(|ext| ext.eq_ignore_ascii_case("inf"))
                .unwrap_or(false)
        })
        .map(|e| e.path().to_path_buf())
        .collect()
}

pub fn validate_driver_folder(dir: &Path) -> Result<Vec<PathBuf>> {
    let infs = find_inf_files(dir);
    if infs.is_empty() {
        bail!(
            "No .inf driver files found in: {}",
            dir.display()
        );
    }
    Ok(infs)
}

pub fn prepare_driver(
    path: &Path,
    seven_zip: Option<&Path>,
    innoextract: Option<&Path>,
    work_dir: &Path,
    log: &dyn Fn(&str),
) -> Result<DriverInfo> {
    let driver_type = identify_driver(path)?;
    let name = path
        .file_name()
        .unwrap_or_default()
        .to_string_lossy()
        .to_string();

    let inf_files = match &driver_type {
        DriverType::Inf => vec![path.to_path_buf()],
        DriverType::Exe => {
            if seven_zip.is_none() && innoextract.is_none() {
                bail!("7-Zip or innoextract is required to extract .exe driver installers but neither was found");
            }
            let extracted =
                extract_exe_driver(path, seven_zip, innoextract, work_dir, log)?;
            let infs = find_inf_files(&extracted);
            if infs.is_empty() {
                bail!("No .inf driver files found after extracting {}", name);
            }
            log(&format!("Found {} .inf file(s) in {}", infs.len(), name));
            infs
        }
        DriverType::Folder => validate_driver_folder(path)?,
    };

    Ok(DriverInfo {
        name,
        path: path.to_path_buf(),
        driver_type,
        inf_files,
    })
}
