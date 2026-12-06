// Compiles res/acriby-switch.rc (icon, manifest, and version information from Cargo.toml) with
// the Windows SDK's rc.exe and links it into the tray app. Without rc.exe on PATH (load
// scripts/env.ps1) the build continues without them, and such a build can't be updated.
use std::path::PathBuf;
use std::process::Command;

fn main() {
    for f in ["res/acriby-switch.rc", "res/acriby-switch.ico", "res/app.manifest", "Cargo.toml"] {
        println!("cargo:rerun-if-changed={f}");
    }
    // The DLLs the app links to load from System32 only, never from the folder it was downloaded to.
    println!("cargo:rustc-link-arg-bin=acriby-switch=/DEPENDENTLOADFLAG:0x800");
    let out_dir = PathBuf::from(std::env::var("OUT_DIR").expect("OUT_DIR"));
    let version = std::env::var("CARGO_PKG_VERSION").expect("CARGO_PKG_VERSION");
    let parts: Vec<u16> = version.split('.').map(|p| p.parse().expect("MAJOR.MINOR.PATCH")).collect();
    let [major, minor, patch] = parts[..] else { panic!("the version must be MAJOR.MINOR.PATCH") };
    let info = format!(
        r#"1 VERSIONINFO
FILEVERSION {major},{minor},{patch},0
PRODUCTVERSION {major},{minor},{patch},0
FILEFLAGSMASK 0x3fL
FILEFLAGS 0x0L
FILEOS 0x40004L
FILETYPE 0x1L
FILESUBTYPE 0x0L
BEGIN
    BLOCK "StringFileInfo"
    BEGIN
        BLOCK "040904b0"
        BEGIN
            VALUE "FileDescription", "Acriby Switch"
            VALUE "FileVersion", "{version}"
            VALUE "InternalName", "acriby-switch"
            VALUE "OriginalFilename", "acriby-switch.exe"
            VALUE "ProductName", "Acriby Switch"
            VALUE "ProductVersion", "{version}"
        END
    END
    BLOCK "VarFileInfo"
    BEGIN
        VALUE "Translation", 0x409, 1200
    END
END
"#
    );
    std::fs::write(out_dir.join("version.rc"), info).expect("write version.rc");
    let out = out_dir.join("acriby-switch.res");
    let ok = Command::new("rc.exe")
        .args(["/nologo", "/i"])
        .arg(&out_dir)
        .arg("/fo")
        .arg(&out)
        .arg("res/acriby-switch.rc")
        .status()
        .map(|s| s.success())
        .unwrap_or(false);
    if ok {
        println!("cargo:rustc-link-arg-bin=acriby-switch={}", out.display());
    } else {
        println!(
            "cargo:warning=rc.exe not found or failed: acriby-switch.exe is built without its icon and manifest"
        );
    }
}
