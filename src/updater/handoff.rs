//! Stage beside the program, then let a verified copy of the current EXE
//! wait for the original instance to finish before swapping the image.
use super::verify::hash;
use super::{
    Phase, net,
    verify::{self, EXE, KEY},
};
use std::{
    fs::{self, File, OpenOptions},
    io::{self, BufRead, Write},
    os::windows::{
        ffi::{OsStrExt, OsStringExt},
        fs::{MetadataExt, OpenOptionsExt},
        process::CommandExt,
    },
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    ptr::null_mut,
    thread,
    time::{Duration, Instant},
};
use windows_sys::Win32::{
    Foundation::*, Storage::FileSystem::GetDiskFreeSpaceExW, System::Threading::*,
};

const NO_WINDOW: u32 = 0x08000000;
fn dir(exe: &Path) -> PathBuf {
    let mut name = exe.as_os_str().to_owned();
    name.push(".ion-update");
    PathBuf::from(name)
}
fn fresh(path: &Path) -> io::Result<File> {
    if path.try_exists()? {
        fs::remove_file(path)?;
    }
    File::create_new(path)
}
fn exclusive(folder: &Path) -> io::Result<File> {
    OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(false)
        .share_mode(0)
        .open(folder.join("lock"))
        .map_err(|_| io::Error::other("Another update is running or the folder is protected."))
}
fn local_folder(folder: &Path, exe: &Path) -> bool {
    fs::symlink_metadata(folder).is_ok_and(|m| m.is_dir() && m.file_attributes() & 0x400 == 0)
        && folder
            .canonicalize()
            .is_ok_and(|p| exe.canonicalize().is_ok_and(|e| p.parent() == e.parent()))
}
fn ours(folder: &Path) -> bool {
    fs::read_dir(folder).is_ok_and(|mut entries| {
        entries.all(|entry| {
            entry.is_ok_and(|item| {
                let name = item.file_name();
                let name = name.to_string_lossy();
                (matches!(
                    name.as_ref(),
                    "owner"
                        | "write.test"
                        | "lock"
                        | "install.exe"
                        | "new.exe"
                        | "previous.exe"
                        | "update.json"
                        | "update.json.sig"
                ) || name
                    .strip_prefix("ready-")
                    .is_some_and(|pid| pid.parse::<u32>().is_ok()))
                    && fs::symlink_metadata(item.path())
                        .is_ok_and(|m| m.is_file() && m.file_attributes() & 0x400 == 0)
            })
        })
    }) && fs::read(folder.join("owner")).is_ok_and(|b| b == b"oshoubber/Ion/1")
}
fn preflight(exe: &Path, size: u64) -> io::Result<(PathBuf, File)> {
    let folder = dir(exe);
    if !folder.try_exists()? {
        fs::create_dir(&folder)
            .map_err(|_| io::Error::other("Move Ion to a writable folder before updating."))?;
    }
    if local_folder(&folder, exe) && fs::read_dir(&folder)?.next().is_none() {
        File::create_new(folder.join("owner"))?.write_all(b"oshoubber/Ion/1")?;
    }
    let image = fs::symlink_metadata(exe)?;
    if !local_folder(&folder, exe)
        || !ours(&folder)
        || !image.is_file()
        || image.file_attributes() & 0x400 != 0
        || image.permissions().readonly()
    {
        return Err(io::Error::other(
            "Ion needs a writable installation folder.",
        ));
    }
    let lock = exclusive(&folder)?;
    let mut space = 0;
    let path: Vec<_> = folder.as_os_str().encode_wide().chain([0]).collect();
    if unsafe { GetDiskFreeSpaceExW(path.as_ptr(), &mut space, null_mut(), null_mut()) } == 0
        || space < size + 2 * exe.metadata()?.len() + 4 * 1024 * 1024
    {
        return Err(io::Error::other("Free up space in Ion’s folder and retry."));
    }
    let probe = folder.join("write.test");
    drop(fresh(&probe)?);
    fs::remove_file(probe)?;
    Ok((folder, lock))
}
fn copy(from: &Path, to: &Path) -> io::Result<()> {
    let mut dest = fresh(to)?;
    io::copy(&mut File::open(from)?, &mut dest)?;
    dest.sync_all()?;
    if hash(from)? != hash(to)? {
        return Err(io::Error::other("Update copy verification failed."));
    }
    Ok(())
}
pub struct Stage {
    child: Child,
    _lock: File,
}
impl Stage {
    pub fn commit(mut self) -> io::Result<()> {
        single_instance(&std::env::current_exe()?)?;
        if self.child.try_wait()?.is_some() {
            return Err(io::Error::other("The update helper closed early."));
        }
        writeln!(
            self.child.stdin.take().unwrap(),
            "commit {}",
            crate::storage::rehearsal()
        )
    }
}
// Check other copies of this installation without disturbing unrelated instances.
fn single_instance(exe: &Path) -> io::Result<()> {
    use windows_sys::Win32::System::Diagnostics::ToolHelp::*;
    let busy = || io::Error::other("Close other windows of this Ion installation and retry.");
    let mut entry = PROCESSENTRY32W {
        dwSize: std::mem::size_of::<PROCESSENTRY32W>() as u32,
        ..Default::default()
    };
    let mut buf = vec![0u16; 32768];
    // Snapshot and process handles are closed here. Both buffers live through the API calls.
    unsafe {
        let snapshot = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0);
        if snapshot == INVALID_HANDLE_VALUE {
            return Err(io::Error::last_os_error());
        }
        let mut more = Process32FirstW(snapshot, &mut entry);
        let mut found = false;
        while more != 0 {
            let n = entry
                .szExeFile
                .iter()
                .position(|&c| c == 0)
                .unwrap_or(entry.szExeFile.len());
            if entry.th32ProcessID != std::process::id()
                && std::ffi::OsString::from_wide(&entry.szExeFile[..n])
                    .eq_ignore_ascii_case(exe.file_name().unwrap_or_default())
            {
                let handle = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, entry.th32ProcessID);
                if !handle.is_null() {
                    let mut size = buf.len() as u32;
                    found = QueryFullProcessImageNameW(handle, 0, buf.as_mut_ptr(), &mut size) != 0
                        && std::ffi::OsString::from_wide(&buf[..size as usize])
                            .eq_ignore_ascii_case(exe.as_os_str());
                    CloseHandle(handle);
                    if found {
                        break;
                    }
                }
            }
            more = Process32NextW(snapshot, &mut entry);
        }
        CloseHandle(snapshot);
        if found {
            return Err(busy());
        }
    }
    Ok(())
}

