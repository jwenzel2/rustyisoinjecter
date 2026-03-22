use anyhow::{bail, Context, Result};
use std::io::{BufRead, BufReader};
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

/// A single WIM image entry (index + edition name)
#[derive(Debug, Clone)]
pub struct WimEdition {
    pub index: u32,
    pub name: String,
    pub description: String,
    pub size_mb: u64,
}

/// Run a DISM command, streaming stdout/stderr line-by-line to progress_cb.
/// Returns (exit_code, full_stdout) on completion.
fn run_dism_streaming(
    dism_path: &Path,
    args: &[String],
    progress_cb: &dyn Fn(&str),
) -> Result<(i32, String)> {
    let args_display: Vec<&str> = args.iter().map(|s| s.as_str()).collect();
    progress_cb(&format!("> dism.exe {}", args_display.join(" ")));

    let mut child = Command::new(dism_path)
        .args(args)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .creation_flags(0x08000000) // CREATE_NO_WINDOW
        .spawn()
        .context("Failed to start DISM")?;

    let stdout = child.stdout.take().unwrap();
    let stderr = child.stderr.take().unwrap();

    // Read stderr in a background thread
    let stderr_handle = std::thread::spawn(move || {
        let reader = BufReader::new(stderr);
        let mut lines: Vec<String> = Vec::new();
        for line in reader.lines() {
            if let Ok(l) = line {
                lines.push(l);
            }
        }
        lines
    });

    // Stream stdout line-by-line
    let reader = BufReader::new(stdout);
    let mut full_stdout = String::new();

    for line in reader.lines() {
        let line: String = line.context("Failed to read DISM output")?;
        let trimmed = line.trim();
        if !trimmed.is_empty() {
            progress_cb(trimmed);
            full_stdout.push_str(trimmed);
            full_stdout.push('\n');
        }
    }

    let status = child.wait().context("Failed to wait for DISM")?;
    let exit_code = status.code().unwrap_or(-1);

    // Collect stderr
    if let Ok(stderr_lines) = stderr_handle.join() {
        for line in &stderr_lines {
            let trimmed = line.trim();
            if !trimmed.is_empty() {
                progress_cb(&format!("[stderr] {}", trimmed));
            }
        }
    }

    Ok((exit_code, full_stdout))
}

/// Clean up any stale DISM mounts before we start
pub fn cleanup_stale_mounts(dism_path: &Path, progress_cb: &dyn Fn(&str)) {
    progress_cb("Cleaning up stale DISM mounts...");
    let args = vec!["/Cleanup-Wim".to_string()];
    let _ = run_dism_streaming(dism_path, &args, progress_cb);
}

/// Make a file writable by removing the read-only attribute
fn make_writable(path: &Path) -> Result<()> {
    let mut perms = std::fs::metadata(path)
        .context("Failed to get file metadata")?
        .permissions();
    if perms.readonly() {
        perms.set_readonly(false);
        std::fs::set_permissions(path, perms)
            .context("Failed to remove read-only attribute")?;
    }
    Ok(())
}

