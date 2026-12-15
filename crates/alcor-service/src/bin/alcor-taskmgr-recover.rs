#![windows_subsystem = "windows"]
fn main() {
    std::process::exit(alcor_service::taskmgr::recover_main());
}
