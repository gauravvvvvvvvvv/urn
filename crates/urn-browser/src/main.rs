// SPDX-License-Identifier: MPL-2.0

// Experimental original-fetch consumer is not exposed in the normal UI.
#[cfg(any(test, all(windows, feature = "original-fetch-consumer")))]
mod download_sink;
#[cfg(any(test, all(windows, feature = "original-fetch-consumer")))]
mod download_receiver;
#[cfg(all(windows, feature = "original-fetch-consumer"))]
mod original_fetch_consumer;
#[cfg(all(windows, feature = "original-fetch-consumer"))]
mod download_consent;

#[cfg(any(windows, test))]
mod workspace;
#[cfg(any(windows, test))]
mod console_log;
#[cfg(windows)]
mod browser_model;
#[cfg(windows)]
mod library;
#[cfg(windows)]
mod session_store;
#[cfg(windows)]
mod toolbar;
#[cfg(windows)]
mod windows;

#[cfg(windows)]
fn main() -> std::process::ExitCode {
    // Mirrors Servo's upstream multiprocess test entry point.
    let mut args = std::env::args().skip(1);
    if args.next().as_deref() == Some("--content-process") {
        #[cfg(feature = "servo-multiprocess")]
        if let Some(token) = args.next().filter(|token| !token.is_empty()) {
            if args.next().is_none() {
                urn_engine::run_content_process(token);
                return std::process::ExitCode::SUCCESS;
            }
        }
        eprintln!("Invalid or unsupported Servo content-process bootstrap.");
        return std::process::ExitCode::FAILURE;
    }
    match windows::run() {
        Ok(()) => std::process::ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("URN: {error}");
            std::process::ExitCode::FAILURE
        }
    }
}

#[cfg(not(windows))]
fn main() -> std::process::ExitCode {
    eprintln!("URN requires Windows.");
    std::process::ExitCode::FAILURE
}
