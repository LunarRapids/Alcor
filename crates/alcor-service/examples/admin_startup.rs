//! Isolated VM smoke fixture for the administrator startup transport.
//! Never run management modes on a developer's desktop.
//! Build with `--release`; development hosts cannot register persistent grants.
const ID: &str = "dev.alcor.admin-transport-test";
fn main() {
    alcor_service::admin::configure_support(!cfg!(debug_assertions));
    if let Some(code) = alcor_service::admin::run_mode(ID) {
        std::process::exit(code);
    }
    let args: Vec<_> = std::env::args().collect();
    if args.iter().any(|a| a == "status") {
        std::fs::write(
            std::env::temp_dir().join("alcor-admin-transport-status.json"),
            serde_json::to_vec(&alcor_service::admin::status(ID)).unwrap(),
        )
        .unwrap();
        return;
    }
    if !alcor_core::privilege::is_elevated()
        && alcor_service::admin::enabled(ID)
        && !args.iter().any(|a| a == alcor_service::admin::FALLBACK)
    {
        if let Err(error) = alcor_service::admin::prepare(ID, &args, true).and_then(|p| p.commit())
        {
            std::fs::write(
                std::env::temp_dir().join("alcor-admin-transport-error.txt"),
                error.diagnostic().as_bytes(),
            )
            .unwrap();
            std::process::exit(1);
        }
        return;
    }
    let path = std::env::temp_dir().join("alcor-admin-transport-result.json");
    std::fs::write(
        path,
        serde_json::to_vec(&serde_json::json!({
            "pid": std::process::id(), "elevated": alcor_core::privilege::is_elevated(),
            "hidden": args.iter().any(|a| a == "--hidden"),
            "updated": args.iter().any(|a| a == "--updated"),
        }))
        .unwrap(),
    )
    .unwrap();
    alcor_service::admin::acknowledge(&args);
}
