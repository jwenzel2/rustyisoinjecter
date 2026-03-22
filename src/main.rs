#![windows_subsystem = "windows"]

mod driver;
mod elevation;
mod iso;
mod utils;
mod wim;

use std::io::Write;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

slint::include_modules!();

fn main() {
    // Auto-elevate to admin if not already — DISM requires it
    if !elevation::is_elevated() {
        if elevation::relaunch_elevated(&[]).is_ok() {
            std::process::exit(0);
        }
    }

    let app = MainWindow::new().unwrap();
    let tools = utils::ToolPaths::detect();

    let tool_msg = tools.missing_tools_message();
    if !tool_msg.is_empty() {
        app.set_tool_status(tool_msg.into());
    }

    let tools = Arc::new(tools);
    let drivers: Arc<Mutex<Vec<driver::DriverInfo>>> = Arc::new(Mutex::new(Vec::new()));
    // Store analyzed edition info: Vec<(index, name, description, size_mb)>
    let editions: Arc<Mutex<Vec<wim::WimEdition>>> = Arc::new(Mutex::new(Vec::new()));

    // Browse ISO
    {
        let app_weak = app.as_weak();
        let editions = Arc::clone(&editions);
        app.on_browse_iso(move || {
            let dialog = rfd::FileDialog::new()
                .set_title("Select Windows ISO")
                .add_filter("ISO Image", &["iso"]);
            if let Some(path) = dialog.pick_file() {
                if let Some(app) = app_weak.upgrade() {
                    app.set_iso_path(path.to_string_lossy().to_string().into());
                    // Reset analysis state when a new ISO is selected
                    app.set_iso_analyzed(false);
                    app.set_selected_edition_index(-1);
                    app.set_edition_list(Default::default());
                    app.set_edition_info("".into());
                    editions.lock().unwrap().clear();
                }
            }
        });
    }

    // Browse driver
    {
        let app_weak = app.as_weak();
        let drivers = Arc::clone(&drivers);
        app.on_browse_driver(move || {
            let dialog = rfd::FileDialog::new()
                .set_title("Select Driver (.inf, .exe, or folder)")
                .add_filter("Driver files", &["inf", "exe"])
                .add_filter("All files", &["*"]);
            if let Some(path) = dialog.pick_file() {
                if let Some(app) = app_weak.upgrade() {
                    let name = path
                        .file_name()
                        .unwrap_or_default()
                        .to_string_lossy()
                        .to_string();
                    let dtype = match path.extension().and_then(|e| e.to_str()) {
                        Some(ext) if ext.eq_ignore_ascii_case("inf") => "inf",
                        Some(ext) if ext.eq_ignore_ascii_case("exe") => "exe",
                        _ => "folder",
                    };

                    let info = driver::DriverInfo {
                        name: name.clone(),
                        path: path.clone(),
                        driver_type: match dtype {
                            "inf" => driver::DriverType::Inf,
                            "exe" => driver::DriverType::Exe,
                            _ => driver::DriverType::Folder,
                        },
                        inf_files: Vec::new(),
                    };

                    drivers.lock().unwrap().push(info);
                    update_driver_list(&app, &drivers);
                }
            }
        });
    }

    // Remove driver
    {
        let app_weak = app.as_weak();
        let drivers = Arc::clone(&drivers);
        app.on_remove_driver(move |idx| {
            let idx = idx as usize;
            let mut list = drivers.lock().unwrap();
            if idx < list.len() {
                list.remove(idx);
            }
            if let Some(app) = app_weak.upgrade() {
                update_driver_list(&app, &drivers);
            }
        });
    }

    // Browse output
    {
        let app_weak = app.as_weak();
        app.on_browse_output(move || {
            let dialog = rfd::FileDialog::new()
                .set_title("Save ISO As")
                .add_filter("ISO Image", &["iso"])
                .set_file_name("Windows11_WithDrivers.iso");
            if let Some(path) = dialog.save_file() {
                if let Some(app) = app_weak.upgrade() {
                    app.set_output_path(path.to_string_lossy().to_string().into());
                }
            }
        });
    }

    // Toggle log
    {
        let app_weak = app.as_weak();
        app.on_toggle_log(move || {
            if let Some(app) = app_weak.upgrade() {
                app.set_log_visible(!app.get_log_visible());
            }
        });
    }

    // Edition selected
    {
        let app_weak = app.as_weak();
        let editions = Arc::clone(&editions);
        app.on_edition_selected(move |combo_idx| {
            if let Some(app) = app_weak.upgrade() {
                let eds = editions.lock().unwrap();
                let idx = combo_idx as usize;
                if idx < eds.len() {
                    let ed = &eds[idx];
                    app.set_selected_edition_index(combo_idx);
                    app.set_edition_info(
                        format!(
                            "Index {}: {} — {} MB",
                            ed.index, ed.description, ed.size_mb
                        )
                        .into(),
                    );
                }
            }
        });
    }

    // Analyze ISO
    {
        let app_weak = app.as_weak();
        let tools = Arc::clone(&tools);
        let editions = Arc::clone(&editions);
        app.on_analyze_iso(move || {
            let app_weak = app_weak.clone();
            let tools = Arc::clone(&tools);
            let editions = Arc::clone(&editions);

            let iso_path = {
                let app = app_weak.upgrade().unwrap();
                app.set_analyzing(true);
                app.set_iso_analyzed(false);
                app.set_log_text("".into());
                app.set_status_text("Analyzing ISO...".into());
                app.get_iso_path().to_string()
            };

            std::thread::spawn(move || {
                let result = run_analyze(
                    &tools,
                    &PathBuf::from(&iso_path),
                    &editions,
                    app_weak.clone(),
                );

                let app_weak2 = app_weak.clone();
                let editions2 = Arc::clone(&editions);
                slint::invoke_from_event_loop(move || {
                    if let Some(app) = app_weak2.upgrade() {
                        app.set_analyzing(false);
                        match result {
                            Ok(()) => {
                                let eds = editions2.lock().unwrap();
                                let names: Vec<slint::SharedString> = eds
                                    .iter()
                                    .map(|e| {
                                        format!("Index {}: {}", e.index, e.name).into()
                                    })
                                    .collect();
                                let model = std::rc::Rc::new(slint::VecModel::from(names));
                                app.set_edition_list(model.into());
                                app.set_iso_analyzed(true);

                                if eds.len() == 1 {
                                    // Auto-select if only one edition
                                    app.set_selected_edition_index(0);
                                    app.set_edition_info(
                                        format!(
                                            "Index {}: {} — {} MB",
                                            eds[0].index, eds[0].description, eds[0].size_mb
                                        )
                                        .into(),
                                    );
                                } else {
                                    app.set_selected_edition_index(-1);
                                    app.set_edition_info("".into());
                                }

                                app.set_status_text(
                                    format!("Found {} edition(s). Select one to continue.", eds.len())
                                        .into(),
                                );
                            }
                            Err(e) => {
                                app.set_status_text(format!("Analysis failed: {}", e).into());
                                append_log(&app, &format!("\nERROR: {:#}", e));
                            }
                        }
                    }
                })
                .ok();
            });
        });
    }

    // Start build
    {
        let app_weak = app.as_weak();
        let tools = Arc::clone(&tools);
        let drivers = Arc::clone(&drivers);
        let editions = Arc::clone(&editions);
        app.on_start_build(move || {
            let app_weak = app_weak.clone();
            let tools = Arc::clone(&tools);
            let drivers = Arc::clone(&drivers);
            let editions = Arc::clone(&editions);

            let (iso_path, output_path, selected_idx) = {
                let app = app_weak.upgrade().unwrap();
                app.set_building(true);
                app.set_progress(0.0);
                app.set_log_text("".into());
                (
                    app.get_iso_path().to_string(),
                    app.get_output_path().to_string(),
                    app.get_selected_edition_index(),
                )
            };

            // Get the WIM index for the selected edition
            let keep_index = {
                let eds = editions.lock().unwrap();
                let idx = selected_idx as usize;
                if idx < eds.len() {
                    eds[idx].index
                } else {
                    1 // fallback
                }
            };

            std::thread::spawn(move || {
                let result = run_build(
                    &tools,
                    &drivers,
                    &PathBuf::from(&iso_path),
                    &PathBuf::from(&output_path),
                    keep_index,
                    app_weak.clone(),
                );

                let app_weak2 = app_weak.clone();
                slint::invoke_from_event_loop(move || {
                    if let Some(app) = app_weak2.upgrade() {
                        app.set_building(false);
                        app.set_progress(1.0);
                        match result {
                            Ok(()) => {
                                app.set_status_text("Build complete!".into());
                            }
                            Err(e) => {
                                app.set_status_text(format!("Error: {}", e).into());
                                append_log(&app, &format!("\nERROR: {:#}", e));
                            }
                        }
                    }
                })
                .ok();
            });
        });
    }

    app.run().unwrap();
}

