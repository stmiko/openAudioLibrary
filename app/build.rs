//! Embed the icon and Windows version metadata. `winresource` reads file and product
//! versions from `package.version` in `Cargo.toml`. Explorer would otherwise show the
//! package name for both description and product name.
//!
//! If `build.ps1` sets the build number in `OPEN_AUDIO_LIBRARY_VERSION`, it applies instead
//! of the version from `Cargo.toml`. As a result, `Cargo.toml` remains unchanged during the
//! build.

const VERSION_VARIABLE: &str = "OPEN_AUDIO_LIBRARY_VERSION";

/// `MAJOR.MINOR.PATCH` as numbers; everything else is rejected.
fn parse_version(text: &str) -> Option<(u16, u16, u16)> {
    let mut parts = text.split('.');
    let major = parts.next()?.parse().ok()?;
    let minor = parts.next()?.parse().ok()?;
    let patch = parts.next()?.parse().ok()?;
    parts.next().is_none().then_some((major, minor, patch))
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed=Cargo.toml");
    println!("cargo:rerun-if-changed=assets/favicon.ico");
    println!("cargo:rerun-if-env-changed={VERSION_VARIABLE}");
    if std::env::var("CARGO_CFG_TARGET_OS")? == "windows" {
        let mut resource = winresource::WindowsResource::new();
        resource
            .set("FileDescription", "openAudioLibrary")
            .set("ProductName", "openAudioLibrary")
            .set_icon("assets/favicon.ico");
        if let Ok(version) = std::env::var(VERSION_VARIABLE) {
            let (major, minor, patch) = parse_version(&version).ok_or_else(|| {
                format!("{VERSION_VARIABLE} ist keine Version MAJOR.MINOR.PATCH: {version}")
            })?;
            let packed =
                (u64::from(major) << 48) | (u64::from(minor) << 32) | (u64::from(patch) << 16);
            resource
                .set("FileVersion", &version)
                .set("ProductVersion", &version)
                .set_version_info(winresource::VersionInfo::FILEVERSION, packed)
                .set_version_info(winresource::VersionInfo::PRODUCTVERSION, packed);
        }
        resource.compile()?;
    }
    Ok(())
}
