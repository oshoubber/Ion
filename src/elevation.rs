//! On explicit approval, run only the short-lived trial guard with Windows
//! administrator rights. No settings files, registry entries or service for IPC.
use crate::gpu::Fallible;
use std::{
    fs::{File, OpenOptions},
    os::windows::{
        fs::OpenOptionsExt,
        io::{AsRawHandle, FromRawHandle, OwnedHandle},
    },
    ptr::{null, null_mut},
    time::{Duration, Instant},
};
use windows::{
    Win32::UI::{Shell::*, WindowsAndMessaging::SW_HIDE},
    core::{HSTRING, w},
};
use windows_sys::Win32::{
    Foundation::*,
    Storage::FileSystem::*,
    System::{Pipes::*, Threading::*},
};

pub fn needed() -> bool {
    !cfg!(feature = "rehearsal") && !unsafe { IsUserAnAdmin() }.as_bool()
}

fn name(token: &str, channel: &str) -> String {
    format!(r"\\.\pipe\Ion.Trial.{token}.{channel}")
}

fn server(name: &str) -> Fallible<File> {
    let name = HSTRING::from(name);
    // Only local connections. Refuse an existing name even before checking
    // the OS-reported peer process. Independent handles keep heartbeats
    // flowing while the reader waits for a reply.
    let h = unsafe {
        CreateNamedPipeW(
            name.as_ptr(),
            PIPE_ACCESS_DUPLEX | FILE_FLAG_FIRST_PIPE_INSTANCE,
            PIPE_REJECT_REMOTE_CLIENTS | PIPE_NOWAIT,
            1,
            65536,
            65536,
            0,
            null(),
        )
    };
    if h == INVALID_HANDLE_VALUE {
        return Err(std::io::Error::last_os_error().to_string());
    }
    Ok(unsafe { File::from_raw_handle(h) })
}

// No pipe is trusted yet, so report startup failures through the child
// process handle. Use Ion-specific codes to distinguish Windows exit codes.
const NO_ADMIN: i32 = 0x494f_0001;
const INVALID_REQUEST: i32 = 0x494f_0002;
const UNVERIFIED_EDITOR: i32 = 0x494f_0003;
const OPEN_CHANNEL: i32 = 0x494f_0004;
const UNVERIFIED_CHANNEL: i32 = 0x494f_0005;

fn startup_error(code: u32) -> String {
    match code as i32 {
        NO_ADMIN => "Windows did not grant the trial guard administrator rights.",
        INVALID_REQUEST => "The trial guard received an invalid launch request.",
        UNVERIFIED_EDITOR => "The trial guard could not verify the Ion executable.",
        OPEN_CHANNEL => "The trial guard could not open Ion’s local connection.",
        UNVERIFIED_CHANNEL => "The trial guard could not verify Ion’s local connection.",
        _ => return format!("The trial guard stopped before connecting (0x{code:08X})."),
    }
    .into()
}

fn connect(pipe: &File, process: &impl AsRawHandle) -> Fallible<()> {
    // SAFETY: the caller keeps the process handle alive throughout the handshake.
    let handle = process.as_raw_handle();
    let child = unsafe { GetProcessId(handle) };
    if child == 0 {
        return Err("Trial guard unavailable".into());
    }
    let h = pipe.as_raw_handle();
    let until = Instant::now() + Duration::from_secs(8);
    loop {
        let mut pid = 0;
        unsafe {
            ConnectNamedPipe(h, null_mut());
            if GetNamedPipeClientProcessId(h, &mut pid) != 0 && pid != 0 {
                if pid != child {
                    return Err("Unexpected trial guard".into());
                }
                if SetNamedPipeHandleState(h, &PIPE_WAIT, null(), null()) == 0 {
                    return Err(std::io::Error::last_os_error().to_string());
                }
                return Ok(());
            }
        }
        if Instant::now() > until {
            return Err("Timed out connecting to the trial guard".into());
        }
        // A rejected connection can leave the other end waiting on a pipe
        // that will never open. Wait only on the process we actually started.
        match unsafe { WaitForSingleObject(handle, 20) } {
            WAIT_TIMEOUT => (),
            WAIT_OBJECT_0 => {
                let mut code = 0;
                if unsafe { GetExitCodeProcess(handle, &mut code) } != 0 {
                    return Err(startup_error(code));
                }
                return Err("The trial guard stopped before connecting.".into());
            }
            _ => return Err("Could not check the trial guard process.".into()),
        }
    }
}

