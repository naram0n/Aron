fn main() {
    let mut resource = winresource::WindowsResource::new();
    resource
        .set_icon("assets/icon.ico")
        .set("ProductName", "Bassed")
        .set("FileDescription", "Bassed");
    if let Err(e) = resource.compile() {
        println!("cargo::warning=No icon in the program: {e}");
    }
    // Asks Windows for the modern version of its controls, which MilkPanel can draw dark.
    println!("cargo::rustc-link-arg-bins=/MANIFEST:EMBED");
    println!(
        "cargo::rustc-link-arg-bins=/MANIFESTDEPENDENCY:type='win32' name='Microsoft.Windows.Common-Controls' \
         version='6.0.0.0' processorArchitecture='*' publicKeyToken='6595b64144ccf1df' language='*'"
    );
}