fn update_driver_list(
    app: &MainWindow,
    drivers: &Arc<Mutex<Vec<driver::DriverInfo>>>,
) {
    let list = drivers.lock().unwrap();
    let entries: Vec<DriverEntry> = list
        .iter()
        .map(|d| DriverEntry {
            name: d.name.clone().into(),
            path: d.path.to_string_lossy().to_string().into(),
            driver_type: d.driver_type.as_str().into(),
        })
        .collect();
    let model = std::rc::Rc::new(slint::VecModel::from(entries));
    app.set_drivers(model.into());
}

fn append_log(app: &MainWindow, msg: &str) {
    let current = app.get_log_text().to_string();
    let new_text = if current.is_empty() {
        msg.to_string()
    } else {
        format!("{}\n{}", current, msg)
    };
    app.set_log_text(new_text.into());
}

fn log(app_weak: &slint::Weak<MainWindow>, msg: &str) {
    let msg = msg.to_string();
    let weak = app_weak.clone();
    slint::invoke_from_event_loop(move || {
        if let Some(app) = weak.upgrade() {
            append_log(&app, &msg);
        }
    })
    .ok();
}

/// Log to both the UI and a file.
fn log_both(app_weak: &slint::Weak<MainWindow>, log_file: &Arc<Mutex<std::fs::File>>, msg: &str) {
    log(app_weak, msg);
    if let Ok(mut f) = log_file.lock() {
        let _ = writeln!(f, "{}", msg);
    }
}

