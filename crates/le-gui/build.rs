fn main() {
    // The GUI launches elevated: its own HKCU writes and the self-help service start need an
    // administrator token, so the embedded manifest asks for `requireAdministrator`. The manifest
    // keeps the Common-Controls v6 dependency Tauri's default carries for the dialog/controls.
    let attributes = tauri_build::Attributes::new().windows_attributes(
        tauri_build::WindowsAttributes::new().app_manifest(include_str!("app.manifest")),
    );
    tauri_build::try_build(attributes).expect("failed to run tauri-build");
}
