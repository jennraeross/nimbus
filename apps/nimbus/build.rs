//! Embeds the icon and version data in the Windows binaries.

fn main() {
    println!("cargo:rerun-if-changed=../../packaging/windows/nimbus.rc");
    println!("cargo:rerun-if-changed=../../assets/Nimbus.ico");

    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }

    let version = std::env::var("CARGO_PKG_VERSION").unwrap_or_default();
    let mut parts = version.split(['.', '-', '+']);
    let mut next = || -> u16 {
        parts
            .next()
            .and_then(|part| part.parse::<u16>().ok())
            .unwrap_or(0)
    };
    let version_number = format!("{},{},{},0", next(), next(), next());

    let result = embed_resource::compile(
        "../../packaging/windows/nimbus.rc",
        [format!("NIMBUS_VERSION={version_number}")],
    )
    .manifest_optional();
    if let Err(err) = result {
        panic!("could not embed Windows resources: {err:?}");
    }
}
