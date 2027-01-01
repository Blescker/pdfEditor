fn main() {
    println!("cargo:rerun-if-changed=assets/icono-app/icono.ico");

    if std::env::var_os("CARGO_CFG_WINDOWS").is_some() {
        let mut res = winresource::WindowsResource::new();
        res.set_icon("assets/icono-app/icono.ico");
        res.set("ProductName", "Editor PDF");
        res.set("FileDescription", "Editor PDF");
        if let Err(err) = res.compile() {
            println!("cargo:warning=No se pudo incrustar el icono en el .exe: {err}");
        }
    }
}
