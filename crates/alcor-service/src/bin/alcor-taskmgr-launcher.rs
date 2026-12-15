#![windows_subsystem = "windows"]
fn main() {
    if let Some(code) = alcor_service::admin::launcher_mode() {
        std::process::exit(code);
    }
    std::process::exit(alcor_service::taskmgr::launcher_main());
}
