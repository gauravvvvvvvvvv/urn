// SPDX-License-Identifier: MPL-2.0

// Experimental original-fetch consumer is opt-in in the native UI.
#[cfg(all(windows, feature = "original-fetch-consumer"))]
mod download_consent;
#[cfg(any(test, all(windows, feature = "original-fetch-consumer")))]
mod download_receiver;
#[cfg(any(test, all(windows, feature = "original-fetch-consumer")))]
mod download_sink;
#[cfg(all(windows, feature = "original-fetch-consumer"))]
mod original_fetch_consumer;
// Isolated tests only: never expose real credentials to the unsandboxed preview.
#[cfg(all(test, windows))]
mod credential_vault;

#[cfg(windows)]
mod browser_model;
#[cfg(any(windows, test))]
mod console_log;
#[cfg(windows)]
mod library;
#[cfg(windows)]
mod session_store;
#[cfg(any(windows, test))]
mod split_layout;
#[cfg(any(windows, test))]
mod temporary_root;
#[cfg(windows)]
mod native_icons;
#[cfg(windows)]
mod native_menu;
#[cfg(windows)]
mod toolbar;
#[cfg(windows)]
mod windows;
#[cfg(any(windows, test))]
mod workspace;
#[cfg(any(windows, test))]
mod zoom;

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
    if std::env::args().nth(1).as_deref() == Some("--temporary-supervisor") {
        if std::env::args().len() != 2 {
            eprintln!("Temporary supervisor accepts no path or URL.");
            return std::process::ExitCode::FAILURE;
        }
        return match temporary_root::supervise(std::env::current_exe()) {
            Ok(status) if status.success() => std::process::ExitCode::SUCCESS,
            Ok(_) => std::process::ExitCode::FAILURE,
            Err(error) => {
                eprintln!("Temporary supervisor: {error}");
                std::process::ExitCode::FAILURE
            }
        };
    }
    let temporary = std::env::args().nth(1).as_deref() == Some("--temporary-window");
    if temporary && std::env::args().len() != 2 {
        eprintln!("Temporary window accepts no URL or profile argument.");
        return std::process::ExitCode::FAILURE;
    }
    let root = if temporary {
        match temporary_root::TempRoot::create(&std::env::temp_dir()) {
            Ok(root) => {
                // SAFETY: On Windows the standard library documents environment
                // mutation as safe even with threads. Set before Servo initialization
                // and inherit these paths in any content subprocesses.
                unsafe {
                    std::env::set_var("TEMP", root.path());
                    std::env::set_var("TMP", root.path());
                }
                Some(root)
            }
            Err(error) => {
                eprintln!("URN temporary root creation failed: {error}");
                return std::process::ExitCode::FAILURE;
            }
        }
    } else {
        None
    };
    let result = windows::run(temporary);
    if let Some(root) = root {
        if let Err(error) = root.cleanup() {
            eprintln!("URN temporary root cleanup failed: {error}");
            return std::process::ExitCode::FAILURE;
        }
    }
    match result {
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
