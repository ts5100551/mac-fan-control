//! Root daemon: the only process that writes to the SMC.
//!
//! Control lasts as long as the controlling client's connection. Everything that ends
//! it (exit, crash, hang, sleep, conflict, error) hands the fans back to the system.

use std::ffi::{CString, c_char, c_void};
use std::io::BufReader;
use std::os::fd::AsRawFd;
use std::os::unix::net::{UnixListener, UnixStream};
use std::sync::atomic::{AtomicU32, AtomicUsize, Ordering};
use std::sync::{Mutex, MutexGuard, OnceLock};
use std::time::{Duration, Instant};
use std::{fs, io, process, ptr, thread};

use crate::config::Mode;
use crate::control::{Controller, Target};
use crate::ipc::{Reply, Request, SOCKET, Status, VERSION, receive, send};
use crate::smc::{self, Smc};

const OTHER_APP: &str = "Macs Fan Control";
const HEARTBEAT_TIMEOUT: Duration = Duration::from_secs(10);
const MAX_CLIENTS: usize = 8;
/// Consecutive read-backs that disagree with our writes before we yield.
const MAX_MISMATCHES: u32 = 3;
const RPM_TOLERANCE: f32 = 50.0;

struct Lease {
    client: usize,
    /// `None` after a conflict or write failure, until the client asks again.
    controller: Option<Controller>,
}

struct State {
    smc: Smc,
    lease: Option<Lease>,
    /// Last target written per fan. `Some` while the fans may be in manual mode.
    engaged: Option<Vec<f32>>,
    mismatches: u32,
    sleeping: bool,
    message: Option<String>,
}

static STATE: OnceLock<Mutex<State>> = OnceLock::new();

fn state() -> MutexGuard<'static, State> {
    let state = STATE.get().expect("state is set before any thread starts");
    state.lock().expect("a panic aborts the process")
}

impl State {
    fn tick(&mut self) {
        if self.sleeping {
            return;
        }
        let result = match self.decide() {
            Ok(target) => self.apply(target),
            // Temporary: keep the controller and try again on the next tick.
            Err(reason) => {
                self.report(Some(reason));
                self.release();
                return;
            }
        };
        if let Err(reason) = result {
            if let Some(lease) = &mut self.lease {
                lease.controller = None;
            }
            self.report(Some(reason));
            self.release();
        }
    }

    fn decide(&mut self) -> Result<Target, String> {
        let Some(controller) = self.lease.as_mut().and_then(|l| l.controller.as_mut()) else {
            return Ok(Target::Auto);
        };
        if process_running(OTHER_APP) {
            return Err(format!("{OTHER_APP} 正在執行，已停止控制"));
        }
        let target = controller.step(&self.smc.temps(), Instant::now())?;
        self.report(None);
        Ok(target)
    }

    fn apply(&mut self, target: Target) -> Result<(), String> {
        let Target::Percent(percent) = target else {
            self.release();
            return Ok(());
        };
        let fans = self.smc.fans()?;
        if fans.is_empty() || fans.iter().any(|f| f.min <= 0.0 || f.max <= f.min) {
            return Err("風扇的轉速範圍不合理，拒絕控制".into());
        }
        match &self.engaged {
            None if fans.iter().any(|f| f.manual) => {
                return Err("其他程式正在控制風扇，請先關閉它的風扇控制".into());
            }
            Some(last)
                if fans
                    .iter()
                    .zip(last)
                    .any(|(f, rpm)| !f.manual || (f.target - rpm).abs() > RPM_TOLERANCE) =>
            {
                self.mismatches += 1;
                if self.mismatches >= MAX_MISMATCHES {
                    return Err("風扇設定被其他程式改寫，已停止控制".into());
                }
            }
            _ => self.mismatches = 0,
        }

        let targets: Vec<f32> = fans.iter().map(|f| f.rpm(percent)).collect();
        // Recorded before writing, so a partial failure is still undone.
        self.engaged = Some(targets.clone());
        for (n, (fan, rpm)) in fans.iter().zip(targets).enumerate() {
            if !fan.manual {
                self.smc.set_manual(n, true)?;
            }
            if !fan.manual || (fan.target - rpm).abs() >= 1.0 {
                self.smc.set_target(n, rpm)?;
            }
        }
        Ok(())
    }

    /// Hand the fans back. On failure `engaged` stays set, so the next tick retries.
    fn release(&mut self) {
        if self.engaged.is_none() {
            return;
        }
        match self.smc.restore_auto() {
            Ok(()) => {
                self.engaged = None;
                self.mismatches = 0;
                eprintln!("fans returned to automatic control");
            }
            Err(e) => self.report(Some(format!("無法恢復自動控制，將重試：{e}"))),
        }
    }

