fn main() {
    let mut resource = winresource::WindowsResource::new();
    resource.set_icon("assets/icon.ico").set("ProductName", "Aron").set("FileDescription", "Aron");
    if let Err(e) = resource.compile() {
        println!("cargo::warning=No icon in the program: {e}");
    }
}
