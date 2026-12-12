#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod desktop;
mod gpu;
mod logs;
mod monitor;
mod platform;
mod profiles;
mod theme;
mod window;

fn main() {
    let _instance =
        match platform::InstanceGuard::acquire(r"Global\com.gputuner.desktop.single-instance") {
            Ok(Some(guard)) => guard,
            Ok(None) => {
                platform::startup_message("GPU Tuner is already running.");
                return;
            }
            Err(error) => {
                platform::startup_message(&error);
                return;
            }
        };
    if let Err(e) = desktop::run() {
        platform::startup_message(&e);
    }
}
