fn main() {
    println!("cargo:rerun-if-changed=assets/muntin.ico");
    println!("cargo:rerun-if-changed=build.rs");

    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        let pkg_ver = env!("CARGO_PKG_VERSION");
        let win_ver = format!("{pkg_ver}.0");
        let manifest = format!(
            r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<assembly xmlns="urn:schemas-microsoft-com:asm.v1" manifestVersion="1.0" xmlns:asmv3="urn:schemas-microsoft-com:asm.v3">
  <assemblyIdentity version="{win_ver}" processorArchitecture="*" name="Muntin.DesktopOrganizer" type="win32"/>
  <description>Muntin - Lightweight Windows 11 Desktop Organizer</description>
  <trustInfo xmlns="urn:schemas-microsoft-com:asm.v3">
    <security>
      <requestedPrivileges>
        <requestedExecutionLevel level="asInvoker" uiAccess="false"/>
      </requestedPrivileges>
    </security>
  </trustInfo>
  <compatibility xmlns="urn:schemas-microsoft-com:compatibility.v1">
    <application>
      <supportedOS Id="{{8e0f7a12-bfb3-4fe8-b9a5-48fd50a15a9a}}"/>
    </application>
  </compatibility>
  <asmv3:application>
    <asmv3:windowsSettings>
      <dpiAware xmlns="http://schemas.microsoft.com/SMI/2005/WindowsSettings">true/pm</dpiAware>
      <dpiAwareness xmlns="http://schemas.microsoft.com/SMI/2016/WindowsSettings">PerMonitorV2</dpiAwareness>
      <longPathAware xmlns="http://schemas.microsoft.com/SMI/2016/WindowsSettings">true</longPathAware>
    </asmv3:windowsSettings>
  </asmv3:application>
</assembly>"#
        );

        let mut res = winresource::WindowsResource::new();
        res.set_manifest(&manifest);
        res.set("ProductName", "Muntin");
        res.set(
            "FileDescription",
            "Muntin — Lightweight Windows 11 Desktop Organizer",
        );
        res.set("CompanyName", "Muntin (d1same)");
        res.set("OriginalFilename", "muntin.exe");
        res.set("InternalName", "muntin");
        res.set("LegalCopyright", "Copyright (c) 2026 Muntin Contributors");
        res.set("FileVersion", &win_ver);
        res.set("ProductVersion", &win_ver);
        assert!(
            std::path::Path::new("assets/muntin.ico").exists(),
            "assets/muntin.ico is missing; run scripts/build-brand-assets.ps1 first"
        );
        res.set_icon("assets/muntin.ico");

        // Fail closed if RT_MANIFEST / icon embedding fails so release builds never ship without `asInvoker`.
        res.compile()
            .expect("winresource failed to embed Windows manifest and icon");
    }
}