/// Get detailed WIM info — returns a list of editions with index, name, description, size
pub fn get_wim_info(
    dism_path: &Path,
    wim_path: &Path,
    progress_cb: &dyn Fn(&str),
) -> Result<Vec<WimEdition>> {
    progress_cb(&format!("Getting WIM info for {}", wim_path.display()));

    let args = vec![
        "/Get-WimInfo".to_string(),
        format!("/WimFile:{}", wim_path.display()),
    ];

    let (exit_code, stdout) = run_dism_streaming(dism_path, &args, progress_cb)?;

    if exit_code != 0 {
        bail!("DISM /Get-WimInfo failed with exit code {}", exit_code);
    }

    let mut editions = Vec::new();
    let mut current_index: Option<u32> = None;
    let mut current_name = String::new();
    let mut current_desc = String::new();
    let mut current_size: u64 = 0;

    for line in stdout.lines() {
        let trimmed = line.trim();

        // Parse "Index : 1"
        if let Some(rest) = trimmed
            .strip_prefix("Index")
            .map(|s| s.trim_start())
            .and_then(|s| s.strip_prefix(':'))
            .map(|s| s.trim())
        {
            // Save previous entry if exists
            if let Some(idx) = current_index {
                editions.push(WimEdition {
                    index: idx,
                    name: if current_name.is_empty() {
                        format!("Index {}", idx)
                    } else {
                        current_name.clone()
                    },
                    description: current_desc.clone(),
                    size_mb: current_size,
                });
            }
            current_index = rest.parse::<u32>().ok();
            current_name.clear();
            current_desc.clear();
            current_size = 0;
        }

        // Parse "Name : Windows 11 Pro"
        if let Some(rest) = trimmed
            .strip_prefix("Name")
            .map(|s| s.trim_start())
            .and_then(|s| s.strip_prefix(':'))
            .map(|s| s.trim())
        {
            current_name = rest.to_string();
        }

        // Parse "Description : Windows 11 Pro"
        if let Some(rest) = trimmed
            .strip_prefix("Description")
            .map(|s| s.trim_start())
            .and_then(|s| s.strip_prefix(':'))
            .map(|s| s.trim())
        {
            current_desc = rest.to_string();
        }

        // Parse "Size : 12,345,678,901 bytes"
        if let Some(rest) = trimmed
            .strip_prefix("Size")
            .map(|s| s.trim_start())
            .and_then(|s| s.strip_prefix(':'))
            .map(|s| s.trim())
        {
            // Remove " bytes" suffix and commas/periods used as thousand separators
            let num_str: String = rest
                .split_whitespace()
                .next()
                .unwrap_or("")
                .chars()
                .filter(|c| c.is_ascii_digit())
                .collect();
            if let Ok(bytes) = num_str.parse::<u64>() {
                current_size = bytes / (1024 * 1024); // Convert to MB
            }
        }
    }

    // Save last entry
    if let Some(idx) = current_index {
        editions.push(WimEdition {
            index: idx,
            name: if current_name.is_empty() {
                format!("Index {}", idx)
            } else {
                current_name
            },
            description: current_desc,
            size_mb: current_size,
        });
    }

    progress_cb(&format!("Found {} edition(s)", editions.len()));
    for ed in &editions {
        progress_cb(&format!(
            "  Index {}: {} ({} MB)",
            ed.index, ed.name, ed.size_mb
        ));
    }

    if editions.is_empty() {
        bail!(
            "No WIM indexes found in {}.\nDISM output was:\n{}",
            wim_path.display(),
            stdout
        );
    }

    Ok(editions)
}

pub fn get_wim_indexes(
    dism_path: &Path,
    wim_path: &Path,
    progress_cb: &dyn Fn(&str),
) -> Result<Vec<u32>> {
    let editions = get_wim_info(dism_path, wim_path, progress_cb)?;
    Ok(editions.iter().map(|e| e.index).collect())
}

/// Delete a WIM index from the WIM file
pub fn delete_wim_index(
    dism_path: &Path,
    wim_path: &Path,
    index: u32,
    progress_cb: &dyn Fn(&str),
) -> Result<()> {
    make_writable(wim_path)?;

    progress_cb(&format!("Deleting WIM index {} from {}...", index, wim_path.display()));

    let args = vec![
        "/Delete-Image".to_string(),
        format!("/ImageFile:{}", wim_path.display()),
        format!("/Index:{}", index),
    ];

    let (exit_code, stdout) = run_dism_streaming(dism_path, &args, progress_cb)?;

    if exit_code != 0 {
        bail!(
            "DISM /Delete-Image failed (exit code {}):\n{}",
            exit_code,
            stdout
        );
    }

    progress_cb(&format!("Successfully deleted index {}", index));
    Ok(())
}

