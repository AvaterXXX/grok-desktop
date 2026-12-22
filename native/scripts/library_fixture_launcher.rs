//! GUI-only launcher for the two isolated page comparison fixtures.
//! Compile twice (`--cfg reference` for Electron); never launches a terminal.
#![windows_subsystem = "windows"]
fn main() {
    let executable = std::env::current_exe().expect("launcher path");
    let root = executable.ancestors().nth(4).expect("workspace root");
    let mode = if cfg!(reference) { "reference" } else { "native" };
    let fixture = executable.parent().unwrap().join(mode);
    for dir in [fixture.join("temp"), fixture.join("localappdata")] { std::fs::create_dir_all(dir).expect("fixture directory"); }
    let program = if cfg!(reference) { root.join("node_modules/electron/dist/electron.exe") }
        else { root.join("native/target/debug/grok-native.exe") };
    let mut command = std::process::Command::new(program);
    use std::os::windows::process::CommandExt;
    command.creation_flags(0x08000000); // Hide the debug console, while GPUI owns its visible window.
    if cfg!(reference) { command.arg(root.join("native/scripts/library-ui-fixture.cjs")).arg("--reference"); }
    command.current_dir(&fixture).env_remove("ELECTRON_RUN_AS_NODE")
        .env("GROK_HOME", fixture.join("grok-home")).env("APPDATA", fixture.join("appdata"))
        .env("USERPROFILE", fixture.join("user")).env("HOME", fixture.join("user"))
        .env("TMP", fixture.join("temp")).env("TEMP", fixture.join("temp")).env("LOCALAPPDATA", fixture.join("localappdata"))
        .env("GROK_CLI", fixture.join("fake-grok.cmd"));
    let stdout = std::fs::File::create(fixture.join("launch-stdout.log")).unwrap();
    let stderr = std::fs::File::create(fixture.join("launch-stderr.log")).unwrap();
    match command.stdout(stdout).stderr(stderr).spawn() {
        Ok(mut child) => {
            let _ = std::fs::write(fixture.join("launch-pid.txt"), child.id().to_string());
            let status = child.wait();
            let _ = std::fs::write(fixture.join("launch-exit.txt"), format!("{status:?}"));
        }
        Err(error) => { let _ = std::fs::write(fixture.join("launch-error.txt"), error.to_string()); }
    }
}
