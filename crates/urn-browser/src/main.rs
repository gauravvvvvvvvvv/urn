// SPDX-License-Identifier: MPL-2.0

// Tested independently until the engine exposes a download stream.
#[cfg(test)]
mod download_sink;

#[cfg(any(windows, test))]
mod workspace;
#[cfg(any(windows, test))]
mod split_layout;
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
    let temporary = std::env::args().nth(1).as_deref() == Some("--temporary-window");
    if temporary && std::env::args().len() != 2 {
        eprintln!("Temporary window accepts no URL or profile argument.");
        return std::process::ExitCode::FAILURE;
    }
    match windows::run(temporary) {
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
