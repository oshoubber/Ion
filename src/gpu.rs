//! Read-only NVIDIA discovery. All driver handles belong to one worker.
//! Driver libraries remain loaded for that process's lifetime.
use windows::{
    Win32::{Foundation::HMODULE, System::LibraryLoader::*},
    core::*,
};
pub type Fallible<T> = std::result::Result<T, String>;
pub type Fans = (i32, i32, Vec<(i32, i32)>);
pub struct Card {
    pub ml: HMODULE,
    pub dev: usize,
    query: unsafe extern "C" fn(u32) -> usize,
    handle: usize,
    pub name: String,
    pub uuid: String,
    pub driver: String,
}

macro_rules! nvml {
    ($card:expr,$name:literal,$ty:ty) => {{
        let f = GetProcAddress($card, PCSTR(concat!($name, "\0").as_ptr()))
            .ok_or_else(|| format!("Missing {}", $name))?;
        std::mem::transmute::<unsafe extern "system" fn() -> isize, $ty>(f)
    }};
}
pub(crate) use nvml;
pub fn check(code: i32, what: &str) -> Fallible<()> {
    match code {
        0 => Ok(()),
        4 => Err(format!("{what} denied. Run Ion as administrator.")),
        _ => Err(format!("{what} failed ({code})")),
    }
}
#[derive(Clone, Debug, Default)]
pub struct Sample {
    pub val: [Option<i32>; 10],
    pub total: i32,
}
pub const LABELS: [&str; 10] = [
    "GPU clock",
    "Memory clock",
    "Core voltage",
    "Temperature",
    "GPU usage",
    "Power",
    "Fan speed",
    "Fan RPM",
    "VRAM used",
    "Memory load",
];
pub const UNITS: [&str; 10] = ["MHz", "MHz", "mV", "°C", "%", "W", "%", "RPM", "MiB", "%"];

