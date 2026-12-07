/// Embeds, when the target is Windows, the file properties Explorer and antivirus tools read: company IF Soluções,
/// product Handoff, the package's `description` as the file description and the package version as the file and
/// product version. On other targets it does nothing.
fn main() {
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }
    let description = std::env::var("CARGO_PKG_DESCRIPTION").unwrap_or_default();
    winresource::WindowsResource::new()
        .set("CompanyName", "IF Soluções")
        .set("ProductName", "Handoff")
        .set("FileDescription", &description)
        .set("LegalCopyright", "© IF Soluções")
        .compile()
        .expect("embed the Windows file properties");
}