pub fn launch() -> Fallible<(File, File)> {
    use ring::rand::{SecureRandom, SystemRandom};
    let mut nonce = [0; 16];
    SystemRandom::new()
        .fill(&mut nonce)
        .map_err(|_| "Cannot create trial identifier")?;
    let token: String = nonce.iter().map(|v| format!("{v:02x}")).collect();
    let send = server(&name(&token, "in"))?;
    let recv = server(&name(&token, "out"))?;
    let path = std::env::current_exe().map_err(|e| e.to_string())?;
    let file = HSTRING::from(path.as_os_str());
    let params = HSTRING::from(format!("--trial-guard {} {token}", std::process::id()));
    let mut info = SHELLEXECUTEINFOW {
        cbSize: std::mem::size_of::<SHELLEXECUTEINFOW>() as u32,
        fMask: SEE_MASK_NOCLOSEPROCESS | SEE_MASK_NOASYNC,
        lpVerb: w!("runas"),
        lpFile: windows::core::PCWSTR(file.as_ptr()),
        lpParameters: windows::core::PCWSTR(params.as_ptr()),
        nShow: SW_HIDE.0,
        ..Default::default()
    };
    // The dialog is presented by Windows. Cancel never submits a draft.
    use windows::Win32::System::Com::*;
    let com = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE) };
    let launched = unsafe { ShellExecuteExW(&mut info) };
    if com.is_ok() {
        unsafe { CoUninitialize() };
    }
    launched.map_err(|e| {
        if e.code().0 as u32 == 0x800704C7 {
            "Permission declined. GPU settings unchanged.".to_string()
        } else {
            format!("Could not open the trial guard. {e}")
        }
    })?;
    if info.hProcess.is_invalid() {
        return Err("Missing trial process".into());
    }
    let process = unsafe { OwnedHandle::from_raw_handle(info.hProcess.0) };
    connect(&send, &process)?;
    connect(&recv, &process)?;
    Ok((send, recv))
}

fn client(token: &str, parent: u32) -> Result<(File, File), i32> {
    use std::os::windows::ffi::OsStringExt;
    if token.len() != 32 || !token.bytes().all(|v| v.is_ascii_hexdigit()) || parent == 0 {
        return Err(INVALID_REQUEST);
    }
    let handle = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, parent) };
    if handle.is_null() {
        return Err(UNVERIFIED_EDITOR);
    }
    let process = unsafe { OwnedHandle::from_raw_handle(handle) };
    let mut buf = vec![0u16; 32768];
    let mut len = buf.len() as u32;
    if unsafe { QueryFullProcessImageNameW(process.as_raw_handle(), 0, buf.as_mut_ptr(), &mut len) }
        == 0
    {
        return Err(UNVERIFIED_EDITOR);
    }
    let path = std::path::PathBuf::from(std::ffi::OsString::from_wide(&buf[..len as usize]));
    if std::env::current_exe().map_err(|_| UNVERIFIED_EDITOR)? != path {
        return Err(UNVERIFIED_EDITOR);
    }
    let open = |channel: &str, read: bool| -> Result<File, i32> {
        let file = OpenOptions::new()
            .read(read)
            .write(!read)
            .security_qos_flags(SECURITY_IDENTIFICATION | SECURITY_SQOS_PRESENT)
            .open(name(token, channel))
            .map_err(|_| OPEN_CHANNEL)?;
        let mut owner = 0;
        if unsafe { GetNamedPipeServerProcessId(file.as_raw_handle(), &mut owner) } == 0
            || owner != parent
        {
            return Err(UNVERIFIED_CHANNEL);
        }
        Ok(file)
    };
    Ok((open("in", true)?, open("out", false)?))
}

pub fn serve() {
    if needed() || cfg!(feature = "rehearsal") {
        std::process::exit(NO_ADMIN);
    }
    let mut args = std::env::args().skip(2);
    let Some(pid) = args.next().and_then(|a| a.parse().ok()) else {
        std::process::exit(INVALID_REQUEST);
    };
    let Some(token) = args.next() else {
        std::process::exit(INVALID_REQUEST);
    };
    let (input, output) = client(&token, pid).unwrap_or_else(|code| std::process::exit(code));
    crate::guard::serve(false, true, input, output);
}