impl Card {
    pub fn open() -> Fallible<Self> {
        // SAFETY: load only OS driver DLLs. NVAPI handles are opaque pointers on x64.
        unsafe {
            let ml = LoadLibraryExW(w!("nvml.dll"), None, LOAD_LIBRARY_SEARCH_SYSTEM32)
                .map_err(|_| "NVIDIA driver not found")?;
            let nv = LoadLibraryExW(w!("nvapi64.dll"), None, LOAD_LIBRARY_SEARCH_SYSTEM32)
                .map_err(|_| "NVAPI not found")?;
            let query = nvml!(
                nv,
                "nvapi_QueryInterface",
                unsafe extern "C" fn(u32) -> usize
            );
            check(
                nvml!(ml, "nvmlInit_v2", unsafe extern "C" fn() -> i32)(),
                "NVML",
            )?;
            let mut dev = 0;
            check(
                nvml!(
                    ml,
                    "nvmlDeviceGetHandleByIndex_v2",
                    unsafe extern "C" fn(u32, *mut usize) -> i32
                )(0, &mut dev),
                "GPU",
            )?;
            let mut buf = [0u8; 128];
            let decode = |b: &[u8]| {
                String::from_utf8_lossy(b.split(|v| *v == 0).next().unwrap_or_default()).to_string()
            };
            check(
                nvml!(
                    ml,
                    "nvmlDeviceGetName",
                    unsafe extern "C" fn(usize, *mut u8, u32) -> i32
                )(dev, buf.as_mut_ptr(), 128),
                "GPU name",
            )?;
            let name = decode(&buf);
            check(
                nvml!(
                    ml,
                    "nvmlDeviceGetUUID",
                    unsafe extern "C" fn(usize, *mut u8, u32) -> i32
                )(dev, buf.as_mut_ptr(), 128),
                "GPU ID",
            )?;
            let uuid = decode(&buf);
            check(
                nvml!(
                    ml,
                    "nvmlSystemGetDriverVersion",
                    unsafe extern "C" fn(*mut u8, u32) -> i32
                )(buf.as_mut_ptr(), 128),
                "Driver",
            )?;
            let driver = decode(&buf);
            let mut count = 0;
            check(
                nvml!(
                    ml,
                    "nvmlDeviceGetCount_v2",
                    unsafe extern "C" fn(*mut u32) -> i32
                )(&mut count),
                "Adapter count",
            )?;
            let init = query(0x0150E828);
            let en = query(0xE5AC921F);
            if init == 0 || en == 0 || count != 1 {
                return Err("Ion needs a single NVIDIA adapter".into());
            }
            check(
                std::mem::transmute::<usize, unsafe extern "C" fn() -> i32>(init)(),
                "NVAPI",
            )?;
            let mut handles = [0usize; 64];
            check(
                std::mem::transmute::<usize, unsafe extern "C" fn(*mut usize, *mut u32) -> i32>(en)(
                    handles.as_mut_ptr(),
                    &mut count,
                ),
                "NVAPI adapters",
            )?;
            if count != 1 || handles[0] == 0 {
                return Err("Cannot match adapter".into());
            }
            Ok(Self {
                ml,
                dev,
                query,
                handle: handles[0],
                name,
                uuid,
                driver,
            })
        }
    }
    // SAFETY: caller supplies a versioned, initialized C structure matching the specific function.
    pub unsafe fn api(&self, id: u32, data: &mut [i32]) -> Fallible<()> {
        unsafe {
            let addr = (self.query)(id);
            if addr == 0 {
                return Err("Unsupported NVAPI operation".into());
            }
            let call =
                std::mem::transmute::<usize, unsafe extern "C" fn(usize, *mut i32) -> i32>(addr);
            check(
                call(self.handle, data.as_mut_ptr()),
                &format!("NVAPI {id:X}"),
            )
        }
    }
    pub fn read<const N: usize>(
        &self,
        id: u32,
        ver: i32,
        mask: Option<&[i32]>,
    ) -> Fallible<[i32; N]> {
        let mut d = [0; N];
        d[0] = (ver << 16) | (N as i32 * 4);
        if let Some(m) = mask {
            d[1..9].copy_from_slice(&m[1..9]);
        }
        // SAFETY: restrict private layouts to known ID and byte-size pairs.
        if !matches!(
            (id, N, ver),
            (0x507B4B59, 1547, 1)
                | (0x21537AD4, 1802, 1)
                | (0x23F1B133, 2312, 1)
                | (0x465F9BCF, 19, 1)
                | (0x9DF23CA1, 10, 1)
                | (0x0D258BB5, 26, 2)
                | (0xE9C425A1, 14, 2)
        ) {
            return Err("Unknown NVAPI layout".into());
        }
        unsafe { self.api(id, &mut d)? };
        Ok(d)
    }
    pub fn clocks(&self, ty: i32) -> Fallible<[i32; 6]> {
        let mut d = [0x01000018, ty, 0, 0, 0, 0];
        unsafe {
            check(
                nvml!(
                    self.ml,
                    "nvmlDeviceGetClockOffsets",
                    unsafe extern "C" fn(usize, *mut i32) -> i32
                )(self.dev, d.as_mut_ptr()),
                "Offsets",
            )?
        };
        Ok(d)
    }
    pub fn power(&self) -> Fallible<[i32; 4]> {
        let (mut cur, mut def, mut min, mut max) = (0, 0, 0, 0);
        unsafe {
            check(
                nvml!(
                    self.ml,
                    "nvmlDeviceGetPowerManagementLimit",
                    unsafe extern "C" fn(usize, *mut i32) -> i32
                )(self.dev, &mut cur),
                "Power",
            )?;
            check(
                nvml!(
                    self.ml,
                    "nvmlDeviceGetPowerManagementDefaultLimit",
                    unsafe extern "C" fn(usize, *mut i32) -> i32
                )(self.dev, &mut def),
                "Power default",
            )?;
            check(
                nvml!(
                    self.ml,
                    "nvmlDeviceGetPowerManagementLimitConstraints",
                    unsafe extern "C" fn(usize, *mut i32, *mut i32) -> i32
                )(self.dev, &mut min, &mut max),
                "Power range",
            )?;
        }
        Ok([cur, def, min, max])
    }
    pub fn fans(&self) -> Fallible<Fans> {
        let (mut n, mut lo, mut hi) = (0, 0, 0);
        let mut fans = vec![];
        unsafe {
            check(
                nvml!(
                    self.ml,
                    "nvmlDeviceGetNumFans",
                    unsafe extern "C" fn(usize, *mut i32) -> i32
                )(self.dev, &mut n),
                "Fan count",
            )?;
            if !(1..=8).contains(&n) {
                return Err("No controllable fans".into());
            }
            check(
                nvml!(
                    self.ml,
                    "nvmlDeviceGetMinMaxFanSpeed",
                    unsafe extern "C" fn(usize, *mut i32, *mut i32) -> i32
                )(self.dev, &mut lo, &mut hi),
                "Fan range",
            )?;
            for i in 0..n {
                let (mut policy, mut target) = (0, 0);
                check(
                    nvml!(
                        self.ml,
                        "nvmlDeviceGetFanControlPolicy_v2",
                        unsafe extern "C" fn(usize, i32, *mut i32) -> i32
                    )(self.dev, i, &mut policy),
                    "Fan policy",
                )?;
                check(
                    nvml!(
                        self.ml,
                        "nvmlDeviceGetTargetFanSpeed",
                        unsafe extern "C" fn(usize, i32, *mut i32) -> i32
                    )(self.dev, i, &mut target),
                    "Fan target",
                )?;
                fans.push((policy, target));
            }
        }
        Ok((lo, hi, fans))
    }
    pub fn sample(&self) -> Sample {
        let mut s = Sample::default();
        let mut read = || -> Fallible<()> {
            // SAFETY: NVML output buffers follow nvml.h. Unsupported sensors stay absent.
            unsafe {
                let c = nvml!(
                    self.ml,
                    "nvmlDeviceGetClockInfo",
                    unsafe extern "C" fn(usize, i32, *mut i32) -> i32
                );
                let mut v = 0;
                for (i, ty) in [(0, 0), (1, 2)] {
                    if c(self.dev, ty, &mut v) == 0 {
                        s.val[i] = Some(v)
                    }
                }
                s.val[2] = self
                    .read::<19>(0x465F9BCF, 1, None)
                    .ok()
                    .map(|a| a[10] / 1000)
                    .filter(|v| (200..=1800).contains(v));
                if nvml!(
                    self.ml,
                    "nvmlDeviceGetTemperature",
                    unsafe extern "C" fn(usize, i32, *mut i32) -> i32
                )(self.dev, 0, &mut v)
                    == 0
                    && (1..=130).contains(&v)
                {
                    s.val[3] = Some(v)
                }
                let mut util = [0; 2];
                if nvml!(
                    self.ml,
                    "nvmlDeviceGetUtilizationRates",
                    unsafe extern "C" fn(usize, *mut i32) -> i32
                )(self.dev, util.as_mut_ptr())
                    == 0
                {
                    s.val[4] = Some(util[0]);
                    s.val[9] = Some(util[1])
                }
                if nvml!(
                    self.ml,
                    "nvmlDeviceGetPowerUsage",
                    unsafe extern "C" fn(usize, *mut i32) -> i32
                )(self.dev, &mut v)
                    == 0
                {
                    s.val[5] = Some(v / 1000)
                }
                let mut mem = [0u64; 3];
                if nvml!(
                    self.ml,
                    "nvmlDeviceGetMemoryInfo",
                    unsafe extern "C" fn(usize, *mut u64) -> i32
                )(self.dev, mem.as_mut_ptr())
                    == 0
                {
                    s.val[8] = Some((mem[2] >> 20) as i32);
                    s.total = (mem[0] >> 20) as i32
                }
                if nvml!(
                    self.ml,
                    "nvmlDeviceGetFanSpeed_v2",
                    unsafe extern "C" fn(usize, i32, *mut i32) -> i32
                )(self.dev, 0, &mut v)
                    == 0
                {
                    s.val[6] = Some(v)
                }
                let mut rpm = [0x0100000C, 0, 0];
                if nvml!(
                    self.ml,
                    "nvmlDeviceGetFanSpeedRPM",
                    unsafe extern "C" fn(usize, *mut i32) -> i32
                )(self.dev, rpm.as_mut_ptr())
                    == 0
                {
                    s.val[7] = Some(rpm[2])
                }
            }
            Ok(())
        };
        let _ = read();
        s
    }
}