    fn report(&mut self, message: Option<String>) {
        if self.message != message {
            if let Some(text) = &message {
                eprintln!("{text}");
            }
            self.message = message;
        }
    }

    fn handle(&mut self, client: usize, request: Request) -> Reply {
        match request {
            Request::Status => {}
            Request::Control { mode } => self.control(client, mode)?,
        }
        let controller = self.lease.as_ref().and_then(|l| l.controller.as_ref());
        Ok(Status {
            version: VERSION.into(),
            engaged: self.engaged.is_some(),
            overheated: controller.is_some_and(|c| c.overheated),
            message: self.message.clone(),
        })
    }

    fn control(&mut self, client: usize, mode: Option<Mode>) -> Result<(), String> {
        if self.lease.as_ref().is_some_and(|l| l.client != client) {
            return Err("另一個用戶端正在控制風扇".into());
        }
        let Some(mode) = mode else {
            self.drop_client(client);
            return Ok(());
        };
        mode.validate()?;
        eprintln!("client {client} set {mode:?}");
        self.report(None);
        match self.lease.as_mut().and_then(|l| l.controller.as_mut()) {
            // Switching profiles must not reset the overheat protection.
            Some(controller) => controller.set_mode(mode),
            None => {
                self.lease = Some(Lease {
                    client,
                    controller: Some(Controller::new(mode)),
                });
            }
        }
        self.tick();
        Ok(())
    }

    fn drop_client(&mut self, client: usize) {
        if self.lease.as_ref().is_some_and(|l| l.client == client) {
            self.lease = None;
            self.report(None);
            self.release();
        }
    }
}

pub fn process_running(name: &str) -> bool {
    unsafe {
        let count = libc::proc_listallpids(ptr::null_mut(), 0);
        let mut pids = vec![0i32; count.max(0) as usize + 64];
        let bytes = (pids.len() * size_of::<i32>()) as i32;
        let count = libc::proc_listallpids(pids.as_mut_ptr().cast(), bytes);
        pids.truncate(count.max(0) as usize);
        pids.iter().any(|&pid| {
            let mut buffer = [0u8; 64];
            let size = libc::proc_name(pid, buffer.as_mut_ptr().cast(), buffer.len() as u32);
            size > 0 && &buffer[..size as usize] == name.as_bytes()
        })
    }
}

fn serve(client: usize, stream: UnixStream) -> Result<(), String> {
    // Doubles as the heartbeat: a client that stays silent loses its connection.
    stream
        .set_read_timeout(Some(HEARTBEAT_TIMEOUT))
        .and_then(|()| stream.set_write_timeout(Some(Duration::from_secs(2))))
        .map_err(|e| e.to_string())?;
    let mut reader = BufReader::new(stream);
    while let Some(request) = receive(&mut reader)? {
        let reply = state().handle(client, request);
        send(reader.get_mut(), &reply)?;
    }
    Ok(())
}

fn peer_uid(stream: &UnixStream) -> io::Result<u32> {
    let (mut uid, mut gid) = (0, 0);
    match unsafe { libc::getpeereid(stream.as_raw_fd(), &mut uid, &mut gid) } {
        0 => Ok(uid),
        _ => Err(io::Error::last_os_error()),
    }
}

fn listen(uid: u32) -> io::Result<UnixListener> {
    match fs::remove_file(SOCKET) {
        Err(e) if e.kind() != io::ErrorKind::NotFound => return Err(e),
        _ => {}
    }
    // Created inaccessible to others, then handed to the one permitted user.
    unsafe { libc::umask(0o177) };
    let listener = UnixListener::bind(SOCKET)?;
    let path = CString::new(SOCKET).expect("no NUL in path");
    if unsafe { libc::chown(path.as_ptr(), uid, u32::MAX) } != 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(listener)
}

fn accept_loop(listener: UnixListener, uid: u32) {
    static CLIENTS: AtomicUsize = AtomicUsize::new(0);
    for (id, stream) in listener.incoming().enumerate() {
        let Ok(stream) = stream else {
            thread::sleep(Duration::from_millis(100));
            continue;
        };
        if !matches!(peer_uid(&stream), Ok(peer) if peer == uid || peer == 0) {
            continue;
        }
        if CLIENTS.fetch_add(1, Ordering::SeqCst) >= MAX_CLIENTS {
            CLIENTS.fetch_sub(1, Ordering::SeqCst);
            continue;
        }
        thread::spawn(move || {
            if let Err(e) = serve(id, stream) {
                eprintln!("client {id}: {e}");
            }
            state().drop_client(id);
            CLIENTS.fetch_sub(1, Ordering::SeqCst);
        });
    }
}