/// Create a log file in a `logs/` directory next to the executable.
fn create_log_file() -> Option<Arc<Mutex<std::fs::File>>> {
    let logs_dir = std::env::current_exe()
        .ok()?
        .parent()?
        .join("logs");
    std::fs::create_dir_all(&logs_dir).ok()?;

    let st = unsafe {
        windows::Win32::System::SystemInformation::GetLocalTime()
    };
    let filename = format!(
        "{:04}-{:02}-{:02}_{:02}-{:02}-{:02}.log",
        st.wYear, st.wMonth, st.wDay, st.wHour, st.wMinute, st.wSecond
    );

    let path = logs_dir.join(&filename);
    let file = std::fs::File::create(&path).ok()?;
    Some(Arc::new(Mutex::new(file)))
}

fn set_status(app_weak: &slint::Weak<MainWindow>, msg: &str) {
    let msg = msg.to_string();
    let weak = app_weak.clone();
    slint::invoke_from_event_loop(move || {
        if let Some(app) = weak.upgrade() {
            app.set_status_text(msg.into());
        }
    })
    .ok();
}

fn set_progress(app_weak: &slint::Weak<MainWindow>, value: f32) {
    let weak = app_weak.clone();
    slint::invoke_from_event_loop(move || {
        if let Some(app) = weak.upgrade() {
            app.set_progress(value);
        }
    })
    .ok();
}

/// Analyze the ISO: mount it, find install.wim, get edition info
fn run_analyze(
    tools: &utils::ToolPaths,
    iso_path: &PathBuf,
    editions: &Arc<Mutex<Vec<wim::WimEdition>>>,
    app_weak: slint::Weak<MainWindow>,
) -> anyhow::Result<()> {
    if !elevation::is_elevated() {
        log(&app_weak, "WARNING: Not running as Administrator. DISM operations will likely fail.");
    }

    utils::validate_iso(iso_path)?;

    // Mount ISO
    set_status(&app_weak, "Mounting ISO...");
    log(&app_weak, &format!("Mounting ISO: {}", iso_path.display()));
    let mounted = iso::mount_iso(iso_path)?;
    log(&app_weak, &format!("Mounted at: {}", mounted.display()));

    // Find install.wim on the mounted ISO
    let sources = mounted.join("sources");
    let install_wim = if sources.join("install.wim").exists() {
        sources.join("install.wim")
    } else if sources.join("install.esd").exists() {
        // Unmount and bail
        let _ = iso::unmount_iso(iso_path);
        anyhow::bail!("install.esd found instead of install.wim. ESD format is not supported for driver injection. Please use an ISO with install.wim.");
    } else {
        let _ = iso::unmount_iso(iso_path);
        anyhow::bail!("No install.wim or install.esd found in ISO.");
    };

    // Get WIM info
    set_status(&app_weak, "Reading WIM editions...");
    let result = wim::get_wim_info(&tools.dism, &install_wim, &|msg| {
        log(&app_weak, msg);
    });

    // Always unmount
    log(&app_weak, "Unmounting ISO...");
    let _ = iso::unmount_iso(iso_path);

    let wim_editions = result?;

    // Store editions
    let mut eds = editions.lock().unwrap();
    *eds = wim_editions;

    log(&app_weak, &format!("\nFound {} edition(s):", eds.len()));
    for ed in eds.iter() {
        log(
            &app_weak,
            &format!(
                "  Index {}: {} ({}) — {} MB",
                ed.index, ed.name, ed.description, ed.size_mb
            ),
        );
    }

    Ok(())
}