pub fn prepare(v: &str, show: &mut dyn FnMut(Phase)) -> io::Result<Stage> {
    let exe = std::env::current_exe()?;
    single_instance(&exe)?;
    let fetch = |name: &str, limit| {
        let mut bytes = vec![];
        net::get(&format!("v{v}/{name}"), limit, &mut bytes, &mut |_| {})?;
        Ok::<_, io::Error>(bytes)
    };
    let json = fetch("update.json", 8192)?;
    let sig = fetch("update.json.sig", 64)?;
    let manifest = verify::signed(&json, &sig, v, KEY)?;
    let (folder, lock) = preflight(&exe, manifest.size)?;
    let next = folder.join("new.exe");
    let mut file = fresh(&next)?;
    let mut last = 0;
    show(Phase::Downloading(0, manifest.size));
    net::get(&format!("v{v}/{EXE}"), manifest.size, &mut file, &mut |n| {
        if n == manifest.size || n - last >= 128 * 1024 {
            show(Phase::Downloading(n, manifest.size));
            last = n;
        }
    })?;
    file.sync_all()?;
    drop(file);
    show(Phase::Verifying);
    manifest.check(&next)?;
    fresh(&folder.join("update.json"))?.write_all(&json)?;
    fresh(&folder.join("update.json.sig"))?.write_all(&sig)?;
    let helper = folder.join("install.exe");
    copy(&exe, &helper)?;
    let mut command = Command::new(helper);
    command
        .arg("--install-update")
        .arg(std::process::id().to_string())
        .arg(v);
    let mut child = command
        .creation_flags(NO_WINDOW)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()?;
    let mut signal = String::new();
    let stdout = child.stdout.take().unwrap();
    let (tx, rx) = std::sync::mpsc::channel();
    thread::spawn(move || {
        let _ = io::BufReader::new(stdout).read_line(&mut signal);
        let _ = tx.send(signal);
    });
    if rx.recv_timeout(Duration::from_secs(15)).ok().as_deref() != Some("ready\n") {
        return Err(io::Error::other(
            "The update helper could not verify the handoff.",
        ));
    }
    Ok(Stage { child, _lock: lock })
}

pub fn startup_ready() {
    if let Ok(exe) = std::env::current_exe() {
        let folder = dir(&exe);
        if !local_folder(&folder, &exe) || !ours(&folder) {
            return;
        }
        if std::env::args_os().any(|v| v == "--update-start") {
            let _ = File::create_new(folder.join(format!("ready-{}", std::process::id())));
        }
        thread::spawn(move || {
            thread::sleep(Duration::from_secs(4));
            if local_folder(&folder, &exe)
                && ours(&folder)
                && let Ok(guard) = exclusive(&folder)
            {
                for name in [
                    "install.exe",
                    "new.exe",
                    "update.json",
                    "update.json.sig",
                    "previous.exe",
                ] {
                    let _ = fs::remove_file(folder.join(name));
                }
                drop(guard);
                // Remove the staging directory only if the lock is still idle.
                if fs::remove_file(folder.join("lock")).is_ok() {
                    let _ = fs::remove_file(folder.join("owner"));
                    let _ = fs::remove_dir(&folder);
                }
            }
        });
    }
}
// Windows may hold the old image briefly while the process exits.
fn replace(next: &Path, exe: &Path) -> io::Result<()> {
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        match fs::rename(next, exe) {
            Err(e) if matches!(e.raw_os_error(), Some(5 | 32)) && Instant::now() < deadline => {
                thread::sleep(Duration::from_millis(80))
            }
            result => return result,
        }
    }
}
fn restart(exe: &Path, rollback: bool, rehearse: bool) -> io::Result<Child> {
    let mut cmd = Command::new(exe);
    cmd.current_dir(exe.parent().unwrap())
        .creation_flags(NO_WINDOW)
        .arg(if rollback {
            "--update-rollback"
        } else {
            "--update-start"
        });
    if rehearse {
        cmd.arg("--rehearse");
    }
    cmd.stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
}

