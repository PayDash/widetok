fn main() {
    println!("cargo:rerun-if-changed=assets/widetok.rc");
    println!("cargo:rerun-if-changed=assets/widetok.ico");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        embed_resource::compile(
            "assets/widetok.rc",
            embed_resource::ParamsIncludeDirs(["assets"]),
        )
        .manifest_required()
        .expect("embed Widetok icon");
    }
}
