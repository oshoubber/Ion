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
    // Err means ambiguous identity (monitor only). Ok(None) is a single
    // NVML device without NVAPI. No private handle is exposed in either case.
    api: Fallible<Option<NvApi>>,
    sensors: Sensors,
    pub name: String,
    pub uuid: String,
    pub driver: String,
}

struct NvApi {
    query: unsafe extern "C" fn(u32) -> usize,
    handle: usize,
}

// nvmlPciInfo_t for nvmlDeviceGetPciInfo_v3, per nvml.h.
#[derive(Default)]
#[repr(C)]
struct PciInfo {
    legacy_id: [u8; 16],
    domain: u32,
    bus: u32,
    device: u32,
    device_id: u32,
    subsystem_id: u32,
    bus_id: [u8; 32],
}

macro_rules! optional_nvml {
    ($card:expr,$name:literal,$ty:ty) => {{
        GetProcAddress($card, PCSTR(concat!($name, "\0").as_ptr()))
            .map(|f| std::mem::transmute::<unsafe extern "system" fn() -> isize, $ty>(f))
    }};
}
macro_rules! nvml {
    ($card:expr,$name:literal,$ty:ty) => {{
        $crate::gpu::optional_nvml!($card, $name, $ty)
            .ok_or_else(|| format!("Missing {}", $name))?
    }};
}
#[cfg(not(feature = "rehearsal"))]
pub(crate) use nvml;
pub(crate) use optional_nvml;
pub fn check(code: i32, what: &str) -> Fallible<()> {
    match code {
        0 => Ok(()),
        -137 if what.starts_with("NVAPI ") => {
            Err(format!("{what} requires administrator privileges (-137)."))
        }
        -175 if what.starts_with("NVAPI ") => Err(format!("{what} access denied (-175).")),
        4 if !what.starts_with("NVAPI ") => {
            Err(format!("{what} denied. Run Ion as administrator."))
        }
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

fn single_adapter(count: u32) -> Fallible<()> {
    if count != 1 {
        return Err("Tuning requires a single NVIDIA adapter. Monitoring GPU 0.".into());
    }
    Ok(())
}

fn verify_location(pci: &PciInfo, bus: Option<u32>, slot: Option<u32>) -> Fallible<()> {
    if pci.bus > 255
        || pci.device > 31
        || bus.is_some_and(|b| b != pci.bus)
        || slot.is_some_and(|s| s != pci.device)
    {
        return Err("NVIDIA adapter locations disagree. Monitoring only.".into());
    }
    Ok(())
}

impl Card {
    pub fn open() -> Fallible<Self> {
        let card = Self::open_monitor()?;
        card.require_tuning()?;
        Ok(card)
    }

    pub fn require_tuning(&self) -> Fallible<()> {
        self.api.as_ref().map(|_| ()).map_err(Clone::clone)
    }

    pub fn has_ml(&self, name: &'static [u8]) -> bool {
        std::ffi::CStr::from_bytes_with_nul(name).is_ok()
            && unsafe { GetProcAddress(self.ml, PCSTR(name.as_ptr())).is_some() }
    }

    pub fn has_api(&self, id: u32) -> bool {
        matches!(&self.api, Ok(Some(api)) if unsafe { (api.query)(id) != 0 })
    }

    pub fn open_monitor() -> Fallible<Self> {
        // SAFETY: load only OS driver DLLs. NVAPI handles are opaque pointers on x64.
        unsafe {
            let ml = LoadLibraryExW(w!("nvml.dll"), None, LOAD_LIBRARY_SEARCH_SYSTEM32)
                .map_err(|_| "NVIDIA driver not found")?;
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
            if dev == 0 {
                return Err("No NVIDIA GPU handle".into());
            }
            let mut buf = [0u8; 128];
            let decode = |b: &[u8]| {
                String::from_utf8_lossy(b.split(|v| *v == 0).next().unwrap_or_default()).to_string()
            };
            type DeviceString = unsafe extern "C" fn(usize, *mut u8, u32) -> i32;
            let mut label = |get: Option<DeviceString>| {
                buf.fill(0);
                get.filter(|f| f(dev, buf.as_mut_ptr(), 128) == 0)
                    .map(|_| decode(&buf))
                    .unwrap_or_default()
            };
            let name = label(optional_nvml!(ml, "nvmlDeviceGetName", DeviceString));
            let uuid = label(optional_nvml!(ml, "nvmlDeviceGetUUID", DeviceString));
            buf.fill(0);
            let driver = optional_nvml!(
                ml,
                "nvmlSystemGetDriverVersion",
                unsafe extern "C" fn(*mut u8, u32) -> i32
            )
            .filter(|f| f(buf.as_mut_ptr(), 128) == 0)
            .map(|_| decode(&buf))
            .unwrap_or_default();
            let api = if name.is_empty() || uuid.is_empty() || driver.is_empty() {
                Err("GPU or driver identity unavailable. Monitoring only.".into())
            } else {
                Self::match_adapter(ml, dev)
            };
            Ok(Self {
                ml,
                dev,
                api,
                sensors: Sensors::load(ml),
                name,
                uuid,
                driver,
            })
        }
    }

    // SAFETY: only called with a live NVML library and its matching device.
    unsafe fn match_adapter(ml: HMODULE, dev: usize) -> Fallible<Option<NvApi>> {
        unsafe {
            let mut count = 0;
            check(
                nvml!(
                    ml,
                    "nvmlDeviceGetCount_v2",
                    unsafe extern "C" fn(*mut u32) -> i32
                )(&mut count),
                "Adapter count",
            )?;
            single_adapter(count)?;
            let Ok(nv) = LoadLibraryExW(w!("nvapi64.dll"), None, LOAD_LIBRARY_SEARCH_SYSTEM32)
            else {
                return Ok(None);
            };
            let Some(query) = optional_nvml!(
                nv,
                "nvapi_QueryInterface",
                unsafe extern "C" fn(u32) -> usize
            ) else {
                return Ok(None);
            };
            let init = query(0x0150E828);
            let en = query(0xE5AC921F);
            if init == 0 || en == 0 {
                return Ok(None);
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
            single_adapter(count)?;
            let handle = handles[0];
            if handle == 0 {
                return Err("Cannot match NVIDIA adapter. Monitoring only.".into());
            }
            // The two APIs may enumerate in different orders. Require one
            // adapter in both and cross-check PCI location wherever exposed.
            if let Some(pci_info) = optional_nvml!(
                ml,
                "nvmlDeviceGetPciInfo_v3",
                unsafe extern "C" fn(usize, *mut PciInfo) -> i32
            ) {
                let mut pci = PciInfo::default();
                match pci_info(dev, &mut pci) {
                    0 => {
                        let query_id = |id| -> Fallible<Option<u32>> {
                            let addr = query(id);
                            if addr == 0 {
                                return Ok(None);
                            }
                            let get = std::mem::transmute::<
                                usize,
                                unsafe extern "C" fn(usize, *mut u32) -> i32,
                            >(addr);
                            let mut value = 0;
                            match get(handle, &mut value) {
                                0 => Ok(Some(value)),
                                -3 | -104 => Ok(None), // NO_IMPLEMENTATION / NOT_SUPPORTED
                                status => Err(format!("NVAPI PCI location unavailable ({status})")),
                            }
                        };
                        verify_location(&pci, query_id(0x1be0b8e5)?, query_id(0x2a0a350f)?)?;
                    }
                    3 => (), // NVML_ERROR_NOT_SUPPORTED
                    status => return Err(format!("NVML PCI location unavailable ({status})")),
                }
            }
            Ok(Some(NvApi { query, handle }))
        }
    }
    /// # Safety
    /// Supply a versioned, initialized C structure matching the specific function.
    pub unsafe fn api(&self, id: u32, data: &mut [i32]) -> Fallible<()> {
        unsafe {
            let api = self
                .api
                .as_ref()
                .map_err(Clone::clone)?
                .as_ref()
                .ok_or("NVAPI unavailable")?;
            let addr = (api.query)(id);
            if addr == 0 {
                return Err("Unsupported NVAPI operation".into());
            }
            let call =
                std::mem::transmute::<usize, unsafe extern "C" fn(usize, *mut i32) -> i32>(addr);
            check(
                call(api.handle, data.as_mut_ptr()),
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
        // SAFETY: restrict private layouts to known ID and byte-size pairs.
        if !matches!(
            (id, N, ver),
            (0x507B4B59, 1547, 1)
                | (0xD8265D24, 4, 2)
                | (0x21537AD4, 1802, 1)
                | (0x23F1B133, 2312, 1)
                | (0x465F9BCF, 19, 1)
                | (0x9DF23CA1, 10, 1)
                | (0x0D258BB5, 26, 2)
                | (0xE9C425A1, 14, 2)
        ) {
            return Err("Unknown NVAPI layout".into());
        }
        let mut d = [0; N];
        d[0] = (ver << 16) | (N as i32 * 4);
        if let Some(m) = mask {
            if !matches!(id, 0x21537AD4 | 0x23F1B133) || m.len() < 9 {
                return Err("Invalid NVAPI mask".into());
            }
            d[1..9].copy_from_slice(&m[1..9]);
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
    pub fn max_graphics_clock(&self) -> Option<i32> {
        // NVML_CLOCK_GRAPHICS. Used to reject a collapsed, idle-only table
        // without requiring older cards to exceed their factory clock.
        let mut value = 0;
        unsafe {
            let get = optional_nvml!(self.ml, "nvmlDeviceGetMaxClockInfo", IndexedReading)?;
            (get(self.dev, 0, &mut value) == 0 && (700..=5000).contains(&value)).then_some(value)
        }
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
    /// None means fan policy isn't available. A zero range retains observed
    /// policies for monitoring but must never enable fan writes.
    pub fn fan_probe(&self) -> Fallible<Option<Fans>> {
        // SAFETY: readers and device belong to the same loaded NVML library.
        unsafe { self.sensors.fan_controls.probe(self.dev) }
    }

    pub fn fans(&self) -> Fallible<Fans> {
        let data = self.fan_probe()?.ok_or("Fan policy unavailable")?;
        if data.1 == 0 && data.2.iter().any(|&(policy, _)| policy != 0) {
            return Err("Cannot verify manual fan targets".into());
        }
        Ok(data)
    }
    pub fn sample(&self) -> Sample {
        // SAFETY: sensors and device belong to the same loaded driver.
        let mut sample = unsafe { self.sensors.sample(self.dev) };
        if matches!(self.api, Ok(Some(_))) {
            sample.val[2] = self
                .read::<19>(0x465F9BCF, 1, None)
                .ok()
                .map(|a| a[10] / 1000)
                .filter(|v| (200..=1800).contains(v));
        }
        sample
    }
}

type Reading = unsafe extern "C" fn(usize, *mut i32) -> i32;
type IndexedReading = unsafe extern "C" fn(usize, i32, *mut i32) -> i32;
type MemoryReading = unsafe extern "C" fn(usize, *mut u64) -> i32;
type FanRange = unsafe extern "C" fn(usize, *mut i32, *mut i32) -> i32;

#[derive(Default)]
struct FanReaders {
    count: Option<Reading>,
    policy: Option<IndexedReading>,
    range: Option<FanRange>,
    target: Option<IndexedReading>,
}

impl FanReaders {
    // SAFETY: dev belongs to the library that exported the NVML callbacks.
    unsafe fn probe(&self, dev: usize) -> Fallible<Option<Fans>> {
        fn available(status: i32, what: &str) -> Fallible<bool> {
            match status {
                3 | 13 => Ok(false), // NVML_ERROR_NOT_SUPPORTED / FUNCTION_NOT_FOUND
                _ => check(status, what).map(|_| true),
            }
        }
        let Some(count) = self.count else {
            return Ok(None);
        };
        let mut n = -1;
        if !available(unsafe { count(dev, &mut n) }, "Fan count")? || n == 0 {
            return Ok(None);
        }
        if !(1..=8).contains(&n) {
            return Err("Invalid NVIDIA fan count".into());
        }
        let Some(policy) = self.policy else {
            return Ok(None);
        };
        let mut fans = Vec::with_capacity(n as usize);
        // Probe every policy before range or targets. A manual fan on any
        // channel must remain visible even when speed control is unsupported.
        for i in 0..n {
            let mut mode = -1;
            if !available(unsafe { policy(dev, i, &mut mode) }, "Fan policy")? {
                continue;
            }
            if !matches!(mode, 0 | 1) {
                return Err("Unknown fan policy".into());
            }
            fans.push((mode, 0));
        }
        if fans.is_empty() {
            return Ok(None);
        }
        if fans.len() != n as usize {
            return Err("Could not verify every GPU fan policy".into());
        }
        let (Some(range), Some(target)) = (self.range, self.target) else {
            return Ok(Some((0, 0, fans)));
        };
        let (mut lo, mut hi) = (-1, -1);
        if !available(unsafe { range(dev, &mut lo, &mut hi) }, "Fan range")? {
            return Ok(Some((0, 0, fans)));
        }
        if lo < 0 || hi < lo {
            return Err("Invalid GPU fan range".into());
        }
        for i in 0..n {
            let mut speed = -1;
            if !available(unsafe { target(dev, i, &mut speed) }, "Fan target")? {
                return Ok(Some((0, 0, fans)));
            }
            if speed < 0 {
                return Err("Invalid GPU fan target".into());
            }
            fans[i as usize].1 = speed;
        }
        Ok(Some((lo, hi, fans)))
    }
}

// Cache optional functions once. A missing export must not suppress unrelated
// readings later in the same frame (especially the guard's temperature).
#[derive(Default)]
struct Sensors {
    fan_controls: FanReaders,
    clock: Option<IndexedReading>,
    temperature: Option<Reading>,
    legacy_temperature: Option<IndexedReading>,
    utilization: Option<Reading>,
    power: Option<Reading>,
    memory: Option<MemoryReading>,
    fan: Option<IndexedReading>,
    legacy_fan: Option<Reading>,
    rpm: Option<Reading>,
}

impl Sensors {
    // SAFETY: ml is the NVML library kept loaded for the life of the process.
    unsafe fn load(ml: HMODULE) -> Self {
        unsafe {
            Self {
                fan_controls: FanReaders {
                    count: optional_nvml!(ml, "nvmlDeviceGetNumFans", Reading),
                    policy: optional_nvml!(ml, "nvmlDeviceGetFanControlPolicy_v2", IndexedReading),
                    range: optional_nvml!(ml, "nvmlDeviceGetMinMaxFanSpeed", FanRange),
                    target: optional_nvml!(ml, "nvmlDeviceGetTargetFanSpeed", IndexedReading),
                },
                clock: optional_nvml!(ml, "nvmlDeviceGetClockInfo", IndexedReading),
                temperature: optional_nvml!(ml, "nvmlDeviceGetTemperatureV", Reading),
                legacy_temperature: optional_nvml!(ml, "nvmlDeviceGetTemperature", IndexedReading),
                utilization: optional_nvml!(ml, "nvmlDeviceGetUtilizationRates", Reading),
                power: optional_nvml!(ml, "nvmlDeviceGetPowerUsage", Reading),
                memory: optional_nvml!(ml, "nvmlDeviceGetMemoryInfo", MemoryReading),
                fan: optional_nvml!(ml, "nvmlDeviceGetFanSpeed_v2", IndexedReading),
                legacy_fan: optional_nvml!(ml, "nvmlDeviceGetFanSpeed", Reading),
                rpm: optional_nvml!(ml, "nvmlDeviceGetFanSpeedRPM", Reading),
            }
        }
    }

    // SAFETY: pass the matching device. Buffers follow nvml.h, including the
    // 12-byte v1 headers for nvmlTemperature_t and nvmlFanSpeedInfo_t.
    unsafe fn sample(&self, dev: usize) -> Sample {
        let mut s = Sample::default();
        unsafe {
            let mut v = 0;
            if let Some(clock) = self.clock {
                for (i, ty) in [(0, 0), (1, 2)] {
                    if clock(dev, ty, &mut v) == 0 && v >= 0 {
                        s.val[i] = Some(v)
                    }
                }
            }
            let mut temp = [0x0100000C, 0, 0];
            // Fall back only for a missing or unsupported API. The guard
            // needs to see sensor failures, including a lost device.
            s.val[3] = match self.temperature.map(|f| f(dev, temp.as_mut_ptr())) {
                Some(0) => Some(temp[2]),
                None | Some(3) => self
                    .legacy_temperature
                    .and_then(|f| (f(dev, 0, &mut v) == 0).then_some(v)),
                _ => None,
            }
            .filter(|v| (1..=130).contains(v));
            let mut util = [0; 2];
            if self
                .utilization
                .is_some_and(|f| f(dev, util.as_mut_ptr()) == 0)
            {
                s.val[4] = (0..=100).contains(&util[0]).then_some(util[0]);
                s.val[9] = (0..=100).contains(&util[1]).then_some(util[1]);
            }
            if self.power.is_some_and(|f| f(dev, &mut v) == 0) && v >= 0 {
                s.val[5] = Some(v / 1000)
            }
            let mut mem = [0u64; 3];
            if self.memory.is_some_and(|f| f(dev, mem.as_mut_ptr()) == 0)
                && mem[2] <= mem[0]
                && mem[0] > 0
                && let Ok(total) = i32::try_from(mem[0] >> 20)
            {
                s.val[8] = Some((mem[2] >> 20) as i32);
                s.total = total;
            }
            if self.fan.is_some_and(|f| f(dev, 0, &mut v) == 0)
                || self.legacy_fan.is_some_and(|f| f(dev, &mut v) == 0)
            {
                s.val[6] = (v >= 0).then_some(v);
            }
            let mut rpm = [0x0100000C, 0, 0];
            if self.rpm.is_some_and(|f| f(dev, rpm.as_mut_ptr()) == 0) && rpm[2] >= 0 {
                s.val[7] = Some(rpm[2])
            }
        }
        s
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ambiguous_or_conflicting_adapters_are_monitor_only() {
        assert_eq!(std::mem::size_of::<PciInfo>(), 68);
        assert!(single_adapter(0).is_err());
        assert!(single_adapter(1).is_ok());
        assert!(single_adapter(2).is_err());
        let pci = PciInfo {
            bus: 3,
            ..Default::default()
        };
        assert!(verify_location(&pci, Some(3), Some(0)).is_ok());
        assert!(verify_location(&pci, Some(3), None).is_ok());
        assert!(verify_location(&pci, Some(2), Some(0)).is_err());
        assert!(verify_location(&pci, None, Some(1)).is_err());
    }

    #[test]
    fn private_reads_need_matching_handle_and_valid_masks() {
        let mut card = Card {
            ml: HMODULE::default(),
            dev: 0,
            api: Err("Ambiguous".into()),
            sensors: Sensors::default(),
            name: String::new(),
            uuid: String::new(),
            driver: String::new(),
        };
        assert!(card.require_tuning().is_err());
        assert!(!card.has_api(0xD8265D24));
        assert_eq!(
            card.read::<4>(0xD8265D24, 2, None).unwrap_err(),
            "Ambiguous"
        );
        card.api = Ok(None);
        assert!(card.require_tuning().is_ok());
        assert!(!card.has_api(0xD8265D24));
        assert_eq!(
            card.read::<4>(0xD8265D24, 2, None).unwrap_err(),
            "NVAPI unavailable"
        );
        assert!(card.read::<4>(0xD8265D24, 2, Some(&[0; 9])).is_err());
        assert!(card.read::<1802>(0x21537AD4, 1, Some(&[0; 8])).is_err());
        assert!(card.read::<0>(0x21537AD4, 1, None).is_err());
    }

    #[test]
    fn unsupported_fans_are_distinct_from_errors_and_manual_policies() {
        unsafe extern "C" fn count(dev: usize, out: *mut i32) -> i32 {
            unsafe {
                *out = dev as i32;
            }
            0
        }
        unsafe extern "C" fn manual(_: usize, i: i32, out: *mut i32) -> i32 {
            unsafe {
                *out = i;
            }
            0
        }
        unsafe extern "C" fn auto(_: usize, _: i32, out: *mut i32) -> i32 {
            unsafe {
                *out = 0;
            }
            0
        }
        unsafe extern "C" fn range(_: usize, lo: *mut i32, hi: *mut i32) -> i32 {
            unsafe {
                *lo = 30;
                *hi = 100;
            }
            0
        }
        unsafe extern "C" fn unsupported(_: usize, _: i32, _: *mut i32) -> i32 {
            3
        }
        unsafe extern "C" fn lost(_: usize, _: i32, _: *mut i32) -> i32 {
            15
        }
        let mut readers = FanReaders::default();
        // The test callbacks use the fake device value as the fan count.
        unsafe {
            assert_eq!(readers.probe(2), Ok(None));
            readers.count = Some(count);
            readers.policy = Some(manual);
            assert_eq!(readers.probe(0), Ok(None));
            assert!(readers.probe(9).is_err());
            assert_eq!(readers.probe(2), Ok(Some((0, 0, vec![(0, 0), (1, 0)]))));
            readers.range = Some(range);
            readers.target = Some(unsupported);
            readers.policy = Some(auto);
            assert_eq!(readers.probe(2), Ok(Some((0, 0, vec![(0, 0); 2]))));
            readers.target = Some(lost);
            assert!(readers.probe(2).is_err());
            readers.target = Some(auto);
            assert_eq!(readers.probe(2), Ok(Some((30, 100, vec![(0, 0); 2]))));
            readers.policy = Some(unsupported);
            assert_eq!(readers.probe(2), Ok(None));
            readers.policy = Some(lost);
            assert!(readers.probe(2).is_err());
        }
    }

    #[test]
    fn missing_optional_exports_preserve_temperature_and_later_channels() {
        unsafe extern "C" fn legacy(_dev: usize, _sensor: i32, out: *mut i32) -> i32 {
            unsafe {
                *out = 47;
            }
            0
        }
        unsafe extern "C" fn unsupported(_: usize, _: *mut i32) -> i32 {
            3
        }
        unsafe extern "C" fn lost(_: usize, _: *mut i32) -> i32 {
            15
        }
        unsafe extern "C" fn fan(_: usize, out: *mut i32) -> i32 {
            unsafe {
                *out = 31;
            }
            0
        }
        unsafe extern "C" fn versioned(_: usize, out: *mut i32) -> i32 {
            unsafe {
                if *out != 0x0100000C || *out.add(1) != 0 {
                    return 2;
                }
                *out.add(2) = 53;
            }
            0
        }
        let mut sensors = Sensors {
            legacy_temperature: Some(legacy),
            temperature: Some(unsupported),
            legacy_fan: Some(fan),
            ..Default::default()
        };
        // Only stub functions are installed, none use the device handle.
        let s = unsafe { sensors.sample(0) };
        assert_eq!(s.val[0], None);
        assert_eq!(s.val[3], Some(47));
        assert_eq!(s.val[6], Some(31));
        sensors.temperature = Some(versioned);
        assert_eq!(unsafe { sensors.sample(0) }.val[3], Some(53));
        sensors.temperature = Some(lost);
        assert_eq!(unsafe { sensors.sample(0) }.val[3], None);
    }
}
