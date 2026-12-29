//! Sign-in is opt-in for the exact plan that survived a manual trial and restore.
//! A pending file survives a crash and prevents another automatic attempt.
use crate::{gpu::Fallible, model::*, storage};
use std::{fs, io::ErrorKind};
const PERMIT: &str = "startup.ion";
const PENDING: &str = "startup.pending";

#[derive(serde::Serialize, serde::Deserialize, Clone, Debug, PartialEq)]
pub struct Permit {
    pub slot: usize,
    gpu: String,
    driver: String,
    profile: [u8; 32],
    plan: [u8; 32],
}
fn digest(bytes: &[u8]) -> [u8; 32] {
    ring::digest::digest(&ring::digest::SHA256, bytes)
        .as_ref()
        .try_into()
        .unwrap()
}
pub fn fingerprint(b: &Board, d: &Draft) -> Fallible<[u8; 32]> {
    let table = b.plan(d)?;
    let bins = crate::guard::key(&table);
    let curve: Vec<_> = b.base.iter().map(|p| (p.0, b.freq(d, p.0))).collect();
    let bytes = serde_json::to_vec(&(d.serialize(), bins, curve, b.mw(d), b.fans, &b.signature))
        .map_err(|e| e.to_string())?;
    Ok(digest(&bytes))
}
impl Permit {
    // Called only after the guard reports Keep, explicit stop and successful restore.
    pub fn verified(slot: usize, b: &Board, d: &Draft, guarded: [u8; 32]) -> Fallible<Self> {
        if !b.clean_start() || storage::rehearsal() {
            return Err("Trial must start from stock".into());
        }
        let file = storage::profile(slot)?;
        if !file.starts_with("ION2 ") {
            return Err("Save a full profile before the trial".into());
        }
        let saved = storage::decode_profile(&file, b)?;
        if &saved != d || fingerprint(b, &saved)? != guarded {
            return Err("Save the exact draft before the trial".into());
        }
        Ok(Self {
            slot,
            gpu: b.uuid.clone(),
            driver: b.driver.clone(),
            profile: digest(file.as_bytes()),
            plan: guarded,
        })
    }
    pub fn draft(&self, b: &Board) -> Fallible<Draft> {
        if !b.clean_start() || self.gpu != b.uuid || self.driver != b.driver {
            return Err("Startup skipped. Check GPU, driver and stock settings.".into());
        }
        let file = storage::profile(self.slot)?;
        if digest(file.as_bytes()) != self.profile {
            return Err("Startup profile changed. Repeat the trial.".into());
        }
        let d = storage::decode_profile(&file, b)?;
        if fingerprint(b, &d)? != self.plan {
            return Err("Startup plan changed. Repeat the trial.".into());
        }
        Ok(d)
    }
    pub fn enable(&self, b: &Board) -> Fallible<()> {
        self.draft(b)?;
        if storage::rehearsal() || !storage::Prefs::read().0[0] {
            return Err("Enable Start with Windows first".into());
        }
        disable()?;
        storage::put(PERMIT, &storage::seal(self)?)
    }
}
pub fn read() -> Fallible<Permit> {
    let p: Permit = storage::unseal(&storage::get(PERMIT).ok_or("No approved startup profile")?)?;
    if p.slot >= 5 {
        return Err("Invalid startup profile".into());
    }
    Ok(p)
}
pub fn slot() -> Option<usize> {
    read().ok().map(|p| p.slot)
}
pub fn interrupted() -> bool {
    storage::root().join(PENDING).try_exists().unwrap_or(true)
}
fn remove(name: &str) -> Fallible<()> {
    match fs::remove_file(storage::root().join(name)) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == ErrorKind::NotFound => Ok(()),
        Err(e) => Err(e.to_string()),
    }
}
pub fn disable() -> Fallible<()> {
    remove(PERMIT)?;
    remove(PENDING)
}
pub fn begin(b: &Board, d: &Draft) -> Fallible<()> {
    if storage::rehearsal() || !storage::Prefs::read().0[0] || read()?.draft(b)? != *d {
        return Err("Sign-in approval unavailable".into());
    }
    fs::File::create_new(storage::root().join(PENDING))
        .and_then(|f| f.sync_all())
        .map_err(|_| "Previous startup did not finish safely".to_string())
}
pub fn complete() -> Fallible<()> {
    remove(PENDING)
}
