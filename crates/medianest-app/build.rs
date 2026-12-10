//! On Windows, gives the program its icon and a manifest: paths longer than
//! 260 characters, sharp text on every monitor, and UTF-8 everywhere. With
//! the `lib-folder` feature the manifest also names the `lib` folder as an
//! assembly, so Windows loads the DLLs listed in its `lib.manifest` from
//! there.

use std::error::Error;
use std::path::Path;

const SIZES: [u32; 6] = [16, 24, 32, 48, 64, 256];

const MANIFEST: &str = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<assembly xmlns="urn:schemas-microsoft-com:asm.v1" manifestVersion="1.0">
  <assemblyIdentity type="win32" name="MediaNest" version="1.0.0.0"/>
  <compatibility xmlns="urn:schemas-microsoft-com:compatibility.v1">
    <application>
      <supportedOS Id="{8e0f7a12-bfb3-4fe8-b9a5-48fd50a15a9a}"/>
    </application>
  </compatibility>
  <application xmlns="urn:schemas-microsoft-com:asm.v3">
    <windowsSettings>
      <longPathAware xmlns="http://schemas.microsoft.com/SMI/2016/WindowsSettings">true</longPathAware>
      <dpiAwareness xmlns="http://schemas.microsoft.com/SMI/2016/WindowsSettings">PerMonitorV2</dpiAwareness>
      <activeCodePage xmlns="http://schemas.microsoft.com/SMI/2019/WindowsSettings">UTF-8</activeCodePage>
    </windowsSettings>
  </application>
  <dependency>
    <dependentAssembly>
      <assemblyIdentity type="win32" name="Microsoft.Windows.Common-Controls" version="6.0.0.0"
        processorArchitecture="*" publicKeyToken="6595b64144ccf1df" language="*"/>
    </dependentAssembly>
  </dependency>
{lib}</assembly>
"#;

/// The `lib` folder as a private assembly; `scripts/package-windows.ps1`
/// writes its manifest with the same identity.
const LIB_DEPENDENCY: &str = r#"  <dependency>
    <dependentAssembly>
      <assemblyIdentity type="win32" name="lib" version="1.0.0.0" processorArchitecture="amd64"/>
    </dependentAssembly>
  </dependency>
"#;

fn main() -> Result<(), Box<dyn Error>> {
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed=../../data/icons/medianest.svg");
    if std::env::var("CARGO_CFG_TARGET_OS")? != "windows" {
        return Ok(());
    }
    let lib = if std::env::var_os("CARGO_FEATURE_LIB_FOLDER").is_some() {
        LIB_DEPENDENCY
    } else {
        ""
    };
    let out = std::env::var("OUT_DIR")?;
    let icon = Path::new(&out).join("medianest.ico");
    write_icon(Path::new("../../data/icons/medianest.svg"), &icon)?;
    let mut resource = winresource::WindowsResource::new();
    resource
        .set_icon(&icon.to_string_lossy())
        .set_manifest(&MANIFEST.replace("{lib}", lib))
        .set("FileDescription", "MediaNest")
        .set("ProductName", "MediaNest");
    resource.compile()?;
    Ok(())
}

/// Draws the SVG icon at each size Windows asks for, into one ICO file.
fn write_icon(svg: &Path, ico: &Path) -> Result<(), Box<dyn Error>> {
    let tree = resvg::usvg::Tree::from_data(&std::fs::read(svg)?, &Default::default())?;
    let mut directory = ico::IconDir::new(ico::ResourceType::Icon);
    for size in SIZES {
        let mut pixmap = resvg::tiny_skia::Pixmap::new(size, size).ok_or("empty icon size")?;
        #[allow(clippy::cast_precision_loss)]
        let scale = size as f32 / tree.size().width().max(tree.size().height());
        resvg::render(
            &tree,
            resvg::tiny_skia::Transform::from_scale(scale, scale),
            &mut pixmap.as_mut(),
        );
        let rgba = pixmap
            .pixels()
            .iter()
            .flat_map(|pixel| {
                let color = pixel.demultiply();
                [color.red(), color.green(), color.blue(), color.alpha()]
            })
            .collect();
        let image = ico::IconImage::from_rgba_data(size, size, rgba);
        directory.add_entry(ico::IconDirEntry::encode(&image)?);
    }
    directory.write(std::fs::File::create(ico)?)?;
    Ok(())
}
