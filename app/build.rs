//! Bettet Symbol und Versionsangaben in die Windows-EXE ein. Datei- und
//! Produktversion übernimmt `winresource` aus `package.version` in
//! `Cargo.toml`; Beschreibung und Produktname stünden sonst nur als
//! Paketname im Explorer unter Eigenschaften → Details.

fn main() -> Result<(), Box<dyn std::error::Error>> {
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed=Cargo.toml");
    println!("cargo:rerun-if-changed=assets/favicon.ico");
    if std::env::var("CARGO_CFG_TARGET_OS")? == "windows" {
        winresource::WindowsResource::new()
            .set("FileDescription", "openAudioLibrary")
            .set("ProductName", "openAudioLibrary")
            .set_icon("assets/favicon.ico")
            .compile()?;
    }
    Ok(())
}
