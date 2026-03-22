use anyhow::{bail, Context, Result};
use std::io::{BufRead, BufReader};
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

pub fn mount_iso(iso_path: &Path) -> Result<PathBuf> {
    let ps_script = format!(
        "$img = Mount-DiskImage -ImagePath '{}' -PassThru; ($img | Get-Volume).DriveLetter",
        iso_path.display()
    );
    let output = Command::new("powershell")
        .args(["-NoProfile", "-Command", &ps_script])
        .creation_flags(0x08000000)
        .output()
        .context("Failed to run PowerShell to mount ISO")?;

    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        bail!("Failed to mount ISO: {}", stderr);
    }

    let drive_letter = String::from_utf8_lossy(&output.stdout)
        .trim()
        .to_string();
    if drive_letter.is_empty() || drive_letter.len() > 2 {
        bail!("Unexpected drive letter from mount: '{}'", drive_letter);
    }

    Ok(PathBuf::from(format!("{}:\\", drive_letter)))
}

pub fn unmount_iso(iso_path: &Path) -> Result<()> {
    let ps_script = format!(
        "Dismount-DiskImage -ImagePath '{}'",
        iso_path.display()
    );
    let output = Command::new("powershell")
        .args(["-NoProfile", "-Command", &ps_script])
        .creation_flags(0x08000000)
        .output()
        .context("Failed to dismount ISO")?;

    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        bail!("Failed to dismount ISO: {}", stderr);
    }
    Ok(())
}

/// Copy ISO contents using robocopy with multi-threaded mode (/MT) for maximum speed.
/// Falls back to manual copy if robocopy is unavailable.
pub fn copy_iso_contents(
    mounted_drive: &Path,
    dest: &Path,
    progress_cb: &dyn Fn(&str),
) -> Result<()> {
    // Determine thread count: use all available cores, minimum 4, maximum 128
    let num_cpus = std::thread::available_parallelism()
        .map(|n| n.get())
        .unwrap_or(4);
    let threads = num_cpus.clamp(4, 128);

    progress_cb(&format!(
        "Copying ISO contents using {} threads...",
        threads
    ));

    // Try robocopy first — it's built into Windows and has native multi-threaded copy
    let robocopy_result = Command::new("robocopy")
        .args([
            &mounted_drive.to_string_lossy().to_string(),
            &dest.to_string_lossy().to_string(),
            "/E",                                    // Copy subdirectories including empty ones
            "/DCOPY:T",                              // Copy directory timestamps
            "/COPY:DT",                              // Copy data and timestamps (not attributes — strips read-only)
            &format!("/MT:{}", threads),             // Multi-threaded copy
            "/R:2",                                  // Retry twice on failure
            "/W:1",                                  // Wait 1 second between retries
            "/NP",                                   // No progress percentage (cleaner log)
            "/NDL",                                  // Don't log directory names
            "/NFL",                                  // Don't log file names (too noisy)
            "/NJH",                                  // No job header
        ])
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .creation_flags(0x08000000)
        .spawn();

    match robocopy_result {
        Ok(mut child) => {
            // Stream robocopy output
            if let Some(stdout) = child.stdout.take() {
                let reader = BufReader::new(stdout);
                for line in reader.lines().flatten() {
                    let trimmed = line.trim();
                    if !trimmed.is_empty() {
                        progress_cb(trimmed);
                    }
                }
            }
            let status = child.wait().context("Failed to wait for robocopy")?;
            let code = status.code().unwrap_or(-1);
            // Robocopy exit codes: 0-7 are success, 8+ are errors
            if code >= 8 {
                bail!("robocopy failed with exit code {}", code);
            }
            progress_cb(&format!("ISO contents copied successfully ({} threads)", threads));

            // Strip read-only attributes from all copied files
            // robocopy /COPY:DT should already handle this, but ensure it
            strip_readonly_recursive(dest);

            Ok(())
        }
        Err(_) => {
            // Robocopy not available — fall back to manual copy
            progress_cb("robocopy not available, falling back to single-threaded copy...");
            copy_dir_recursive(mounted_drive, dest, progress_cb)?;
            Ok(())
        }
    }
}

