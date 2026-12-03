fn main() {
    // Icon, version details and the manifest (per-monitor DPI, modern controls) for the .exe.
    #[cfg(windows)]
    {
        println!("cargo:rerun-if-changed=assets/app.rc");
        println!("cargo:rerun-if-changed=assets/app.manifest");
        embed_resource::compile("assets/app.rc", embed_resource::NONE)
            .manifest_optional()
            .expect("embed the icon and manifest");
    }
}
