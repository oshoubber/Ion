use std::{env, fs, path::PathBuf, process::Command};
fn main() {
    println!("cargo:rerun-if-changed=src/lightfall.hlsl");
    println!("cargo:rerun-if-changed=assets/rocket.ico");
    println!("cargo:rerun-if-changed=assets/notices.txt");
    let out = PathBuf::from(env::var_os("OUT_DIR").unwrap());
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
