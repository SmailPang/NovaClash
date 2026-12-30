fn main() {
    #[cfg(target_os = "windows")]
    {
        let service_resource = std::path::Path::new("resources/novaclash-service.exe");
        if !service_resource.exists() {
            let _ = std::fs::create_dir_all("resources");
            let _ = std::fs::write(service_resource, []);
        }
        let windows = tauri_build::WindowsAttributes::new().app_manifest(
            r#"
<assembly xmlns="urn:schemas-microsoft-com:asm.v1" manifestVersion="1.0">
  <dependency>
    <dependentAssembly>
      <assemblyIdentity
        type="win32"
        name="Microsoft.Windows.Common-Controls"
        version="6.0.0.0"
        processorArchitecture="*"
        publicKeyToken="6595b64144ccf1df"
        language="*"
      />
    </dependentAssembly>
  </dependency>
  <trustInfo xmlns="urn:schemas-microsoft-com:asm.v3">
    <security>
      <requestedPrivileges>
        <requestedExecutionLevel level="asInvoker" uiAccess="false" />
      </requestedPrivileges>
    </security>
  </trustInfo>
</assembly>
"#,
        );
        tauri_build::try_build(tauri_build::Attributes::new().windows_attributes(windows))
            .expect("failed to run tauri-build");
    }

    #[cfg(not(target_os = "windows"))]
    {
        #[cfg(target_os = "macos")]
        {
            let service_resource = std::path::Path::new("resources/novaclash-service");
            if !service_resource.exists() {
                let _ = std::fs::create_dir_all("resources");
                let _ = std::fs::write(service_resource, []);
            }
        }
        tauri_build::build();
    }
}
