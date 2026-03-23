fn main() {
    if std::env::var("CARGO_CFG_TARGET_OS").unwrap_or_default() == "windows" {
        let mut res = winres::WindowsResource::new();
        res.set_manifest_file("app.manifest");
        res.set_icon("app.ico"); // <--- ADD THIS LINE
        res.compile().expect("winres failed to embed manifest");
    }
}