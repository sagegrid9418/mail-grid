fn main() {
    #[cfg(target_os = "macos")]
    {
        println!("cargo:rerun-if-changed=src/macos_native.m");
        cc::Build::new()
            .file("src/macos_native.m")
            .flag("-fobjc-arc")
            .compile("mailgrid_macos_native");
        println!("cargo:rustc-link-lib=framework=Foundation");
        println!("cargo:rustc-link-lib=framework=AppKit");
        println!("cargo:rustc-link-lib=framework=UserNotifications");
        println!("cargo:rustc-link-lib=framework=ServiceManagement");
    }

    tauri_build::build()
}