/// Strip all WIM indexes except the selected one by exporting only the desired
/// index into a fresh WIM file and replacing the original.
/// This avoids DISM's index renumbering issues that occur with /Delete-Image.
pub fn strip_to_single_index(
    dism_path: &Path,
    wim_path: &Path,
    keep_index: u32,
    progress_cb: &dyn Fn(&str),
) -> Result<()> {
    progress_cb(&format!(
        "Exporting index {} to a new WIM file (stripping all others)...",
        keep_index
    ));

    // Create a temporary output WIM next to the original
    let parent = wim_path.parent().unwrap_or(Path::new("."));
    let export_wim = parent.join("install_exported.wim");

    // Remove any leftover export file
    if export_wim.exists() {
        make_writable(&export_wim)?;
        std::fs::remove_file(&export_wim)
            .context("Failed to remove leftover export WIM")?;
    }

    // Export only the selected index to a new WIM
    let args = vec![
        "/Export-Image".to_string(),
        format!("/SourceImageFile:{}", wim_path.display()),
        format!("/SourceIndex:{}", keep_index),
        format!("/DestinationImageFile:{}", export_wim.display()),
        "/Compress:max".to_string(),
        "/CheckIntegrity".to_string(),
    ];

    let (exit_code, stdout) = run_dism_streaming(dism_path, &args, progress_cb)?;

    if exit_code != 0 {
        // Clean up export file on failure
        let _ = std::fs::remove_file(&export_wim);
        bail!(
            "DISM /Export-Image failed (exit code {}):\n{}",
            exit_code,
            stdout
        );
    }

    // Replace original WIM with the exported one
    make_writable(wim_path)?;
    std::fs::remove_file(wim_path)
        .context("Failed to remove original WIM")?;
    std::fs::rename(&export_wim, wim_path)
        .context("Failed to rename exported WIM to original")?;

    progress_cb(&format!(
        "WIM now contains only the selected edition (originally index {}), now index 1.",
        keep_index
    ));
    Ok(())
}

pub fn mount_wim(
    dism_path: &Path,
    wim_path: &Path,
    index: u32,
    mount_dir: &Path,
    progress_cb: &dyn Fn(&str),
) -> Result<()> {
    make_writable(wim_path)?;

    if mount_dir.exists() {
        progress_cb(&format!(
            "Cleaning existing mount dir: {}",
            mount_dir.display()
        ));
        let _ = std::fs::remove_dir_all(mount_dir);
    }
    std::fs::create_dir_all(mount_dir)
        .context(format!("Failed to create mount directory: {}", mount_dir.display()))?;

    progress_cb(&format!(
        "Mounting WIM index {} to {}...",
        index,
        mount_dir.display()
    ));

    let args = vec![
        "/Mount-Wim".to_string(),
        format!("/WimFile:{}", wim_path.display()),
        format!("/Index:{}", index),
        format!("/MountDir:{}", mount_dir.display()),
    ];

    let (exit_code, stdout) = run_dism_streaming(dism_path, &args, progress_cb)?;

    if exit_code != 0 {
        bail!(
            "DISM mount failed (exit code {}):\n{}",
            exit_code,
            stdout
        );
    }

    progress_cb(&format!("Successfully mounted WIM index {}", index));
    Ok(())
}

pub fn unmount_wim(
    dism_path: &Path,
    mount_dir: &Path,
    commit: bool,
    progress_cb: &dyn Fn(&str),
) -> Result<()> {
    let flag = if commit { "/Commit" } else { "/Discard" };

    progress_cb(&format!(
        "{} WIM at {}...",
        if commit { "Committing" } else { "Discarding" },
        mount_dir.display()
    ));

    let args = vec![
        "/Unmount-Wim".to_string(),
        format!("/MountDir:{}", mount_dir.display()),
        flag.to_string(),
    ];

    let (exit_code, stdout) = run_dism_streaming(dism_path, &args, progress_cb)?;

    if exit_code != 0 {
        bail!(
            "DISM unmount failed (exit code {}):\n{}",
            exit_code,
            stdout
        );
    }

    Ok(())
}

pub fn add_driver(
    dism_path: &Path,
    mount_dir: &Path,
    driver_path: &Path,
    recurse: bool,
    progress_cb: &dyn Fn(&str),
) -> Result<()> {
    let mut args = vec![
        format!("/Image:{}", mount_dir.display()),
        "/Add-Driver".to_string(),
        format!("/Driver:{}", driver_path.display()),
    ];
    if recurse {
        args.push("/Recurse".to_string());
    }

    let (exit_code, stdout) = run_dism_streaming(dism_path, &args, progress_cb)?;

    if exit_code != 0 {
        bail!(
            "DISM /Add-Driver failed (exit code {}):\n{}",
            exit_code,
            stdout
        );
    }

    Ok(())
}

