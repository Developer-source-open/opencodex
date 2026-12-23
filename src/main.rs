mod agent;
mod api;
mod git;
mod models;
mod provider;
mod state;
mod store;
mod tools;

use state::AppState;
use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;

fn print_help() {
    println!(
        "OpenCodex {}\n\nAn open-source, local coding agent workspace.\n\nUSAGE:\n    opencodex [OPTIONS]\n\nOPTIONS:\n    --port <PORT>    Port to listen on (default: 4310 or OPENCODEX_PORT)\n    --no-open        Do not open the browser on start\n    -h, --help       Show this help\n    -V, --version    Show the version\n\nENVIRONMENT:\n    OPENCODEX_PORT       Port to listen on\n    OPENCODEX_DATA_DIR   Folder for settings, projects and threads\n    OPENCODEX_NO_OPEN    Set to 1 to skip opening the browser",
        env!("CARGO_PKG_VERSION")
    );
}

#[tokio::main]
async fn main() {
    let mut port: u16 = std::env::var("OPENCODEX_PORT")
        .ok()
        .and_then(|value| value.parse().ok())
        .unwrap_or(4310);
    let mut open_browser = std::env::var("OPENCODEX_NO_OPEN")
        .map(|value| value != "1")
        .unwrap_or(true);
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--port" => {
                let Some(value) = args.next() else {
                    eprintln!("error: --port needs a number");
                    std::process::exit(2);
                };
                match value.parse::<u16>() {
                    Ok(parsed) if parsed > 0 => port = parsed,
                    _ => {
                        eprintln!("error: invalid port: {value}");
                        std::process::exit(2);
                    }
                }
            }
            "--no-open" => open_browser = false,
            "-h" | "--help" => {
                print_help();
                return;
            }
            "-V" | "--version" => {
                println!("opencodex {}", env!("CARGO_PKG_VERSION"));
                return;
            }
            other => {
                eprintln!("error: unknown argument: {other}\nRun opencodex --help for usage.");
                std::process::exit(2);
            }
        }
    }

    let data_dir = store::default_data_dir();
    let client = reqwest::Client::builder()
        .connect_timeout(Duration::from_secs(15))
        .user_agent(format!("opencodex/{}", env!("CARGO_PKG_VERSION")))
        .build()
        .expect("could not build the HTTP client");

    let state = Arc::new(AppState::new(data_dir.clone(), client));
    let app = api::router(state.clone());

    let address = SocketAddr::from(([127, 0, 0, 1], port));
    let listener = match tokio::net::TcpListener::bind(address).await {
        Ok(listener) => listener,
        Err(error) => {
            eprintln!("error: could not listen on http://{address}: {error}");
            std::process::exit(1);
        }
    };
    let url = format!("http://127.0.0.1:{port}");
    println!("OpenCodex {}", env!("CARGO_PKG_VERSION"));
    println!("Local:    {url}");
    println!("Data:     {}", data_dir.display());
    println!("Press Ctrl+C to stop.");

    if open_browser {
        let url_clone = url.clone();
        let _ = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(350));
            #[cfg(target_os = "macos")]
            let _ = std::process::Command::new("open").arg(&url_clone).spawn();
            #[cfg(target_os = "windows")]
            let _ = std::process::Command::new("cmd")
                .args(["/C", "start", "", &url_clone])
                .spawn();
            #[cfg(all(unix, not(target_os = "macos")))]
            let _ = std::process::Command::new("xdg-open").arg(&url_clone).spawn();
        });
    }

    if let Err(error) = axum::serve(listener, app).await {
        eprintln!("error: server stopped: {error}");
        std::process::exit(1);
    }
}