pub fn helper(args: &[String]) -> io::Result<()> {
    let fail = || io::Error::other("Invalid update handoff.");
    let me = std::env::current_exe()?;
    let folder = me.parent().ok_or_else(fail)?;
    let name = folder
        .file_name()
        .and_then(|s| s.to_str())
        .and_then(|s| s.strip_suffix(".ion-update"))
        .ok_or_else(fail)?;
    if name.is_empty() || !name.to_ascii_lowercase().ends_with(".exe") {
        return Err(fail());
    }
    let exe = folder.with_file_name(name);
    if !local_folder(folder, &exe) || !ours(folder) {
        return Err(fail());
    }
    let next = folder.join("new.exe");
    let old = folder.join("previous.exe");
    let pid = args
        .get(2)
        .and_then(|v| v.parse::<u32>().ok())
        .ok_or_else(fail)?;
    let manifest = verify::signed(
        &fs::read(folder.join("update.json"))?,
        &fs::read(folder.join("update.json.sig"))?,
        args.get(3).ok_or_else(fail)?,
        KEY,
    )?;
    manifest.check(&next)?;
    if hash(&exe)? != hash(&me)? {
        return Err(fail());
    }
    copy(&exe, &old)?;
    let parent = unsafe {
        OpenProcess(
            PROCESS_SYNCHRONIZE | PROCESS_QUERY_LIMITED_INFORMATION,
            0,
            pid,
        )
    };
    if parent.is_null() {
        return Err(fail());
    }
    println!("ready");
    io::stdout().flush()?;
    let mut line = String::new();
    io::stdin().read_line(&mut line)?;
    let rehearse: bool = serde_json::from_str(line.strip_prefix("commit ").ok_or_else(fail)?)?;
    let mut code = 1;
    let clean = unsafe {
        let ok = WaitForSingleObject(parent, 60000) == WAIT_OBJECT_0
            && GetExitCodeProcess(parent, &mut code) != 0
            && code == 0;
        CloseHandle(parent);
        ok
    };
    if !clean {
        return Err(fail());
    }
    let _guard = exclusive(folder)?;
    let original = hash(&me)?;
    if !local_folder(folder, &exe)
        || !ours(folder)
        || hash(&exe)? != original
        || hash(&old)? != original
    {
        return Err(fail());
    }
    if manifest
        .check(&next)
        .and_then(|()| replace(&next, &exe))
        .is_err()
    {
        restart(&exe, true, rehearse)?;
        return Ok(());
    }
    if let Ok(mut child) = restart(&exe, false, rehearse) {
        let marker = folder.join(format!("ready-{}", child.id()));
        let start = Instant::now();
        while child.try_wait()?.is_none() {
            if marker.is_file() {
                let _ = fs::remove_file(marker);
                let _ = fs::remove_file(old);
                return Ok(());
            }
            if start.elapsed() > Duration::from_secs(45) {
                // A running instance must never be terminated or duplicated.
                return Err(io::Error::other("Still waiting for Ion. Backup retained."));
            }
            thread::sleep(Duration::from_millis(75));
        }
    }
    if hash(&old)? != original {
        return Err(fail());
    }
    replace(&old, &exe)?;
    restart(&exe, true, rehearse)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn protected_folder_and_parallel_instances_fail_before_shutdown() {
        let root = std::env::temp_dir().join(format!("ion-stage-{}", std::process::id()));
        fs::create_dir_all(&root).unwrap();
        let exe = root.join("My Ion.exe");
        fs::write(&exe, b"old").unwrap();
        let (folder, guard) = preflight(&exe, 32).unwrap();
        assert!(preflight(&exe, 32).is_err());
        drop(guard);
        fs::remove_file(folder.join("lock")).unwrap();
        fs::remove_file(folder.join("owner")).unwrap();
        fs::write(folder.join("unrelated"), b"other").unwrap();
        assert!(preflight(&exe, 32).is_err());
        fs::remove_file(folder.join("unrelated")).unwrap();
        fs::remove_dir(&folder).unwrap();
        fs::write(&folder, b"unwritable").unwrap();
        assert!(preflight(&exe, 32).is_err());
        assert_eq!(fs::read(&exe).unwrap(), b"old");
        fs::remove_file(folder).unwrap();
        fs::remove_file(exe).unwrap();
        fs::remove_dir(root).unwrap();
    }
}
