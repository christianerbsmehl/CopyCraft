//! The desktop app: one window in front of `copycraft-session`. It has no rules of its own.

mod angle;
mod commands;
mod computer;
mod map;
mod spots;
pub mod view;
pub mod work;

use std::{env, path::PathBuf};

use tauri::{Manager, WindowEvent};

use commands::Jobs;

/// `--simulate FILE` puts a simulated drive in front, as on the command line (R-C2).
fn simulation(args: impl Iterator<Item = String>) -> Option<PathBuf> {
    let mut args = args.skip_while(|arg| arg != "--simulate").skip(1);
    args.next().map(PathBuf::from)
}

pub fn run() {
    let args = env::args_os().filter_map(|arg| arg.into_string().ok());
    tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        .manage(Jobs::new(simulation(args)))
        .invoke_handler(tauri::generate_handler![
            commands::start_source,
            commands::drives,
            commands::disc,
            commands::unfinished,
            commands::names,
            commands::album,
            commands::keep_album,
            commands::settings,
            commands::keep_settings,
            commands::cover,
            commands::take_cover,
            commands::keep_cover,
            commands::plan,
            commands::rip,
            commands::spot,
            commands::cancel,
            commands::finish,
        ])
        .on_window_event(|window, event| {
            // A rip ends tidily first: with its log and without half files. Then the app closes.
            if let WindowEvent::CloseRequested { api, .. } = event {
                if window.state::<Jobs>().close() {
                    api.prevent_close();
                }
            }
        })
        .run(tauri::generate_context!())
        .expect("the app could not start");
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_simulated_drive_can_be_named_at_the_start() {
        let parse = |line: &str| simulation(line.split(' ').map(String::from));
        assert_eq!(parse("app --simulate cd.toml"), Some("cd.toml".into()));
        assert_eq!(parse("app --simulate"), None);
        assert_eq!(parse("app"), None);
    }
}