fn restore_on_signal(signals: libc::sigset_t) -> ! {
    let mut signal = 0;
    unsafe { libc::sigwait(&signals, &mut signal) };
    // Holding the lock until exit keeps every other thread from writing again.
    let state = state();
    let code = match state.smc.restore_auto() {
        Ok(()) => 0,
        Err(e) => {
            eprintln!("could not restore automatic control on exit: {e}");
            1
        }
    };
    let _ = fs::remove_file(SOCKET);
    process::exit(code)
}

// IOMessage.h
const CAN_SYSTEM_SLEEP: u32 = 0xe000_0270;
const SYSTEM_WILL_SLEEP: u32 = 0xe000_0280;
const SYSTEM_HAS_POWERED_ON: u32 = 0xe000_0300;

type PowerCallback = extern "C" fn(*mut c_void, u32, u32, *mut c_void);

#[link(name = "IOKit", kind = "framework")]
unsafe extern "C" {
    fn IORegisterForSystemPower(
        context: *mut c_void,
        port: *mut *mut c_void,
        callback: PowerCallback,
        notifier: *mut u32,
    ) -> u32;
    fn IONotificationPortGetRunLoopSource(port: *mut c_void) -> *mut c_void;
    fn IOAllowPowerChange(root: u32, id: isize) -> i32;
}

#[link(name = "CoreFoundation", kind = "framework")]
unsafe extern "C" {
    static kCFRunLoopDefaultMode: *const c_char;
    fn CFRunLoopGetCurrent() -> *mut c_void;
    fn CFRunLoopAddSource(run_loop: *mut c_void, source: *mut c_void, mode: *const c_char);
    fn CFRunLoopRun();
}

static POWER_ROOT: AtomicU32 = AtomicU32::new(0);

extern "C" fn power_changed(_: *mut c_void, _: u32, message: u32, argument: *mut c_void) {
    match message {
        SYSTEM_WILL_SLEEP => {
            let mut state = state();
            state.release();
            state.sleeping = true;
            eprintln!("system is going to sleep");
        }
        SYSTEM_HAS_POWERED_ON => {
            state().sleeping = false;
            eprintln!("system woke up");
        }
        _ => {}
    }
    if matches!(message, CAN_SYSTEM_SLEEP | SYSTEM_WILL_SLEEP) {
        unsafe { IOAllowPowerChange(POWER_ROOT.load(Ordering::SeqCst), argument as isize) };
    }
}

fn watch_power() {
    unsafe {
        let (mut port, mut notifier) = (ptr::null_mut(), 0);
        let root =
            IORegisterForSystemPower(ptr::null_mut(), &mut port, power_changed, &mut notifier);
        if root == 0 {
            // Without sleep notifications the fans could stay forced while asleep.
            eprintln!("cannot register for sleep notifications");
            let _ = state().smc.restore_auto();
            process::exit(1);
        }
        POWER_ROOT.store(root, Ordering::SeqCst);
        CFRunLoopAddSource(
            CFRunLoopGetCurrent(),
            IONotificationPortGetRunLoopSource(port),
            kCFRunLoopDefaultMode,
        );
        CFRunLoopRun();
    }
}

pub fn run(uid: u32) -> Result<(), String> {
    if smc::model() != smc::SUPPORTED_MODEL {
        return Err(format!("只支援 {}", smc::SUPPORTED_MODEL));
    }
    // Blocked before any thread starts, so only the waiting thread receives them.
    let signals = unsafe {
        let mut set = std::mem::zeroed();
        libc::sigemptyset(&mut set);
        for signal in [libc::SIGTERM, libc::SIGINT, libc::SIGHUP] {
            libc::sigaddset(&mut set, signal);
        }
        libc::pthread_sigmask(libc::SIG_BLOCK, &set, ptr::null_mut());
        set
    };

    let smc = Smc::open()?;
    // A previous instance may have been killed while in control.
    if !process_running(OTHER_APP) {
        smc.restore_auto()?;
    }
    let initial = State {
        smc,
        lease: None,
        engaged: None,
        mismatches: 0,
        sleeping: false,
        message: None,
    };
    assert!(STATE.set(Mutex::new(initial)).is_ok());

    let listener = listen(uid).map_err(|e| format!("無法建立 {SOCKET}：{e}"))?;
    thread::spawn(move || restore_on_signal(signals));
    thread::spawn(watch_power);
    thread::spawn(move || accept_loop(listener, uid));
    eprintln!("mac-fan-control {VERSION} ready for uid {uid}");
    loop {
        state().tick();
        thread::sleep(Duration::from_secs(1));
    }
}
