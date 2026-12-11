//! Loads the `extensions/hello-vantheor` fixture and exercises the host.

use vhe_ext::ExtensionHost;

const MANIFEST: &str = include_str!("../extensions/hello-vantheor/manifest.json");

#[test]
fn loads_fixture_extension() {
    let mut host = ExtensionHost::new();
    let id = host
        .load(MANIFEST.as_bytes())
        .expect("fixture manifest loads");
    assert_eq!(id.len(), 32);
    assert!(id.bytes().all(|byte| (b'a'..=b'p').contains(&byte)));
    let extension = host.get(&id).expect("loaded");
    assert_eq!(extension.manifest.name, "hello-vantheor");
    assert!(extension.permissions.has_permission("storage"));
}

#[test]
fn storage_round_trip_over_json_protocol() {
    let mut host = ExtensionHost::new();
    let id = host.load(MANIFEST.as_bytes()).unwrap();

    let set = format!(
        r#"{{"extension_id":"{id}","method":"storage.local.set","params":{{"visits":1}}}}"#
    );
    let response = host.handle_request_json(&set);
    assert!(response.contains("\"ok\":true"), "response: {response}");

    let get = format!(r#"{{"extension_id":"{id}","method":"storage.local.get","params":{{}}}}"#);
    let response = host.handle_request_json(&get);
    assert!(response.contains("\"visits\""), "response: {response}");
}

#[test]
fn unimplemented_api_reports_not_supported() {
    let mut host = ExtensionHost::new();
    let id = host.load(MANIFEST.as_bytes()).unwrap();
    let query =
        format!(r#"{{"extension_id":"{id}","method":"runtime.getPlatformInfo","params":{{}}}}"#);
    let response = host.handle_request_json(&query);
    assert!(response.contains("\"ok\":false"), "response: {response}");
    assert!(response.contains("not supported"), "response: {response}");
}

#[test]
fn permission_checked_before_dispatch() {
    let mut host = ExtensionHost::new();
    let id = host.load(MANIFEST.as_bytes()).unwrap();
    let query = format!(r#"{{"extension_id":"{id}","method":"tabs.query","params":{{}}}}"#);
    let response = host.handle_request_json(&query);
    assert!(response.contains("\"ok\":false"), "response: {response}");
    assert!(
        response.contains("permission denied"),
        "response: {response}"
    );
}

#[test]
fn content_scripts_are_gated_by_host_permissions() {
    let mut host = ExtensionHost::new();
    host.load(MANIFEST.as_bytes()).unwrap();
    assert_eq!(
        host.matching_content_scripts("https://app.example.com/home")
            .len(),
        1
    );
    assert!(
        host.matching_content_scripts("https://untrusted.test/home")
            .is_empty()
    );
}

#[test]
fn cli_installs_lists_and_uninstalls_an_unpacked_extension() {
    use std::path::PathBuf;
    use std::process::Command;

    let base = std::env::temp_dir().join(format!(
        "vhe-ext-cli-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|elapsed| elapsed.as_nanos())
            .unwrap_or(0)
    ));
    let package: PathBuf = base.join("package");
    let extensions: PathBuf = base.join("extensions");
    std::fs::create_dir_all(&package).expect("package directory");
    std::fs::write(
        package.join("manifest.json"),
        br#"{"manifest_version":3,"name":"cli-demo","version":"1.0.0"}"#,
    )
    .expect("manifest is written");

    let binary = env!("CARGO_BIN_EXE_vantheor-browser");
    let install = Command::new(binary)
        .arg("--install-extension")
        .arg(&package)
        .arg("--extensions-dir")
        .arg(&extensions)
        .arg("--allow-unpacked")
        .output()
        .expect("installer runs");
    assert!(
        install.status.success(),
        "install failed: {}",
        String::from_utf8_lossy(&install.stderr)
    );
    let installed = String::from_utf8_lossy(&install.stdout).into_owned();
    assert!(installed.contains("installed"), "stdout: {installed}");

    let list = Command::new(binary)
        .arg("--list-extensions")
        .arg("--extensions-dir")
        .arg(&extensions)
        .output()
        .expect("lister runs");
    assert!(list.status.success());
    let listing = String::from_utf8_lossy(&list.stdout).into_owned();
    let mut fields = listing.split_whitespace();
    let id = fields.next().expect("installed id").to_owned();
    assert_eq!(fields.next(), Some("1.0.0"));
    assert_eq!(fields.next(), Some("unpacked"));

    let uninstall = Command::new(binary)
        .arg("--uninstall-extension")
        .arg(&id)
        .arg("--extensions-dir")
        .arg(&extensions)
        .output()
        .expect("uninstaller runs");
    assert!(uninstall.status.success());
    assert!(String::from_utf8_lossy(&uninstall.stdout).contains("removed"));

    std::fs::remove_dir_all(&base).ok();
}
