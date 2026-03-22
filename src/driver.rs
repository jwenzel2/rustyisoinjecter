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

pub fn extract_exe_driver(
    exe_path: &Path,
    seven_zip: &Path,
    work_dir: &Path,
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

    let output = Command::new(seven_zip)
        .arg("x")
        .arg(exe_path)
        .arg(format!("-o{}", extract_dir.display()))
        .arg("-y")
        .output()
        .context("Failed to run 7z.exe")?;

    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        bail!("7-Zip extraction failed: {}", stderr);
    }

    Ok(extract_dir)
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
    work_dir: &Path,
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
            let sz = seven_zip.ok_or_else(|| {
                anyhow::anyhow!("7-Zip is required to extract .exe driver installers but was not found")
            })?;
            let extracted = extract_exe_driver(path, sz, work_dir)?;
            let infs = find_inf_files(&extracted);
            if infs.is_empty() {
                bail!("No .inf driver files found after extracting {}", name);
            }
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
