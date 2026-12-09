mod judge;
mod memory;
mod rules;
mod saved;
mod scan;
mod storage;
mod trash_can;

// What differs between computers. Each offers the same modules with the same parts.
#[cfg(target_os = "macos")]
#[path = "mac/mod.rs"]
mod system;
#[cfg(windows)]
#[path = "windows/mod.rs"]
mod system;

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        .manage(storage::Storage::default())
        .manage(memory::Memory::default())
        .invoke_handler(tauri::generate_handler![
            storage::disk_info,
            storage::start_scan,
            storage::cancel_scan,
            storage::open_folder,
            storage::suggestions,
            storage::move_to_trash,
            storage::undo_trash,
            storage::trash_info,
            storage::empty_trash,
            storage::delete_forever,
            storage::last_scan,
            storage::back_to_map,
            storage::uninstall_app,
            storage::uninstall_progress,
            #[cfg(windows)]
            storage::open_app_list,
            storage::show_in_finder,
            storage::open_trash,
            #[cfg(target_os = "macos")]
            storage::open_disk_access_settings,
            memory::memory_snapshot,
            memory::quit_app,
            memory::stop_process,
        ])
        .setup(|app| {
            if cfg!(debug_assertions) {
                app.handle().plugin(
                    tauri_plugin_log::Builder::default()
                        .level(log::LevelFilter::Info)
                        .build(),
                )?;
            }
            memory::start_watching(app.handle().clone());
            Ok(())
        })
        .run(tauri::generate_context!())
        .expect("error while running Acre");
}
