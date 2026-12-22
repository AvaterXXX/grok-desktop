fn main() {
    println!("cargo:rerun-if-changed=../../../package.json");
    println!("cargo:rerun-if-changed=../../../assets/icon.ico");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") { return; }
    let manifest = std::path::PathBuf::from(std::env::var_os("CARGO_MANIFEST_DIR").unwrap());
    let root = manifest.join("../../..").canonicalize().unwrap();
    let package: serde_json::Value = serde_json::from_slice(&std::fs::read(root.join("package.json")).unwrap()).unwrap();
    let version = package["version"].as_str().expect("product version");
    let parts = version.split('.').take(3).map(|part| part.parse::<u16>().expect("numeric version")).collect::<Vec<_>>();
    assert_eq!(parts.len(), 3);
    let numbers = format!("{},{},{},0", parts[0], parts[1], parts[2]);
    let icon = root.join("assets/icon.ico").display().to_string().replace('\\', "/").trim_start_matches("//?/").to_string();
    let resource = format!(r#"
#include <windows.h>
1 ICON "{icon}"
1 VERSIONINFO
FILEVERSION {numbers}
PRODUCTVERSION {numbers}
FILEFLAGSMASK 0x3fL
FILEFLAGS 0
FILEOS VOS_NT_WINDOWS32
FILETYPE VFT_APP
FILESUBTYPE 0
BEGIN
  BLOCK "StringFileInfo"
  BEGIN
    BLOCK "040904b0"
    BEGIN
      VALUE "FileDescription", "Grok Desktop\0"
      VALUE "FileVersion", "{version}\0"
      VALUE "ProductName", "Grok Desktop\0"
      VALUE "ProductVersion", "{version}\0"
      VALUE "InternalName", "grok-native\0"
      VALUE "OriginalFilename", "grok-native.exe\0"
    END
  END
  BLOCK "VarFileInfo"
  BEGIN
    VALUE "Translation", 0x409, 1200
  END
END
"#);
    let file = std::path::PathBuf::from(std::env::var_os("OUT_DIR").unwrap()).join("grok-native.rc");
    std::fs::write(&file, resource).unwrap();
    embed_resource::compile(file, embed_resource::NONE).manifest_required().expect("Windows application resources");
}