/// Recursively strip read-only attributes from all files
fn strip_readonly_recursive(dir: &Path) {
    if let Ok(entries) = std::fs::read_dir(dir) {
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                strip_readonly_recursive(&path);
            } else if let Ok(metadata) = std::fs::metadata(&path) {
                let mut perms = metadata.permissions();
                if perms.readonly() {
                    perms.set_readonly(false);
                    let _ = std::fs::set_permissions(&path, perms);
                }
            }
        }
    }
}

fn copy_dir_recursive(
    src: &Path,
    dst: &Path,
    progress_cb: &dyn Fn(&str),
) -> Result<()> {
    std::fs::create_dir_all(dst)?;
    for entry in std::fs::read_dir(src)? {
        let entry = entry?;
        let src_path = entry.path();
        let dst_path = dst.join(entry.file_name());

        if src_path.is_dir() {
            copy_dir_recursive(&src_path, &dst_path, progress_cb)?;
        } else {
            if let Some(name) = src_path.file_name() {
                progress_cb(&format!("Copying: {}", name.to_string_lossy()));
            }
            std::fs::copy(&src_path, &dst_path)?;
            if let Ok(metadata) = std::fs::metadata(&dst_path) {
                let mut perms = metadata.permissions();
                if perms.readonly() {
                    perms.set_readonly(false);
                    let _ = std::fs::set_permissions(&dst_path, perms);
                }
            }
        }
    }
    Ok(())
}

pub fn find_wim_file(iso_work_dir: &Path) -> Result<PathBuf> {
    let sources = iso_work_dir.join("sources");

    let install_wim = sources.join("install.wim");
    if install_wim.exists() {
        return Ok(install_wim);
    }

    let install_esd = sources.join("install.esd");
    if install_esd.exists() {
        return Ok(install_esd);
    }

    bail!(
        "No install.wim or install.esd found in {}",
        sources.display()
    );
}

pub fn find_boot_wim(iso_work_dir: &Path) -> Result<PathBuf> {
    let boot_wim = iso_work_dir.join("sources").join("boot.wim");
    if boot_wim.exists() {
        Ok(boot_wim)
    } else {
        bail!("boot.wim not found in {}", iso_work_dir.display());
    }
}

pub fn rebuild_iso(
    source_dir: &Path,
    output_iso: &Path,
    oscdimg_path: &Path,
    progress_cb: &dyn Fn(&str),
) -> Result<()> {
    progress_cb("Rebuilding ISO...");

    let etfsboot = source_dir.join("boot").join("etfsboot.com");
    let efisys = source_dir.join("efi").join("microsoft").join("boot").join("efisys.bin");

    if !etfsboot.exists() {
        bail!("etfsboot.com not found at {}", etfsboot.display());
    }
    if !efisys.exists() {
        bail!("efisys.bin not found at {}", efisys.display());
    }

    let bootdata = format!(
        "2#p0,e,b{}#pEF,e,b{}",
        etfsboot.display(),
        efisys.display()
    );

    let mut child = Command::new(oscdimg_path)
        .args([
            "-m",
            "-o",
            "-u2",
            "-udfver102",
            &format!("-bootdata:{}", bootdata),
        ])
        .arg(source_dir)
        .arg(output_iso)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .creation_flags(0x08000000)
        .spawn()
        .context("Failed to run oscdimg")?;

    // Stream stdout
    if let Some(stdout) = child.stdout.take() {
        let reader = BufReader::new(stdout);
        for line in reader.lines().flatten() {
            let trimmed = line.trim();
            if !trimmed.is_empty() {
                progress_cb(trimmed);
            }
        }
    }

    let status = child.wait().context("Failed to wait for oscdimg")?;
    if !status.success() {
        bail!("oscdimg failed with exit code {:?}", status.code());
    }

    progress_cb(&format!("ISO created: {}", output_iso.display()));
    Ok(())
}
