// SPDX-License-Identifier: MPL-2.0
//! Standalone native debugger for a fixed synthetic loopback page.
//! No normal browser profile, remote debugger socket, arbitrary URL or vault.
#[cfg(windows)]
mod fixture {
    use serde_json::Value;
    use std::{
        error::Error,
        io::{BufRead, BufReader, Write},
        net::TcpListener,
        ptr::null_mut,
        sync::{
            Arc,
            atomic::{AtomicBool, AtomicU32, Ordering},
        },
        thread,
        time::{Duration, Instant},
    };
    use urn_engine::{
        DebugAction, EngineConfig, Event, Session, Url, ViewEvent, Viewport, start_offscreen,
    };
    use windows_sys::Win32::{
        Foundation::{HWND, LPARAM, LRESULT, WPARAM},
        System::LibraryLoader::GetModuleHandleW,
        UI::WindowsAndMessaging::*,
    };

    type Result<T> = std::result::Result<T, Box<dyn Error>>;
    const SCRIPT: &str = "let pulse = 0;\nfunction tick() {\n  pulse += 1;\n  document.title = 'pulse-' + pulse;\n}\nsetInterval(tick, 100);\n";
    const HTML: &str = "<!doctype html><title>fixture</title><script src='/script.js'></script>";
    static COMMAND: AtomicU32 = AtomicU32::new(0);

    struct Server {
        url: Url,
        stop: Arc<AtomicBool>,
        worker: Option<thread::JoinHandle<()>>,
    }
    impl Server {
        fn new() -> Result<Self> {
            let listener = TcpListener::bind("127.0.0.1:0")?;
            listener.set_nonblocking(true)?;
            let url = Url::parse(&format!("http://{}/", listener.local_addr()?))?;
            let stop = Arc::new(AtomicBool::new(false));
            let flag = stop.clone();
            let worker = thread::spawn(move || {
                while !flag.load(Ordering::Acquire) {
                    let Ok((mut stream, _)) = listener.accept() else {
                        thread::sleep(Duration::from_millis(5));
                        continue;
                    };
                    let _ = stream.set_nonblocking(false);
                    let _ = stream.set_read_timeout(Some(Duration::from_secs(1)));
                    let _ = stream.set_write_timeout(Some(Duration::from_secs(1)));
                    let mut line = String::new();
                    if BufReader::new(&stream).read_line(&mut line).is_err() {
                        continue;
                    }
                    let (status, kind, body) = match line.split_whitespace().nth(1) {
                        Some("/") => ("200 OK", "text/html", HTML),
                        Some("/script.js") => ("200 OK", "text/javascript", SCRIPT),
                        _ => ("404 Not Found", "text/plain", ""),
                    };
                    let _ = write!(
                        stream,
                        "HTTP/1.1 {status}\r\nContent-Type: {kind}\r\nContent-Security-Policy: default-src 'none'; script-src 'self'\r\nCache-Control: no-store\r\nConnection: close\r\nContent-Length: {}\r\n\r\n{body}",
                        body.len()
                    );
                }
            });
            Ok(Self {
                url,
                stop,
                worker: Some(worker),
            })
        }
    }
    impl Drop for Server {
        fn drop(&mut self) {
            self.stop.store(true, Ordering::Release);
            if let Some(w) = self.worker.take() {
                let _ = w.join();
            }
        }
    }

