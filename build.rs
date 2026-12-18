// Embeds the pixel-art icon and version info into netmon.exe.
fn main() {
    println!("cargo:rerun-if-changed=assets/netmon.ico");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }
    let mut res = winresource::WindowsResource::new();
    res.set_icon("assets/netmon.ico");
    res.set("ProductName", "NETMON");
    res.set("FileDescription", "NETMON - WiFi data usage monitor");
    if let Err(e) = res.compile() {
        println!("cargo:warning=icon not embedded: {e}");
    }
}