#[cfg(test)]
#[test]
fn duplex_trial_channels() {
    use std::io::{Read, Write};
    let pid = std::process::id();
    let token = format!("{pid:032x}");
    let mut send = server(&name(&token, "in")).unwrap();
    let mut recv = server(&name(&token, "out")).unwrap();
    let (mut input, mut output) = client(&token, pid).unwrap();
    let handle = unsafe {
        OpenProcess(
            PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_SYNCHRONIZE,
            0,
            pid,
        )
    };
    assert!(!handle.is_null());
    let me = unsafe { OwnedHandle::from_raw_handle(handle) };
    connect(&send, &me).unwrap();
    connect(&recv, &me).unwrap();
    send.write_all(b"beat\n").unwrap();
    let mut msg = [0; 5];
    input.read_exact(&mut msg).unwrap();
    assert_eq!(&msg, b"beat\n");
    output.write_all(b"kept\n").unwrap();
    recv.read_exact(&mut msg).unwrap();
    assert_eq!(&msg, b"kept\n");
    assert!(client("../invalid", pid).is_err());
}

#[cfg(test)]
#[test]
fn early_guard_exit_reports_the_rejected_handshake() {
    const CHILD: &str = "ION_TEST_REJECTED_HANDSHAKE";
    if std::env::var_os(CHILD).is_some() {
        let code = client("invalid", std::process::id()).unwrap_err();
        std::process::exit(code);
    }
    let pipe = server(&name(&format!("{:032x}", std::process::id()), "rejected")).unwrap();
    let mut child = std::process::Command::new(std::env::current_exe().unwrap())
        .args([
            "--exact",
            "elevation::early_guard_exit_reports_the_rejected_handshake",
        ])
        .env(CHILD, "1")
        .spawn()
        .unwrap();
    let failure = connect(&pipe, &child).unwrap_err();
    assert_eq!(child.wait().unwrap().code(), Some(INVALID_REQUEST));
    assert_eq!(
        failure,
        "The trial guard received an invalid launch request."
    );
}

#[cfg(test)]
#[test]
fn unknown_guard_exit_preserves_the_windows_status() {
    assert!(startup_error(0xc000_0005).contains("0xC0000005"));
    assert_ne!(
        startup_error(OPEN_CHANNEL as u32),
        startup_error(UNVERIFIED_EDITOR as u32)
    );
}

#[cfg(test)]
#[test]
#[ignore = "Read-only NVIDIA rehearsal using two processes and simulated writes"]
fn trial_transport() {
    use crate::model::{Board, FAN};
    use std::io::{BufRead, BufReader, Write};
    const PARENT: &str = "ION_TEST_TRIAL_PARENT";
    let token = |id: u32| format!("{id:032x}");
    if let Ok(parent) = std::env::var(PARENT) {
        let parent = parent.parse().unwrap();
        let (input, output) = client(&token(parent), parent).unwrap();
        crate::guard::serve(true, true, input, output);
        return;
    }
    let card = crate::gpu::Card::open().unwrap();
    let b = Board::read(&card).unwrap();
    let mut draft = b.initial.clone();
    draft.mode = 1;
    draft.v[FAN] = 40.clamp(b.bounds[FAN].0, b.bounds[FAN].1);
    let encoded = crate::storage::pack(&draft).unwrap();
    let plan = b.plan(&draft).unwrap();
    let pid = std::process::id();
    let mut send = server(&name(&token(pid), "in")).unwrap();
    let recv = server(&name(&token(pid), "out")).unwrap();
    let mut child = std::process::Command::new(std::env::current_exe().unwrap())
        .args(["--exact", "elevation::trial_transport", "--ignored"])
        .env(PARENT, pid.to_string())
        .spawn()
        .unwrap();
    connect(&send, &child).unwrap();
    connect(&recv, &child).unwrap();
    let mut lines = BufReader::new(recv).lines();
    writeln!(
        send,
        "{}\n{}\n{}\nmanual",
        b.signature,
        encoded,
        crate::guard::key(&plan)
    )
    .unwrap();
    assert_eq!(lines.next().unwrap().unwrap(), "trial");
    send.write_all(b"beat\nkeep\n").unwrap();
    assert_eq!(lines.next().unwrap().unwrap(), "kept");
    send.write_all(b"stop\n").unwrap();
    assert_eq!(
        lines.next().unwrap().unwrap(),
        "end Session ended · Simulation finished"
    );
    assert!(child.wait().unwrap().success());
    assert_eq!(Board::read(&card).unwrap().signature, b.signature);
}