    struct Debugger<S: Session> {
        session: S,
        source: String,
        pulse: u64,
    }
    impl<S: Session> Debugger<S> {
        fn pump(&mut self) -> Result<Vec<Value>> {
            for event in self.session.poll() {
                if let Event::View {
                    event: ViewEvent::TitleChanged(Some(title)),
                    ..
                } = event
                {
                    if let Some(n) = title
                        .strip_prefix("pulse-")
                        .and_then(|s| s.parse::<u64>().ok())
                    {
                        self.pulse = n;
                    }
                }
            }
            let mut events = Vec::new();
            for _ in 0..8 {
                match self.session.debugger_poll()? {
                    Some(packet) => events.push(packet),
                    None => break,
                }
            }
            Ok(events)
        }
        fn wait(
            &mut self,
            label: &str,
            mut predicate: impl FnMut(&Self, &[Value]) -> bool,
        ) -> Result<()> {
            let end = Instant::now() + Duration::from_secs(15);
            while Instant::now() < end {
                let packets = self.pump()?;
                if predicate(self, &packets) {
                    return Ok(());
                }
                thread::sleep(Duration::from_millis(10));
            }
            Err(format!("debug fixture timed out: {label}").into())
        }
        fn action(&mut self, action: DebugAction) -> Result<()> {
            self.session.debugger_action(action)?;
            Ok(())
        }
        fn breakpoint(&mut self, remove: bool) -> Result<()> {
            self.session
                .debugger_breakpoint(&self.source, 3, 0, remove)?;
            Ok(())
        }
        fn settle(&mut self) -> Result<()> {
            self.wait("actor final reply", |d, _| {
                !d.session.debugger_pending().unwrap_or(true)
            })
        }
        fn acceptance(&mut self) -> Result<()> {
            self.wait("running fixture", |d, _| d.pulse >= 2)?;
            self.action(DebugAction::Discover)?;
            self.wait("real actor discovery", |_, p| {
                p.iter().any(|v| v.get("breakpointList").is_some())
            })?;
            self.settle()?;
            self.action(DebugAction::Attach)?;
            self.settle()?;
            self.action(DebugAction::Sources)?;
            self.wait("real source enumeration", |d, p| {
                p.iter().any(|v| {
                    v["sources"].as_array().is_some_and(|a| {
                        a.iter()
                            .any(|s| s["url"].as_str() == Some(d.source.as_str()))
                    })
                })
            })?;
            self.settle()?;
            self.breakpoint(false)?;
            self.wait("breakpoint pause event", |_, p| {
                p.iter().any(|v| {
                    v["type"] == "paused"
                        && v["why"]["type"] == "breakpoint"
                        && v["frame"].is_object()
                })
            })?;
            // Drain queued title messages before checking the actual JS heartbeat.
            for _ in 0..10 {
                self.pump()?;
                thread::sleep(Duration::from_millis(10));
            }
            let paused = self.pulse;
            for _ in 0..20 {
                self.pump()?;
                thread::sleep(Duration::from_millis(20));
            }
            if self.pulse != paused {
                return Err("heartbeat continued through breakpoint".into());
            }
            self.settle()?;
            self.action(DebugAction::StepOver)?;
            self.wait("step pause event", |_, p| {
                p.iter().any(|v| {
                    v["type"] == "paused"
                        && matches!(v["why"]["type"].as_str(), Some("resumeLimit" | "step"))
                        && v["frame"].is_object()
                })
            })?;
            self.settle()?;
            self.breakpoint(true)?;
            self.wait("breakpoint removal reply", |_, p| {
                p.iter().any(|v| {
                    v["from"]
                        .as_str()
                        .is_some_and(|s| s.contains("BreakpointList"))
                        && v.get("type").is_none()
                })
            })?;
            self.settle()?;
            self.action(DebugAction::Resume)?;
            self.wait("resumed heartbeat", |d, _| d.pulse > paused + 1)?;
            self.settle()?;
            self.action(DebugAction::Pause)?;
            self.wait("interrupt pause event", |_, p| {
                p.iter().any(|v| {
                    v["type"] == "paused"
                        && v["why"]["type"] != "attached"
                        && v["frame"].is_object()
                })
            })?;
            for _ in 0..10 {
                self.pump()?;
                thread::sleep(Duration::from_millis(10));
            }
            let paused = self.pulse;
            for _ in 0..20 {
                self.pump()?;
                thread::sleep(Duration::from_millis(20));
            }
            if self.pulse != paused {
                return Err("heartbeat continued through interrupt".into());
            }
            self.settle()?;
            self.action(DebugAction::Resume)?;
            self.wait("second resumed heartbeat", |d, _| d.pulse > paused + 1)?;
            self.settle()?;
            println!("URN_LOCAL_DEBUGGER_ACTUAL_PAUSE_STEP_RESUME=PASS");
            Ok(())
        }
    }
    fn wide(s: &str) -> Vec<u16> {
        s.encode_utf16().chain([0]).collect()
    }
    unsafe extern "system" fn procedure(hwnd: HWND, msg: u32, w: WPARAM, l: LPARAM) -> LRESULT {
        match msg {
            WM_COMMAND => {
                if (w >> 16) == 0 {
                    COMMAND.store((w & 0xffff) as u32, Ordering::Release);
                }
                0
            }
            WM_DESTROY => {
                unsafe {
                    PostQuitMessage(0);
                }
                0
            }
            _ => unsafe { DefWindowProcW(hwnd, msg, w, l) },
        }
    }
    fn child(
        parent: HWND,
        class: &str,
        label: &str,
        id: usize,
        x: i32,
        y: i32,
        w: i32,
        h: i32,
    ) -> Result<HWND> {
        let hwnd = unsafe {
            CreateWindowExW(
                0,
                wide(class).as_ptr(),
                wide(label).as_ptr(),
                WS_CHILD | WS_VISIBLE | if class == "BUTTON" { WS_TABSTOP } else { 0 },
                x,
                y,
                w,
                h,
                parent,
                id as _,
                GetModuleHandleW(null_mut()),
                null_mut(),
            )
        };
        if hwnd.is_null() {
            return Err(std::io::Error::last_os_error().into());
        }
        Ok(hwnd)
    }
    fn native<S: Session>(debugger: &mut Debugger<S>) -> Result<()> {
        let class = wide("URNLocalDebuggerFixture");
        let instance = unsafe { GetModuleHandleW(null_mut()) };
        let mut wc: WNDCLASSW = unsafe { std::mem::zeroed() };
        wc.hInstance = instance;
        wc.lpszClassName = class.as_ptr();
        wc.lpfnWndProc = Some(procedure);
        wc.hCursor = unsafe { LoadCursorW(null_mut(), IDC_ARROW) };
        if unsafe { RegisterClassW(&wc) } == 0 {
            return Err(std::io::Error::last_os_error().into());
        }
        let hwnd = unsafe {
            CreateWindowExW(
                0,
                class.as_ptr(),
                wide("URN — local debugger fixture").as_ptr(),
                WS_OVERLAPPEDWINDOW | WS_VISIBLE,
                CW_USEDEFAULT,
                CW_USEDEFAULT,
                640,
                280,
                null_mut(),
                null_mut(),
                instance,
                null_mut(),
            )
        };
        if hwnd.is_null() {
            return Err(std::io::Error::last_os_error().into());
        }
        let buttons = [
            "Discover",
            "Attach",
            "Sources",
            "Set breakpoint",
            "Remove breakpoint",
            "Pause",
            "Resume",
            "Step in",
            "Step over",
            "Step out",
            "Revoke",
        ];
        for (i, label) in buttons.iter().enumerate() {
            child(
                hwnd,
                "BUTTON",
                label,
                i + 1,
                10 + (i % 4) as i32 * 148,
                10 + (i / 4) as i32 * 36,
                140,
                30,
            )?;
        }
        let status = child(
            hwnd,
            "STATIC",
            "Synthetic fixture only. Discover first.",
            100,
            10,
            130,
            600,
            26,
        )?;
        let heartbeat = child(hwnd, "STATIC", "Heartbeat: 0", 101, 10, 162, 600, 26)?;
        let mut revoked = false;
        let mut message: MSG = unsafe { std::mem::zeroed() };
        'ui: loop {
            while unsafe { PeekMessageW(&mut message, null_mut(), 0, 0, PM_REMOVE) } != 0 {
                if message.message == WM_QUIT {
                    break 'ui;
                }
                unsafe {
                    TranslateMessage(&message);
                    DispatchMessageW(&message);
                }
            }
            let command = COMMAND.swap(0, Ordering::AcqRel);
            if command == 11 {
                debugger.session.debugger_revoke();
                revoked = true;
                unsafe {
                    SetWindowTextW(status, wide("Session revoked. Close fixture.").as_ptr());
                }
            }
            if !revoked {
                let result = match command {
                    1 => debugger.action(DebugAction::Discover),
                    2 => debugger.action(DebugAction::Attach),
                    3 => debugger.action(DebugAction::Sources),
                    4 => debugger.breakpoint(false),
                    5 => debugger.breakpoint(true),
                    6 => debugger.action(DebugAction::Pause),
                    7 => debugger.action(DebugAction::Resume),
                    8 => debugger.action(DebugAction::StepIn),
                    9 => debugger.action(DebugAction::StepOver),
                    10 => debugger.action(DebugAction::StepOut),
                    _ => Ok(()),
                };
                if command != 0 {
                    unsafe {
                        SetWindowTextW(
                            status,
                            wide(if result.is_ok() {
                                "Command sent; awaiting actor event"
                            } else {
                                "Command rejected or outstanding"
                            })
                            .as_ptr(),
                        );
                    }
                }
                match debugger.pump() {
                    Ok(packets) => {
                        for p in packets {
                            let label = if p["type"] == "paused"
                                && p["why"]["type"] != "attached"
                                && p["frame"].is_object()
                            {
                                "Actual paused event"
                            } else if p["type"] == "resumed" {
                                "Resume acknowledged; check heartbeat"
                            } else if p.get("breakpointList").is_some() {
                                "Actors discovered"
                            } else if p.get("sources").is_some() {
                                "Sources received"
                            } else {
                                continue;
                            };
                            unsafe {
                                SetWindowTextW(status, wide(label).as_ptr());
                            }
                        }
                    }
                    Err(_) => {
                        debugger.session.debugger_revoke();
                        revoked = true;
                        unsafe {
                            SetWindowTextW(
                                status,
                                wide("Actor session failed or revoked. Close fixture.").as_ptr(),
                            );
                        }
                    }
                }
                unsafe {
                    SetWindowTextW(
                        heartbeat,
                        wide(&format!("Heartbeat: {}", debugger.pulse)).as_ptr(),
                    );
                }
            }
            thread::sleep(Duration::from_millis(10));
        }
        Ok(())
    }
    pub fn run() -> Result<()> {
        let args: Vec<_> = std::env::args().skip(1).collect();
        let test = args.len() == 1 && args[0] == "--self-test";
        if !args.is_empty() && !test {
            return Err("Only --self-test is supported; no external URL".into());
        }
        if !test
            && unsafe {
                MessageBoxW(null_mut(),wide("Start an isolated synthetic local debugger fixture? No real profile or website will be loaded.").as_ptr(),wide("URN local debugger").as_ptr(),MB_YESNO|MB_ICONWARNING)
            } != IDYES
        {
            return Ok(());
        }
        let server = Server::new()?;
        let viewport = Viewport::new(320, 240, 1.0)?;
        let config = EngineConfig {
            local_debugger_confirmed: true,
            ..Default::default()
        };
        let mut session = start_offscreen(config, viewport)?;
        let id = session.create_view(viewport)?;
        session.show(Some(id))?;
        session.navigate(id, &server.url)?;
        let mut debugger = Debugger {
            session,
            source: server.url.join("script.js")?.to_string(),
            pulse: 0,
        };
        let result = if test {
            debugger.acceptance()
        } else {
            native(&mut debugger)
        };
        debugger.session.debugger_revoke();
        result
    }
}
#[cfg(windows)]
fn main() -> std::process::ExitCode {
    match fixture::run() {
        Ok(()) => std::process::ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("Local debugger fixture failed: {e}");
            std::process::ExitCode::FAILURE
        }
    }
}
#[cfg(not(windows))]
fn main() {
    eprintln!("Windows fixture only");
    std::process::exit(1);
}
