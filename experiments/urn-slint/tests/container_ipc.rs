// SPDX-License-Identifier: MPL-2.0
//! Windows-only gate for the first three calls of Servo's run_content_process.
//! Only a synthetic channel and a fixed scalar cross the process boundary.
#[cfg(not(windows))]
fn main() {
    panic!("Windows required");
}

#[cfg(windows)]
fn main() {
    use ipc_channel::ipc::{self, IpcOneShotServer, IpcSender};
    use std::process::Command;
    use std::time::Duration;
    use urn_engine_sandbox::process::ContentProcess;

    let exe = std::env::current_exe().unwrap();
    match std::env::args().nth(1).as_deref() {
        Some("--content-process") => {
            let token = std::env::args().nth(2).unwrap();
            let (tx, rx) = ipc::channel::<u32>().unwrap_or_else(|_| std::process::exit(51));
            let bootstrap = IpcSender::<IpcSender<u32>>::connect(token)
                .unwrap_or_else(|_| std::process::exit(52));
            bootstrap
                .send(tx)
                .unwrap_or_else(|_| std::process::exit(53));
            if rx.recv().ok() != Some(42) {
                std::process::exit(54);
            }
            std::process::exit(55);
        }
        Some("--host") => {
            ipc::enable_registered_processes_only();
            let (server, token) = IpcOneShotServer::<IpcSender<u32>>::new().unwrap();
            let child = ContentProcess::spawn(&exe, &token).unwrap();
            let pid = child.id();
            let _lease = ipc::register_process_handle(child.process_handle()).unwrap();
            // Never block the supervising thread on a missing IPC peer.
            let (tx, rx) = std::sync::mpsc::channel();
            std::thread::spawn(move || {
                let result = server
                    .accept_from_pid(pid)
                    .map(|(_, sender)| sender.send(42).is_ok());
                let _ = tx.send(matches!(result, Ok(true)));
            });
            child.wait().unwrap();
            let code = child.exit_code().unwrap().unwrap();
            let stage = match code {
                51 => "child channel creation",
                52 => "connect to host pipe",
                53 => "transfer reply endpoint",
                54 => "receive response",
                124 => "handshake timeout",
                _ => "child exit",
            };
            assert_eq!(code, 55, "IPC failure during {stage}");
            assert_eq!(rx.recv_timeout(Duration::from_secs(2)), Ok(true));
        }
        Some("--list") => println!("container_ipc: test"),
        _ => {
            for confined in [false, true] {
                let mut command = Command::new(&exe);
                command
                    .arg("--host")
                    .env_remove("URN_RENDERER_APPCONTAINER");
                if confined {
                    command.env("URN_RENDERER_APPCONTAINER", "1");
                }
                assert!(
                    command.status().unwrap().success(),
                    "IPC handshake failed (AppContainer={confined})"
                );
                println!("IPC peer and reply verified (AppContainer={confined})");
            }
        }
    }
}
