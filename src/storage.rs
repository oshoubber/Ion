use crate::{gpu::Fallible, model::*};
use std::{fs, path::PathBuf};
use windows::{
    Win32::{
        Storage::FileSystem::*,
        System::{Registry::*, SystemInformation::*},
    },
    core::*,
};
pub fn root() -> PathBuf {
    let mut dir = PathBuf::from(
        std::env::var_os("LOCALAPPDATA").unwrap_or_else(|| std::env::temp_dir().into_os_string()),
    );
    dir.push(if rehearsal() { "Ion\\Rehearsal" } else { "Ion" });
    dir
}
pub fn rehearsal() -> bool {
    cfg!(feature = "rehearsal") || std::env::args_os().any(|s| s == "--rehearse")
}
pub(crate) fn put(name: &str, s: &str) -> Fallible<()> {
    let dir = root();
    fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let dest = dir.join(name);
    let tmp = dir.join(format!("{name}.{}.tmp", std::process::id()));
    fs::write(&tmp, s).map_err(|e| e.to_string())?;
    unsafe {
        MoveFileExW(
            &HSTRING::from(tmp.as_os_str()),
            &HSTRING::from(dest.as_os_str()),
            MOVEFILE_REPLACE_EXISTING | MOVEFILE_WRITE_THROUGH,
        )
    }
    .map_err(|e| e.to_string())
}
pub(crate) fn get(name: &str) -> Option<String> {
    let p = root().join(name);
    if p.metadata().ok()?.len() > 32768 {
        return None;
    }
    fs::read_to_string(p).ok()
}
pub fn locked() -> bool {
    match fs::read(root().join("profiles.lock")) {
        Ok(contents) => contents != b"0",
        Err(e) => e.kind() != std::io::ErrorKind::NotFound,
    }
}
pub fn lock(on: bool) -> Fallible<()> {
    put("profiles.lock", if on { "1" } else { "0" })
}
pub fn step() -> i32 {
    if get("step").as_deref() == Some("15") {
        15
    } else {
        1
    }
}
pub fn set_step(value: i32) -> Fallible<()> {
    put("step", &value.to_string())
}
pub fn profiles() -> [bool; 5] {
    std::array::from_fn(|i| root().join(format!("slot{}.ion", i + 1)).is_file())
}
// Keep the driver's exact kHz offsets separate from editable text. DPAPI
// detects accidental edits and binds the capture to this Windows user.
// It is not a boundary against other programs running as the same user.
fn dpapi(input: &[u8], protect: bool) -> Fallible<Vec<u8>> {
    use std::ptr::{null, null_mut};
    use windows_sys::Win32::{Foundation::LocalFree, Security::Cryptography::*};
    if input.is_empty() || input.len() > 32768 {
        return Err("Invalid protected record".into());
    }
    let src = CRYPT_INTEGER_BLOB {
        cbData: input.len() as u32,
        pbData: input.as_ptr().cast_mut(),
    };
    let mut out = CRYPT_INTEGER_BLOB::default();
    // SAFETY: src references the live slice for this synchronous call. Windows
    // owns the output allocation until LocalFree after the copy.
    unsafe {
        let ok = if protect {
            CryptProtectData(
                &src,
                null(),
                null(),
                null(),
                null(),
                CRYPTPROTECT_UI_FORBIDDEN,
                &mut out,
            )
        } else {
            CryptUnprotectData(
                &src,
                null_mut(),
                null(),
                null(),
                null(),
                CRYPTPROTECT_UI_FORBIDDEN,
                &mut out,
            )
        };
        if ok == 0 || out.pbData.is_null() {
            return Err("Windows could not verify this local record".into());
        }
        let bytes = std::slice::from_raw_parts(out.pbData, out.cbData as usize).to_vec();
        LocalFree(out.pbData.cast());
        Ok(bytes)
    }
}
pub fn seal<T: serde::Serialize>(record: &T) -> Fallible<String> {
    let json = serde_json::to_vec(record).map_err(|e| e.to_string())?;
    Ok(dpapi(&json, true)?
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect())
}
pub fn unseal<T: serde::de::DeserializeOwned>(text: &str) -> Fallible<T> {
    if !text.is_ascii() || !text.len().is_multiple_of(2) || text.len() > 32768 {
        return Err("Invalid protected record".into());
    }
    let bytes = (0..text.len())
        .step_by(2)
        .map(|i| {
            u8::from_str_radix(&text[i..i + 2], 16).map_err(|_| "Invalid profile data".to_string())
        })
        .collect::<Fallible<Vec<_>>>()?;
    serde_json::from_slice(&dpapi(&bytes, false)?)
        .map_err(|_| "Unreadable profile reference".into())
}

