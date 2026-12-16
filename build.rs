//! Gives the programs winplace's icon and version details. Needs the Windows
//! SDK's resource compiler; without it the programs build without them.

#[path = "src/icon.rs"]
mod icon;

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    // The manifest is linked in as a resource; the linker must not add its own.
    println!("cargo:rustc-link-arg=/MANIFEST:NO");
    println!("cargo:rerun-if-changed=src/icon.rs");
    let out = std::path::PathBuf::from(std::env::var("OUT_DIR").unwrap());
    let ico = out.join("winplace.ico");
    std::fs::write(&ico, icon::ico(&[16, 20, 24, 32, 40, 48, 64, 128])).unwrap();

    let v = env!("CARGO_PKG_VERSION");
    let n: Vec<&str> = v.split('.').chain(["0", "0", "0"]).take(4).collect();
    let n = n.join(",");
    // Says the programs are written for Windows 10 and 11 and run as the
    // user. Without it Windows treats them as old programs: it guesses
    // winplace-menu is an installer, and when it exits without installing
    // (the user said No) the Program Compatibility Assistant asks whether
    // it ran correctly.
    let manifest = out.join("winplace.manifest");
    std::fs::write(
        &manifest,
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<assembly xmlns="urn:schemas-microsoft-com:asm.v1" manifestVersion="1.0">
  <trustInfo xmlns="urn:schemas-microsoft-com:asm.v3">
    <security>
      <requestedPrivileges>
        <requestedExecutionLevel level="asInvoker" uiAccess="false"/>
      </requestedPrivileges>
    </security>
  </trustInfo>
  <compatibility xmlns="urn:schemas-microsoft-com:compatibility.v1">
    <application>
      <supportedOS Id="{8e0f7a12-bfb3-4fe8-b9a5-48fd50a15a9a}"/>
    </application>
  </compatibility>
</assembly>
"#,
    )
    .unwrap();

    let rc = format!(
        r#"1 24 "{manifest}"
1 ICON "{ico}"
1 VERSIONINFO
FILEVERSION {n}
PRODUCTVERSION {n}
BEGIN
  BLOCK "StringFileInfo"
  BEGIN
    BLOCK "040904b0"
    BEGIN
      VALUE "FileDescription", "winplace"
      VALUE "ProductName", "winplace"
      VALUE "FileVersion", "{v}"
      VALUE "ProductVersion", "{v}"
    END
  END
  BLOCK "VarFileInfo"
  BEGIN
    VALUE "Translation", 0x409, 1200
  END
END
"#,
        ico = ico.display().to_string().replace('\\', "\\\\"),
        manifest = manifest.display().to_string().replace('\\', "\\\\"),
    );
    let rc_path = out.join("winplace.rc");
    std::fs::write(&rc_path, rc).unwrap();
    if let Err(e) = embed_resource::compile(&rc_path, embed_resource::NONE).manifest_optional() {
        println!("cargo:warning=no icon or version details: {e}");
    }
}
