use std::{env, fs, path::PathBuf, process::Command};
fn main() {
    println!("cargo:rerun-if-changed=src/lightfall.hlsl");
    println!("cargo:rerun-if-changed=assets/rocket.ico");
    println!("cargo:rerun-if-changed=assets/notices.txt");
    let out = PathBuf::from(env::var_os("OUT_DIR").unwrap());
    println!("cargo:rerun-if-changed=assets/strong.ttf");
    strong_font(&out);
    let sdk = PathBuf::from(env::var_os("ProgramFiles(x86)").unwrap()).join("Windows Kits/10/bin");
    let kit = fs::read_dir(sdk)
        .unwrap()
        .flatten()
        .map(|v| v.path().join("x64"))
        .filter(|p| p.join("fxc.exe").exists())
        .max()
        .expect("Windows SDK with fxc and rc");
    for (stage, name) in [("vs_5_0", "vertex"), ("ps_5_0", "pixel")] {
        let ok = Command::new(kit.join("fxc.exe"))
            .args(["/nologo", "/O3", "/T", stage, "/E", name, "/Fo"])
            .arg(out.join(name))
            .arg("src/lightfall.hlsl")
            .status()
            .unwrap();
        assert!(ok.success());
    }
    let rc = out.join("app.rc");
    let root = env::current_dir()
        .unwrap()
        .to_string_lossy()
        .replace('\\', "/");
    fs::write(
        &rc,
        format!(
            r#"1 ICON "{root}/assets/rocket.ico"
2 RCDATA "{root}/assets/notices.txt"
"#
        ),
    )
    .unwrap();
    let res = out.join("app.res");
    assert!(
        Command::new(kit.join("rc.exe"))
            .args(["/nologo", "/fo"])
            .arg(&res)
            .arg(rc)
            .status()
            .unwrap()
            .success()
    );
    println!("cargo:rustc-link-arg={}", res.display());
}

// Both subsets in the original Ion identify as DM Sans 9pt Regular. Give the
// strong face a separate family in OUT_DIR so GPUI can select it unambiguously.
fn strong_font(out: &std::path::Path) {
    fn u16_at(b: &[u8], i: usize) -> usize {
        u16::from_be_bytes(b[i..i + 2].try_into().unwrap()) as usize
    }
    fn u32_at(b: &[u8], i: usize) -> usize {
        u32::from_be_bytes(b[i..i + 4].try_into().unwrap()) as usize
    }
    fn sum(b: &[u8]) -> u32 {
        b.chunks(4).fold(0u32, |s, q| {
            let mut v = [0; 4];
            v[..q.len()].copy_from_slice(q);
            s.wrapping_add(u32::from_be_bytes(v))
        })
    }
    let mut bytes = fs::read("assets/strong.ttf").unwrap();
    let tags = (12..12 + 16 * u16_at(&bytes, 4)).step_by(16);
    let table = |tag: &[u8]| tags.clone().find(|&i| &bytes[i..i + 4] == tag).unwrap();
    let head = u32_at(&bytes, table(b"head") + 8);
    let name = table(b"name");
    let off = u32_at(&bytes, name + 8);
    let end = off + u32_at(&bytes, name + 12);
    for (before, after) in [
        ("DM Sans 9pt", "Ion Display"),
        ("DMSans9pt-Regular", "IonDisplay-Strong"),
    ] {
        let be = |s: &str| {
            s.encode_utf16()
                .flat_map(u16::to_be_bytes)
                .collect::<Vec<_>>()
        };
        let (a, b) = (be(before), be(after));
        assert_eq!(a.len(), b.len());
        for i in off..=end - a.len() {
            if bytes[i..i + a.len()] == a {
                bytes[i..i + a.len()].copy_from_slice(&b);
            }
        }
    }
    let check = sum(&bytes[off..end]);
    bytes[name + 4..name + 8].copy_from_slice(&check.to_be_bytes());
    bytes[head + 8..head + 12].fill(0);
    let adjustment = 0xb1b0afbau32.wrapping_sub(sum(&bytes));
    bytes[head + 8..head + 12].copy_from_slice(&adjustment.to_be_bytes());
    fs::write(out.join("display.ttf"), bytes).unwrap();
}
