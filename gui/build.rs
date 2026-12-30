fn main() {
    println!("cargo:rerun-if-changed=assets/elfin.ico");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }
    let mut res = winres::WindowsResource::new();
    res.set_icon("assets/elfin.ico");
    res.set("ProductName", "Elfin AI");
    res.set("ProductVersion", env!("CARGO_PKG_VERSION"));
    res.set("FileVersion", env!("CARGO_PKG_VERSION"));
    res.set("OriginalFilename", "elfin.exe");
    res.set("LegalCopyright", "Copyright 2026 Ilya Ring");
    res.set("CompanyName", "Ilya Ring");
    res.set("FileDescription", "Elfin AI");
    res.set("Comments", "ELFIN: Executive Local Framework for Intelligent Navigation. Autonomous Desktop Intelligence. Local. Private. Intelligent. Autonomous.");
    if let Err(err) = res.compile() {
        panic!("не удалось встроить иконку приложения: {err}");
    }
}