fn run_build(
    tools: &utils::ToolPaths,
    drivers: &Arc<Mutex<Vec<driver::DriverInfo>>>,
    iso_path: &PathBuf,
    output_path: &PathBuf,
    keep_index: u32,
    app_weak: slint::Weak<MainWindow>,
) -> anyhow::Result<()> {
    // Create log file for this build
    let lf = create_log_file();
    // Macro-like closure to log to both UI and file
    let logb = |msg: &str| {
        if let Some(ref f) = lf {
            log_both(&app_weak, f, msg);
        } else {
            log(&app_weak, msg);
        }
    };

    if !elevation::is_elevated() {
        logb("WARNING: Not running as Administrator. DISM operations will likely fail.");
        logb("Please restart GrustyISOInjecter as Administrator.");
    }

    let oscdimg = tools
        .oscdimg
        .as_ref()
        .ok_or_else(|| anyhow::anyhow!("oscdimg.exe not found. Please install Windows ADK."))?;

    utils::validate_iso(iso_path)?;

    logb(&format!("Source ISO: {}", iso_path.display()));
    logb(&format!("Output ISO: {}", output_path.display()));
    logb(&format!("Selected edition index: {}", keep_index));

    // Create work directory
    let work_dir = utils::create_work_dir()?;
    let work_path = work_dir.path().to_path_buf();
    logb(&format!("Work directory: {}", work_path.display()));

    // Step 1: Prepare drivers
    set_status(&app_weak, "Preparing drivers...");
    set_progress(&app_weak, 0.05);
    let driver_list = drivers.lock().unwrap().clone();
    let mut all_driver_paths: Vec<PathBuf> = Vec::new();

    let mut failed_drivers: Vec<String> = Vec::new();
    for drv in &driver_list {
        logb(&format!("Preparing driver: {}", drv.name));
        let build_log_weak = app_weak.clone();
        let lf_clone = lf.clone();
        match driver::prepare_driver(
            &drv.path,
            tools.seven_zip.as_deref(),
            tools.innoextract.as_deref(),
            &work_path,
            &|msg| {
                if let Some(ref f) = lf_clone {
                    log_both(&build_log_weak, f, msg);
                } else {
                    log(&build_log_weak, msg);
                }
            },
        ) {
            Ok(prepared) => {
                match prepared.driver_type {
                    driver::DriverType::Inf => {
                        if let Some(parent) = prepared.path.parent() {
                            all_driver_paths.push(parent.to_path_buf());
                        }
                    }
                    driver::DriverType::Exe | driver::DriverType::Folder => {
                        for inf in &prepared.inf_files {
                            if let Some(parent) = inf.parent() {
                                all_driver_paths.push(parent.to_path_buf());
                            }
                        }
                    }
                }
                logb(&format!(
                    "  Found {} .inf file(s)",
                    prepared.inf_files.len()
                ));
            }
            Err(e) => {
                logb(&format!("  ERROR processing {}: {:#}", drv.name, e));
                failed_drivers.push(drv.name.clone());
            }
        }
    }

    if !failed_drivers.is_empty() {
        logb(&format!(
            "\nWARNING: {} driver(s) failed to process: {}",
            failed_drivers.len(),
            failed_drivers.join(", ")
        ));
    }

    all_driver_paths.sort();
    all_driver_paths.dedup();

    if all_driver_paths.is_empty() {
        anyhow::bail!("No valid driver files found");
    }

    // Step 2: Mount and copy ISO
    set_status(&app_weak, "Mounting ISO...");
    set_progress(&app_weak, 0.10);
    logb(&format!("Mounting ISO: {}", iso_path.display()));
    let mounted = iso::mount_iso(iso_path)?;
    logb(&format!("Mounted at: {}", mounted.display()));

    let iso_work = work_path.join("iso_contents");
    set_status(&app_weak, "Copying ISO contents...");
    set_progress(&app_weak, 0.15);

    let copy_weak = app_weak.clone();
    let lf_copy = lf.clone();
    let copy_result = iso::copy_iso_contents(&mounted, &iso_work, &|msg| {
        if let Some(ref f) = lf_copy {
            log_both(&copy_weak, f, msg);
        } else {
            log(&copy_weak, msg);
        }
    });

    logb("Unmounting source ISO...");
    let _ = iso::unmount_iso(iso_path);

    copy_result?;

    // Remove ei.cfg, PID.txt, and other unnecessary edition-related files
    let sources_dir = iso_work.join("sources");
    if sources_dir.exists() {
        if let Ok(entries) = std::fs::read_dir(&sources_dir) {
            for entry in entries.flatten() {
                let name = entry.file_name().to_string_lossy().to_lowercase();
                if name == "ei.cfg" || name == "pid.txt"
                    || (name.starts_with("install") && name.ends_with(".clg"))
                {
                    let file_path = entry.path();
                    let display_name = entry.file_name().to_string_lossy().to_string();
                    if let Ok(metadata) = std::fs::metadata(&file_path) {
                        let mut perms = metadata.permissions();
                        if perms.readonly() {
                            perms.set_readonly(false);
                            let _ = std::fs::set_permissions(&file_path, perms);
                        }
                    }
                    match std::fs::remove_file(&file_path) {
                        Ok(()) => logb(&format!("Removed {}", display_name)),
                        Err(e) => logb(&format!("WARNING: Failed to remove {}: {}", display_name, e)),
                    }
                }
            }
        }
    }

    set_progress(&app_weak, 0.30);

    // Step 3: Strip install.wim to selected edition only
    set_status(&app_weak, &format!("Stripping install.wim to index {}...", keep_index));
    let install_wim = iso::find_wim_file(&iso_work)?;
    logb(&format!("Found: {}", install_wim.display()));

    if install_wim.extension().and_then(|e| e.to_str()) == Some("esd") {
        anyhow::bail!("install.esd is not supported for driver injection. Please use an ISO with install.wim.");
    }

    let stale_weak = app_weak.clone();
    let lf_stale = lf.clone();
    wim::cleanup_stale_mounts(&tools.dism, &|msg| {
        if let Some(ref f) = lf_stale {
            log_both(&stale_weak, f, msg);
        } else {
            log(&stale_weak, msg);
        }
    });

    let strip_weak = app_weak.clone();
    let lf_strip = lf.clone();
    wim::strip_to_single_index(&tools.dism, &install_wim, keep_index, &|msg| {
        if let Some(ref f) = lf_strip {
            log_both(&strip_weak, f, msg);
        } else {
            log(&strip_weak, msg);
        }
    })?;

    set_progress(&app_weak, 0.45);

    // Step 4: Inject drivers into the single remaining install.wim index
    set_status(&app_weak, "Injecting drivers into install.wim...");
    logb("Injecting drivers into install.wim (single index)...");

    let inject_weak = app_weak.clone();
    let lf_inject = lf.clone();
    wim::inject_drivers_single_index(
        &tools.dism,
        &install_wim,
        &all_driver_paths,
        &|msg| {
            if let Some(ref f) = lf_inject {
                log_both(&inject_weak, f, msg);
            } else {
                log(&inject_weak, msg);
            }
        },
    )?;

    set_progress(&app_weak, 0.80);
    logb("boot.wim left untouched.");

    // Step 5: Rebuild ISO
    set_status(&app_weak, "Rebuilding ISO...");
    let rebuild_weak = app_weak.clone();
    let lf_rebuild = lf.clone();
    iso::rebuild_iso(&iso_work, output_path, oscdimg, &|msg| {
        if let Some(ref f) = lf_rebuild {
            log_both(&rebuild_weak, f, msg);
        } else {
            log(&rebuild_weak, msg);
        }
    })?;
    set_progress(&app_weak, 1.0);

    logb(&format!("\nDone! Output ISO: {}", output_path.display()));

    Ok(())
}
