#[cfg(windows)]
mod build_icon;

fn main() {
    println!("cargo:rerun-if-changed=build_icon.rs");
    println!("cargo:rerun-if-changed=../../../assets/toy-icon.png");
    #[cfg(windows)]
    {
        if std::env::var_os("CARGO_CFG_WINDOWS").is_none() {
            return;
        }

        // exe 图标与托盘/标题栏共用 assets/toy-icon.png；素材缺失时退回内置几何图标。
        let ico = std::fs::read(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../../assets/toy-icon.png"
        ))
        .ok()
        .and_then(|png| build_icon::ico_from_png(&png))
        .unwrap_or_else(build_icon::generate_ico);
        let path = std::path::PathBuf::from(std::env::var_os("OUT_DIR").unwrap()).join("toy.ico");
        std::fs::write(&path, ico).expect("write generated Windows icon");
        winresource::WindowsResource::new()
            .set_icon(path.to_str().expect("icon path is UTF-8"))
            .set("FileDescription", "Toy")
            .set("ProductName", "Toy")
            .set("FileVersion", &std::env::var("CARGO_PKG_VERSION").unwrap())
            .set(
                "ProductVersion",
                &std::env::var("CARGO_PKG_VERSION").unwrap(),
            )
            .compile()
            .expect("compile Windows application resources");
    }
}
