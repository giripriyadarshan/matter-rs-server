//! Matter Controller Server CLI entrypoint alias (`matter-rs-server`).

#[tokio::main]
async fn main() {
    if let Err(err) = matter_rs_server::run_cli_daemon().await {
        eprintln!("{err}");
        std::process::exit(1);
    }
}