/// Get a short mount path under C:\GrustyMount to avoid path length issues
fn get_mount_dir(wim_name: &str, index: u32) -> PathBuf {
    PathBuf::from(format!("C:\\GrustyMount\\{}_{}", wim_name, index))
}

/// Inject drivers into a single WIM index (after stripping to single index, it's always index 1)
pub fn inject_drivers_single_index(
    dism_path: &Path,
    wim_path: &Path,
    driver_paths: &[PathBuf],
    progress_cb: &dyn Fn(&str),
) -> Result<()> {
    let wim_name = wim_path
        .file_name()
        .unwrap_or_default()
        .to_string_lossy()
        .replace('.', "_");

    // After stripping, the remaining image is always index 1
    let index = 1u32;
    let mount_dir = get_mount_dir(&wim_name, index);

    progress_cb(&format!(
        "Mounting {} index {} at {}...",
        wim_path.file_name().unwrap_or_default().to_string_lossy(),
        index,
        mount_dir.display()
    ));
    mount_wim(dism_path, wim_path, index, &mount_dir, progress_cb)?;

    let inject_result = inject_all_drivers(dism_path, &mount_dir, driver_paths, progress_cb);

    match inject_result {
        Ok(()) => {
            progress_cb(&format!(
                "Committing {} index {}...",
                wim_path.file_name().unwrap_or_default().to_string_lossy(),
                index
            ));
            unmount_wim(dism_path, &mount_dir, true, progress_cb)?;
        }
        Err(e) => {
            progress_cb(&format!("Error injecting drivers, discarding: {}", e));
            let _ = unmount_wim(dism_path, &mount_dir, false, progress_cb);
            let _ = std::fs::remove_dir_all(&mount_dir);
            let _ = std::fs::remove_dir("C:\\GrustyMount");
            return Err(e);
        }
    }

    let _ = std::fs::remove_dir_all(&mount_dir);
    let _ = std::fs::remove_dir("C:\\GrustyMount");

    Ok(())
}

pub fn inject_drivers_into_wim(
    dism_path: &Path,
    wim_path: &Path,
    driver_paths: &[PathBuf],
    _work_dir: &Path,
    progress_cb: &dyn Fn(&str),
) -> Result<()> {
    let indexes = get_wim_indexes(dism_path, wim_path, progress_cb)?;
    let wim_name = wim_path
        .file_name()
        .unwrap_or_default()
        .to_string_lossy()
        .replace('.', "_");

    let total = indexes.len();
    for (i, &index) in indexes.iter().enumerate() {
        let mount_dir = get_mount_dir(&wim_name, index);

        progress_cb(&format!(
            "[{}/{}] Mounting {} index {} at {}...",
            i + 1,
            total,
            wim_path.file_name().unwrap_or_default().to_string_lossy(),
            index,
            mount_dir.display()
        ));
        mount_wim(dism_path, wim_path, index, &mount_dir, progress_cb)?;

        let inject_result = inject_all_drivers(dism_path, &mount_dir, driver_paths, progress_cb);

        match inject_result {
            Ok(()) => {
                progress_cb(&format!(
                    "[{}/{}] Committing {} index {}...",
                    i + 1,
                    total,
                    wim_path.file_name().unwrap_or_default().to_string_lossy(),
                    index
                ));
                unmount_wim(dism_path, &mount_dir, true, progress_cb)?;
            }
            Err(e) => {
                progress_cb(&format!(
                    "Error injecting into index {}, discarding: {}",
                    index, e
                ));
                let _ = unmount_wim(dism_path, &mount_dir, false, progress_cb);
                return Err(e);
            }
        }

        let _ = std::fs::remove_dir_all(&mount_dir);
    }

    let _ = std::fs::remove_dir("C:\\GrustyMount");

    Ok(())
}

fn inject_all_drivers(
    dism_path: &Path,
    mount_dir: &Path,
    driver_paths: &[PathBuf],
    progress_cb: &dyn Fn(&str),
) -> Result<()> {
    for driver_path in driver_paths {
        let is_dir = driver_path.is_dir();
        let name = driver_path
            .file_name()
            .unwrap_or_default()
            .to_string_lossy();

        progress_cb(&format!("Injecting driver: {}", name));
        add_driver(dism_path, mount_dir, driver_path, is_dir, progress_cb)?;
    }
    Ok(())
}