pub fn pack(d: &Draft) -> Fallible<String> {
    let mut text = d.serialize();
    if let Some(capture) = &d.source {
        text.push('|');
        text.push_str(&seal(capture.as_ref())?);
    }
    if text.len() > 32000 {
        return Err("Profile too large".into());
    }
    Ok(text)
}
pub fn unpack(text: &str, b: &Board) -> Fallible<Draft> {
    let (text, source) = text
        .split_once('|')
        .map_or((text, None), |(a, c)| (a, Some(c)));
    let mut d = Draft::parse(text).ok_or("Damaged profile")?;
    if let Some(proof) = source {
        if d.stock {
            return Err("Conflicting curve references".into());
        }
        let mut c: Capture = unseal(proof)?;
        c.prepare(b)?;
        if c.raw != b.base || c.offsets != b.offsets || c.core != b.initial.v[CORE] {
            d.source = Some(std::sync::Arc::new(c));
        }
    }
    b.validate(&d)?;
    Ok(d)
}
pub fn save(i: usize, b: &Board, d: &Draft) -> Fallible<()> {
    if locked() {
        return Err("Unlock profiles before saving".into());
    }
    if i >= 5 {
        return Err("Invalid profile".into());
    }
    b.validate(d)?;
    let mut saved = d.clone();
    if !saved.stock && saved.source.is_none() {
        saved.source = Some(std::sync::Arc::new(Capture::from_board(b)));
    }
    let body = pack(&saved)?;
    let roundtrip = unpack(&body, b)?;
    if roundtrip != *d {
        return Err("Profile capture mismatch".into());
    }
    if crate::startup::slot() == Some(i) {
        return Err("Turn off startup tuning before overwriting this profile".into());
    }
    put(
        &format!("slot{}.ion", i + 1),
        &format!("ION2 {}\n{}", b.uuid, body),
    )
}
pub fn profile(i: usize) -> Fallible<String> {
    if i >= 5 {
        return Err("Invalid profile".into());
    }
    get(&format!("slot{}.ion", i + 1)).ok_or("Could not read this profile".into())
}
pub fn decode_profile(s: &str, b: &Board) -> Fallible<Draft> {
    let (id, data) = s.split_once('\n').ok_or("Damaged profile")?;
    if id == format!("ION2 {}", b.uuid) {
        let d = unpack(data, b)?;
        if !d.stock && !data.contains('|') {
            return Err("Missing driver reference".into());
        }
        return Ok(d);
    }
    if id != format!("ION1 {}", b.uuid) {
        return Err("Profile belongs to another GPU".into());
    }
    let d = Draft::parse(data).ok_or("Damaged profile")?;
    b.validate(&d)?;
    Ok(d)
}
pub fn load(i: usize, b: &Board) -> Fallible<Draft> {
    decode_profile(&profile(i)?, b)
}
const RUN: PCWSTR = w!("Software\\Microsoft\\Windows\\CurrentVersion\\Run");
fn command() -> Fallible<String> {
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    Ok(format!("\"{}\" --startup", exe.display()))
}
fn registered(key: PCWSTR) -> bool {
    let mut buf = [0u16; 261];
    let mut n = 522;
    (unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            key,
            w!("Ion"),
            RRF_RT_REG_SZ,
            None,
            Some(buf.as_mut_ptr().cast()),
            Some(&mut n),
        )
        .is_ok()
    }) && command().is_ok_and(|s| s.encode_utf16().eq(buf.into_iter().take_while(|v| *v != 0)))
}
fn register(key: PCWSTR, on: bool) -> Fallible<()> {
    let cmd = HSTRING::from(command()?);
    if on && cmd.len() >= 260 {
        return Err("Move Ion to a shorter path first".into());
    }
    unsafe {
        let mut h = HKEY::default();
        RegCreateKeyExW(
            HKEY_CURRENT_USER,
            key,
            None,
            PCWSTR::null(),
            REG_OPTION_NON_VOLATILE,
            KEY_SET_VALUE,
            None,
            &mut h,
            None,
        )
        .ok()
        .map_err(|e| e.to_string())?;
        let status = if on {
            RegSetValueExW(
                h,
                w!("Ion"),
                None,
                REG_SZ,
                Some(std::slice::from_raw_parts(
                    cmd.as_ptr().cast(),
                    (cmd.len() + 1) * 2,
                )),
            )
        } else {
            RegDeleteValueW(h, w!("Ion"))
        };
        let _ = RegCloseKey(h);
        status.ok().map_err(|e| e.to_string())?;
        if registered(key) != on {
            return Err("Windows did not save the startup setting".into());
        }
        Ok(())
    }
}
pub struct Prefs(pub [bool; 4]);
impl Prefs {
    pub fn read() -> Self {
        let t = get("settings").unwrap_or_default();
        let boot = !rehearsal() && registered(RUN);
        Self([
            boot,
            t.starts_with('1'),
            t.as_bytes().get(1) != Some(&b'0'),
            t.as_bytes().get(2) == Some(&b'1'),
        ])
    }
    pub fn flip(&mut self, i: usize) -> Fallible<()> {
        let mut flags = self.0;
        flags[i] = !flags[i];
        if i == 0 {
            if rehearsal() {
                return Err("Startup is disabled during rehearsal".into());
            }
            register(RUN, flags[0])?
        } else {
            put(
                "settings",
                &flags[1..]
                    .iter()
                    .map(|v| if *v { '1' } else { '0' })
                    .collect::<String>(),
            )?
        }
        self.0 = flags;
        Ok(())
    }
}
fn registry(key: PCWSTR, value: PCWSTR) -> String {
    let mut buf = [0u16; 256];
    let mut n = 512;
    unsafe {
        if RegGetValueW(
            HKEY_LOCAL_MACHINE,
            key,
            value,
            RRF_RT_REG_SZ,
            None,
            Some(buf.as_mut_ptr().cast()),
            Some(&mut n),
        )
        .is_err()
        {
            return "Unavailable".into();
        }
    }
    String::from_utf16_lossy(buf.split(|v| *v == 0).next().unwrap())
        .trim()
        .to_owned()
}
pub fn system() -> [String; 4] {
    let mut mem = MEMORYSTATUSEX {
        dwLength: std::mem::size_of::<MEMORYSTATUSEX>() as u32,
        ..Default::default()
    };
    let _ = unsafe { GlobalMemoryStatusEx(&mut mem) };
    let key = w!("SOFTWARE\\Microsoft\\Windows NT\\CurrentVersion");
    let build = registry(key, w!("CurrentBuildNumber"));
    [
        registry(
            w!("HARDWARE\\DESCRIPTION\\System\\CentralProcessor\\0"),
            w!("ProcessorNameString"),
        ),
        format!("{:.1} GB", mem.ullTotalPhys as f64 / 1073741824.),
        registry(
            w!("HARDWARE\\DESCRIPTION\\System\\BIOS"),
            w!("BaseBoardProduct"),
        ),
        format!(
            "Windows {}  ·  {}  ·  Build {}",
            if build.parse::<i32>().unwrap_or_default() >= 22000 {
                11
            } else {
                10
            },
            registry(key, w!("DisplayVersion")),
            build
        ),
    ]
}
pub fn placement() -> Option<(i32, i32)> {
    let p = get("monitor")?;
    let (x, y) = p.split_once(' ')?;
    Some((x.parse().ok()?, y.parse().ok()?))
}
pub fn position(x: i32, y: i32) {
    let _ = put("monitor", &format!("{x} {y}"));
}

#[test]
fn isolated_startup_roundtrip() {
    let key = HSTRING::from(format!("Software\\IonStartupTest{}", std::process::id()));
    let path = PCWSTR(key.as_ptr());
    register(path, true).unwrap();
    assert!(registered(path));
    register(path, false).unwrap();
    assert!(!registered(path));
    unsafe { RegDeleteKeyW(HKEY_CURRENT_USER, path) }
        .ok()
        .unwrap();
}
