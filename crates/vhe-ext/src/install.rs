//! Extension package installation, integrity digests and signature checks.
//!
//! A package is a directory containing `manifest.json` plus the extension's
//! files. Packages may ship `META-INF/signature` (hex public key and hex
//! Ed25519 signature over the canonical package digest) and
//! `META-INF/trusted-keys` is supplied by the caller through the trusted
//! key list. Unsigned packages are accepted only when the caller allows
//! unpacked (developer mode) installs.
//!
//! The canonical digest is SHA-256 over the file table rendered as
//! `"{relative path}\t{sha256 hex}\n"` lines sorted by path. `META-INF/*`
//! files are never part of the table or the digest.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use crate::id::sha256;
use crate::manifest::Manifest;

const MAX_FILES: usize = 512;
const MAX_BYTES: u64 = 8 * 1024 * 1024;
const SIGNATURE_PATH: &str = "META-INF/signature";
const LEDGER_FILE: &str = "installed.tsv";
const TEMP_PREFIX: &str = ".tmp-";

static TEMP_COUNTER: AtomicU64 = AtomicU64::new(0);

/// A validated package staged in memory.
#[derive(Clone, Debug)]
pub struct Package {
    pub manifest: Manifest,
    pub manifest_bytes: Vec<u8>,
    pub files: Vec<(String, Vec<u8>)>,
    /// Hex SHA-256 over the canonical file table.
    pub digest: String,
    pub signature: Option<SignatureInfo>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SignatureInfo {
    pub public_key: [u8; 32],
    pub signature: [u8; 64],
    pub trusted: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum InstallError {
    Io(String),
    Manifest(String),
    TooLarge(String),
    UnsafePath(String),
    SignatureMissing,
    SignatureInvalid,
    UntrustedKey,
    Duplicate(String),
    VersionConflict(String),
}

impl std::fmt::Display for InstallError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            InstallError::Io(message) => write!(formatter, "io error: {message}"),
            InstallError::Manifest(message) => write!(formatter, "manifest error: {message}"),
            InstallError::TooLarge(message) => write!(formatter, "package too large: {message}"),
            InstallError::UnsafePath(path) => write!(formatter, "unsafe package path: {path}"),
            InstallError::SignatureMissing => write!(formatter, "package signature is required"),
            InstallError::SignatureInvalid => write!(formatter, "package signature is invalid"),
            InstallError::UntrustedKey => write!(formatter, "signing key is not trusted"),
            InstallError::Duplicate(message) => {
                write!(formatter, "duplicate package entry: {message}")
            }
            InstallError::VersionConflict(message) => {
                write!(formatter, "version conflict: {message}")
            }
        }
    }
}

impl std::error::Error for InstallError {}

/// Caller-controlled install policy.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct InstallOptions {
    /// Accept packages without `META-INF/signature` (developer mode).
    pub allow_unpacked: bool,
}

/// One extension version present under the extensions root.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct InstalledExtension {
    pub id: String,
    pub version: String,
    pub digest: String,
    pub signed: bool,
    pub path: PathBuf,
}

struct FileEntry {
    relative: String,
    bytes: Vec<u8>,
    meta_inf: bool,
}

fn io_error(error: std::io::Error) -> InstallError {
    InstallError::Io(error.to_string())
}

fn is_meta_inf(relative: &str) -> bool {
    relative == "META-INF" || relative.starts_with("META-INF/")
}

/// Reads and validates a package directory.
pub fn read_package(root: &Path) -> Result<Package, InstallError> {
    let entries = collect_files(root, Some((MAX_FILES, MAX_BYTES)))?;

    let manifest_entry = entries
        .iter()
        .find(|entry| entry.relative == "manifest.json")
        .ok_or_else(|| InstallError::Manifest("package is missing manifest.json".to_owned()))?;
    let manifest = Manifest::from_slice(&manifest_entry.bytes)
        .map_err(|error| InstallError::Manifest(error.message))?;
    let manifest_bytes = manifest_entry.bytes.clone();

    let files: Vec<(String, Vec<u8>)> = entries
        .iter()
        .filter(|entry| !entry.meta_inf)
        .map(|entry| (entry.relative.clone(), entry.bytes.clone()))
        .collect();
    let digest = canonical_digest(&files);

    let signature = match entries
        .iter()
        .find(|entry| entry.relative == SIGNATURE_PATH)
    {
        Some(entry) => {
            let info = parse_signature(&entry.bytes)?;
            let digest_bytes = fixed_hex::<32>(&digest)?;
            if !vantheor_ed25519::verify(&info.public_key, &digest_bytes, &info.signature) {
                return Err(InstallError::SignatureInvalid);
            }
            Some(info)
        }
        None => None,
    };

    Ok(Package {
        manifest,
        manifest_bytes,
        files,
        digest,
        signature,
    })
}

/// Installs a validated package under `<extensions_root>/<id>/<version>/`.
///
/// The version directory is materialised in a temporary sibling directory and
/// then renamed into place, so a failed install never leaves a partial
/// extension behind.
pub fn install(
    package: &Package,
    extensions_root: &Path,
    trusted_keys: &[[u8; 32]],
    options: InstallOptions,
) -> Result<InstalledExtension, InstallError> {
    let signed = match &package.signature {
        Some(signature) => {
            if !trusted_keys.iter().any(|key| key == &signature.public_key) {
                return Err(InstallError::UntrustedKey);
            }
            let digest = fixed_hex::<32>(&package.digest)?;
            if !vantheor_ed25519::verify(&signature.public_key, &digest, &signature.signature) {
                return Err(InstallError::SignatureInvalid);
            }
            true
        }
        None => {
            if !options.allow_unpacked {
                return Err(InstallError::SignatureMissing);
            }
            false
        }
    };

    let id = package.manifest.extension_id();
    if !crate::id::is_valid_extension_id(&id) {
        return Err(InstallError::Manifest(format!(
            "derived extension id '{id}' is not valid"
        )));
    }
    let version = package.manifest.version.clone();
    if !is_valid_version(&version) {
        return Err(InstallError::Manifest(format!(
            "version '{version}' is not dotted numeric"
        )));
    }
    for (existing_version, _) in installed_versions(extensions_root, &id)? {
        if compare_versions(&existing_version, &version).is_some_and(|order| order >= 0) {
            return Err(InstallError::VersionConflict(format!(
                "{existing_version} is already installed (requested {version})"
            )));
        }
    }

    let id_root = extensions_root.join(&id);
    fs::create_dir_all(&id_root).map_err(io_error)?;
    let destination = id_root.join(&version);
    if destination.exists() {
        return Err(InstallError::VersionConflict(format!(
            "{version} is already installed"
        )));
    }

    let temp = unique_temp_dir(&id_root);
    let result = write_installed_files(package, &temp)
        .and_then(|()| fs::rename(&temp, &destination).map_err(io_error));
    if let Err(error) = result {
        fs::remove_dir_all(&temp).ok();
        return Err(error);
    }

    let installed = InstalledExtension {
        id,
        version,
        digest: package.digest.clone(),
        signed,
        path: destination,
    };
    // The ledger is a convenience index; directory scanning remains the
    // source of truth, so a ledger write failure must not undo the install.
    rewrite_ledger(extensions_root).ok();
    Ok(installed)
}

/// Removes every installed version of `id`, returning whether anything existed.
pub fn uninstall(extensions_root: &Path, id: &str) -> Result<bool, InstallError> {
    if !crate::id::is_valid_extension_id(id) {
        return Err(InstallError::UnsafePath(id.to_owned()));
    }
    let path = extensions_root.join(id);
    if !path.exists() {
        return Ok(false);
    }
    fs::remove_dir_all(&path).map_err(io_error)?;
    rewrite_ledger(extensions_root).ok();
    Ok(true)
}

/// Scans the extensions root and returns every version of `id`, newest last,
/// or `None` when `id` is not installed at all.
///
/// An update check compares against the returned entry's `version`.
pub fn latest_installed(
    extensions_root: &Path,
    id: &str,
) -> Result<Option<InstalledExtension>, InstallError> {
    if !crate::id::is_valid_extension_id(id) {
        return Err(InstallError::UnsafePath(id.to_owned()));
    }
    let mut newest: Option<InstalledExtension> = None;
    for entry in list_installed(extensions_root)? {
        if entry.id != id {
            continue;
        }
        let replaces = match &newest {
            Some(current) => compare_versions(&entry.version, &current.version) == Some(1),
            None => true,
        };
        if replaces {
            newest = Some(entry);
        }
    }
    Ok(newest)
}

/// Returns the installed entry when `candidate_version` is newer than it.
///
/// `Ok(None)` means either nothing is installed (a fresh install rather than an
/// update) or the candidate is not newer. An invalid candidate is an error.
pub fn available_update(
    extensions_root: &Path,
    id: &str,
    candidate_version: &str,
) -> Result<Option<InstalledExtension>, InstallError> {
    if !is_valid_version(candidate_version) {
        return Err(InstallError::Manifest(format!(
            "version '{candidate_version}' is not dotted numeric"
        )));
    }
    let Some(current) = latest_installed(extensions_root, id)? else {
        return Ok(None);
    };
    match compare_versions(candidate_version, &current.version) {
        Some(order) if order > 0 => Ok(Some(current)),
        _ => Ok(None),
    }
}

/// Scans the extensions root and returns every parseable installed version.
pub fn list_installed(extensions_root: &Path) -> Result<Vec<InstalledExtension>, InstallError> {
    let mut installed = Vec::new();
    if !extensions_root.exists() {
        return Ok(installed);
    }
    for id_entry in fs::read_dir(extensions_root).map_err(io_error)? {
        let id_entry = id_entry.map_err(io_error)?;
        if !id_entry.file_type().map_err(io_error)?.is_dir() {
            continue;
        }
        let Some(id) = id_entry.file_name().to_str().map(str::to_owned) else {
            continue;
        };
        if !crate::id::is_valid_extension_id(&id) {
            continue;
        }
        for version_entry in fs::read_dir(id_entry.path()).map_err(io_error)? {
            let version_entry = version_entry.map_err(io_error)?;
            if !version_entry.file_type().map_err(io_error)?.is_dir() {
                continue;
            }
            let Some(version) = version_entry.file_name().to_str().map(str::to_owned) else {
                continue;
            };
            if !is_valid_version(&version) {
                continue;
            }
            let path = version_entry.path();
            let Ok(entries) = collect_files(&path, None) else {
                continue;
            };
            let signed = entries.iter().any(|entry| entry.relative == SIGNATURE_PATH);
            let files: Vec<(String, Vec<u8>)> = entries
                .into_iter()
                .filter(|entry| !entry.meta_inf)
                .map(|entry| (entry.relative, entry.bytes))
                .collect();
            installed.push(InstalledExtension {
                id: id.clone(),
                version,
                digest: canonical_digest(&files),
                signed,
                path,
            });
        }
    }
    installed.sort_by(|left, right| {
        left.id
            .cmp(&right.id)
            .then_with(|| match compare_versions(&left.version, &right.version) {
                Some(order) if order < 0 => std::cmp::Ordering::Less,
                Some(order) if order > 0 => std::cmp::Ordering::Greater,
                Some(_) => std::cmp::Ordering::Equal,
                None => left.version.cmp(&right.version),
            })
    });
    Ok(installed)
}

fn write_installed_files(package: &Package, temp: &Path) -> Result<(), InstallError> {
    fs::create_dir_all(temp).map_err(io_error)?;
    for (relative, bytes) in &package.files {
        validate_relative(relative)?;
        let path = join_relative(temp, relative);
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).map_err(io_error)?;
        }
        fs::write(&path, bytes).map_err(io_error)?;
    }
    if let Some(signature) = &package.signature {
        let path = join_relative(temp, SIGNATURE_PATH);
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).map_err(io_error)?;
        }
        let text = format!(
            "{}\n{}\n",
            hex_bytes(&signature.public_key),
            hex_bytes(&signature.signature)
        );
        fs::write(path, text).map_err(io_error)?;
    }
    Ok(())
}

fn rewrite_ledger(extensions_root: &Path) -> Result<(), InstallError> {
    let installed = list_installed(extensions_root)?;
    let mut text = String::new();
    for entry in &installed {
        text.push_str(&format!(
            "{}\t{}\t{}\t{}\n",
            entry.id, entry.version, entry.digest, entry.signed
        ));
    }
    fs::write(extensions_root.join(LEDGER_FILE), text).map_err(io_error)
}

/// Returns the dotted versions present for `id` under the extensions root.
fn installed_versions(
    extensions_root: &Path,
    id: &str,
) -> Result<Vec<(String, PathBuf)>, InstallError> {
    let mut versions = Vec::new();
    let id_root = extensions_root.join(id);
    if !id_root.exists() {
        return Ok(versions);
    }
    for entry in fs::read_dir(&id_root).map_err(io_error)? {
        let entry = entry.map_err(io_error)?;
        if !entry.file_type().map_err(io_error)?.is_dir() {
            continue;
        }
        let Some(version) = entry.file_name().to_str().map(str::to_owned) else {
            continue;
        };
        if is_valid_version(&version) {
            versions.push((version, entry.path()));
        }
    }
    Ok(versions)
}

fn unique_temp_dir(parent: &Path) -> PathBuf {
    let counter = TEMP_COUNTER.fetch_add(1, Ordering::Relaxed);
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|duration| duration.as_nanos())
        .unwrap_or_default();
    parent.join(format!(
        "{TEMP_PREFIX}{}-{nanos}-{counter}",
        std::process::id()
    ))
}

fn join_relative(root: &Path, relative: &str) -> PathBuf {
    let mut path = root.to_path_buf();
    for segment in relative.split('/') {
        path.push(segment);
    }
    path
}

fn validate_relative(relative: &str) -> Result<(), InstallError> {
    if relative.is_empty()
        || relative.starts_with('/')
        || relative.contains('\\')
        || relative
            .split('/')
            .any(|segment| segment.is_empty() || segment == "." || segment == "..")
    {
        return Err(InstallError::UnsafePath(relative.to_owned()));
    }
    Ok(())
}

fn collect_files(
    root: &Path,
    limits: Option<(usize, u64)>,
) -> Result<Vec<FileEntry>, InstallError> {
    let metadata = fs::symlink_metadata(root).map_err(io_error)?;
    if metadata.file_type().is_symlink() {
        return Err(InstallError::UnsafePath(root.display().to_string()));
    }
    if !metadata.is_dir() {
        return Err(InstallError::Io(format!(
            "{} is not a directory",
            root.display()
        )));
    }
    let mut entries = Vec::new();
    let mut total_bytes = 0u64;
    walk_directory(root, "", limits, &mut entries, &mut total_bytes)?;
    entries.sort_by(|left, right| left.relative.cmp(&right.relative));
    Ok(entries)
}

fn walk_directory(
    root: &Path,
    relative_dir: &str,
    limits: Option<(usize, u64)>,
    entries: &mut Vec<FileEntry>,
    total_bytes: &mut u64,
) -> Result<(), InstallError> {
    let directory = if relative_dir.is_empty() {
        root.to_path_buf()
    } else {
        join_relative(root, relative_dir)
    };
    for entry in fs::read_dir(&directory).map_err(io_error)? {
        let entry = entry.map_err(io_error)?;
        let name = entry.file_name();
        let Some(name) = name.to_str() else {
            return Err(InstallError::UnsafePath(entry.path().display().to_string()));
        };
        if name.is_empty() || name == "." || name == ".." || name.contains('\\') {
            return Err(InstallError::UnsafePath(name.to_owned()));
        }
        let relative = if relative_dir.is_empty() {
            name.to_owned()
        } else {
            format!("{relative_dir}/{name}")
        };
        let metadata = fs::symlink_metadata(entry.path()).map_err(io_error)?;
        let file_type = metadata.file_type();
        if file_type.is_symlink() {
            return Err(InstallError::UnsafePath(relative));
        }
        if file_type.is_dir() {
            walk_directory(root, &relative, limits, entries, total_bytes)?;
            continue;
        }
        if !file_type.is_file() {
            return Err(InstallError::UnsafePath(relative));
        }
        if let Some((max_files, max_bytes)) = limits {
            if entries.len() >= max_files {
                return Err(InstallError::TooLarge(format!(
                    "more than {max_files} files"
                )));
            }
            let next_total = total_bytes.saturating_add(metadata.len());
            if next_total > max_bytes {
                return Err(InstallError::TooLarge(format!(
                    "more than {max_bytes} bytes"
                )));
            }
            *total_bytes = next_total;
        }
        let bytes = fs::read(entry.path()).map_err(io_error)?;
        let meta_inf = is_meta_inf(&relative);
        entries.push(FileEntry {
            relative,
            bytes,
            meta_inf,
        });
    }
    Ok(())
}

fn parse_signature(bytes: &[u8]) -> Result<SignatureInfo, InstallError> {
    let text = std::str::from_utf8(bytes).map_err(|_| InstallError::SignatureInvalid)?;
    let mut lines = text.lines().map(str::trim).filter(|line| !line.is_empty());
    let public_key = lines.next().ok_or(InstallError::SignatureInvalid)?;
    let signature = lines.next().ok_or(InstallError::SignatureInvalid)?;
    Ok(SignatureInfo {
        public_key: fixed_hex::<32>(public_key)?,
        signature: fixed_hex::<64>(signature)?,
        trusted: false,
    })
}

fn fixed_hex<const N: usize>(text: &str) -> Result<[u8; N], InstallError> {
    if text.len() != N * 2 {
        return Err(InstallError::SignatureInvalid);
    }
    let mut output = [0u8; N];
    for (index, pair) in text.as_bytes().chunks_exact(2).enumerate() {
        output[index] = (hex_digit(pair[0])? << 4) | hex_digit(pair[1])?;
    }
    Ok(output)
}

fn hex_digit(byte: u8) -> Result<u8, InstallError> {
    match byte {
        b'0'..=b'9' => Ok(byte - b'0'),
        b'a'..=b'f' => Ok(byte - b'a' + 10),
        b'A'..=b'F' => Ok(byte - b'A' + 10),
        _ => Err(InstallError::SignatureInvalid),
    }
}

fn hex_bytes(bytes: &[u8]) -> String {
    let mut text = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        text.push_str(&format!("{byte:02x}"));
    }
    text
}

fn canonical_digest(files: &[(String, Vec<u8>)]) -> String {
    let mut sorted: Vec<&(String, Vec<u8>)> = files.iter().collect();
    sorted.sort_by(|left, right| left.0.cmp(&right.0));
    let mut table = Vec::new();
    for (relative, bytes) in sorted {
        table.extend_from_slice(relative.as_bytes());
        table.push(b'\t');
        table.extend_from_slice(hex_bytes(&sha256(bytes)).as_bytes());
        table.push(b'\n');
    }
    hex_bytes(&sha256(&table))
}

/// Returns whether `version` is a dotted numeric manifest version.
pub fn is_valid_version(version: &str) -> bool {
    !version.is_empty()
        && version
            .split('.')
            .all(|part| !part.is_empty() && part.bytes().all(|byte| byte.is_ascii_digit()))
}

/// Compares two dotted numeric versions component by component.
///
/// Returns `Some(-1)`, `Some(0)` or `Some(1)` for older, equal or newer, and
/// `None` when either input is not a valid version.
pub fn compare_versions(left: &str, right: &str) -> Option<i8> {
    let mut left_parts = left.split('.');
    let mut right_parts = right.split('.');
    loop {
        let left_part = left_parts.next();
        let right_part = right_parts.next();
        if left_part.is_none() && right_part.is_none() {
            return Some(0);
        }
        let left_value = match left_part {
            Some(text) => parse_version_component(text)?,
            None => 0,
        };
        let right_value = match right_part {
            Some(text) => parse_version_component(text)?,
            None => 0,
        };
        if left_value < right_value {
            return Some(-1);
        }
        if left_value > right_value {
            return Some(1);
        }
    }
}

fn parse_version_component(text: &str) -> Option<u64> {
    if text.is_empty() {
        return None;
    }
    let mut value: u64 = 0;
    for byte in text.bytes() {
        if !byte.is_ascii_digit() {
            return None;
        }
        value = value.checked_mul(10)?.checked_add(u64::from(byte - b'0'))?;
    }
    Some(value)
}

#[cfg(test)]
mod tests {
    use super::*;

    struct TempDir {
        path: PathBuf,
    }

    impl TempDir {
        fn new(label: &str) -> Self {
            let nanos = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos();
            let path = std::env::temp_dir().join(format!(
                "vhe-ext-test-{label}-{}-{nanos}",
                std::process::id()
            ));
            fs::create_dir_all(&path).unwrap();
            Self { path }
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            fs::remove_dir_all(&self.path).ok();
        }
    }

    fn write_package(root: &Path, name: &str, version: &str, script: &str) {
        fs::create_dir_all(root).unwrap();
        let manifest = format!(
            "{{\"manifest_version\":3,\"name\":\"{name}\",\"version\":\"{version}\",\
             \"background\":{{\"service_worker\":\"background.js\"}}}}"
        );
        fs::write(root.join("manifest.json"), manifest).unwrap();
        fs::write(root.join("background.js"), script).unwrap();
    }

    fn sign_package(root: &Path, seed: &[u8; 32]) -> [u8; 32] {
        let unsigned = read_package(root).unwrap();
        let digest = fixed_hex::<32>(&unsigned.digest).unwrap();
        let signature = vantheor_ed25519::sign(seed, &digest);
        let public_key = vantheor_ed25519::public_key(seed);
        fs::create_dir_all(root.join("META-INF")).unwrap();
        fs::write(
            root.join(SIGNATURE_PATH),
            format!("{}\n{}\n", hex_bytes(&public_key), hex_bytes(&signature)),
        )
        .unwrap();
        public_key
    }

    #[test]
    fn installs_a_signed_package() {
        let temp = TempDir::new("signed");
        let package_root = temp.path.join("package");
        write_package(
            &package_root,
            "signed-extension",
            "1.0.0",
            "console.log('signed');",
        );
        let key = sign_package(&package_root, &[7u8; 32]);
        let package = read_package(&package_root).unwrap();
        assert_eq!(package.files.len(), 2);
        assert!(package.signature.is_some());

        let extensions_root = temp.path.join("extensions");
        let installed = install(
            &package,
            &extensions_root,
            &[key],
            InstallOptions::default(),
        )
        .unwrap();
        assert!(installed.signed);
        assert_eq!(installed.version, "1.0.0");
        assert_eq!(installed.digest, package.digest);
        assert!(installed.path.join("manifest.json").is_file());
        assert!(installed.path.join("background.js").is_file());
        assert!(installed.path.join(SIGNATURE_PATH).is_file());

        let listed = list_installed(&extensions_root).unwrap();
        assert_eq!(listed.len(), 1);
        assert_eq!(listed[0].digest, package.digest);
        assert!(listed[0].signed);
        assert!(extensions_root.join(LEDGER_FILE).is_file());
    }

    #[test]
    fn tampered_file_breaks_the_signature() {
        let temp = TempDir::new("tampered");
        let package_root = temp.path.join("package");
        write_package(&package_root, "tampered", "1.0.0", "console.log('before');");
        sign_package(&package_root, &[9u8; 32]);
        fs::write(package_root.join("background.js"), "console.log('after');").unwrap();

        let error = read_package(&package_root).unwrap_err();
        assert_eq!(error, InstallError::SignatureInvalid);
    }

    #[test]
    fn untrusted_signing_keys_are_rejected() {
        let temp = TempDir::new("untrusted");
        let package_root = temp.path.join("package");
        write_package(&package_root, "untrusted", "1.0.0", "var a = 1;");
        sign_package(&package_root, &[3u8; 32]);
        let package = read_package(&package_root).unwrap();
        let other_key = vantheor_ed25519::public_key(&[4u8; 32]);

        let error = install(
            &package,
            &temp.path.join("extensions"),
            &[other_key],
            InstallOptions::default(),
        )
        .unwrap_err();
        assert_eq!(error, InstallError::UntrustedKey);
    }

    #[test]
    fn unpacked_packages_need_explicit_opt_in() {
        let temp = TempDir::new("unpacked");
        let package_root = temp.path.join("package");
        write_package(&package_root, "unpacked", "1.0.0", "var a = 1;");
        let package = read_package(&package_root).unwrap();
        let extensions_root = temp.path.join("extensions");

        let error = install(
            &package,
            &extensions_root,
            &[],
            InstallOptions {
                allow_unpacked: false,
            },
        )
        .unwrap_err();
        assert_eq!(error, InstallError::SignatureMissing);

        let installed = install(
            &package,
            &extensions_root,
            &[],
            InstallOptions {
                allow_unpacked: true,
            },
        )
        .unwrap();
        assert!(!installed.signed);
        assert_eq!(list_installed(&extensions_root).unwrap().len(), 1);
    }

    #[test]
    fn version_downgrades_are_rejected() {
        let temp = TempDir::new("downgrade");
        let extensions_root = temp.path.join("extensions");
        let seed = [11u8; 32];
        let key = vantheor_ed25519::public_key(&seed);

        let newer_root = temp.path.join("newer");
        write_package(&newer_root, "versioned", "2.0.0", "var a = 2;");
        sign_package(&newer_root, &seed);
        let newer = read_package(&newer_root).unwrap();
        install(&newer, &extensions_root, &[key], InstallOptions::default()).unwrap();

        let older_root = temp.path.join("older");
        write_package(&older_root, "versioned", "1.0.0", "var a = 1;");
        sign_package(&older_root, &seed);
        let older = read_package(&older_root).unwrap();
        let error =
            install(&older, &extensions_root, &[key], InstallOptions::default()).unwrap_err();
        assert!(matches!(error, InstallError::VersionConflict(_)));
    }

    #[test]
    fn uninstall_removes_every_version() {
        let temp = TempDir::new("uninstall");
        let extensions_root = temp.path.join("extensions");
        let package_root = temp.path.join("package");
        write_package(&package_root, "removable", "1.0.0", "var a = 1;");
        let key = sign_package(&package_root, &[13u8; 32]);
        let package = read_package(&package_root).unwrap();
        let installed = install(
            &package,
            &extensions_root,
            &[key],
            InstallOptions::default(),
        )
        .unwrap();

        assert!(uninstall(&extensions_root, &installed.id).unwrap());
        assert!(!installed.path.exists());
        assert!(list_installed(&extensions_root).unwrap().is_empty());
        assert!(!uninstall(&extensions_root, &installed.id).unwrap());
    }

    #[test]
    fn detects_available_updates() {
        let temp = TempDir::new("update");
        let extensions_root = temp.path.join("extensions");
        let seed = [17u8; 32];
        let key = vantheor_ed25519::public_key(&seed);
        let package_root = temp.path.join("package");
        write_package(&package_root, "updatable", "1.2.0", "var a = 1;");
        sign_package(&package_root, &seed);
        let package = read_package(&package_root).unwrap();
        let installed = install(
            &package,
            &extensions_root,
            &[key],
            InstallOptions::default(),
        )
        .unwrap();

        assert_eq!(compare_versions("1.10.0", "1.9.0"), Some(1));
        assert_eq!(compare_versions("1.0.0", "1.0.0"), Some(0));
        assert_eq!(compare_versions("0.9", "1.0"), Some(-1));
        assert_eq!(compare_versions("1.a", "1.0"), None);
        assert!(is_valid_version("2.0.10"));
        assert!(!is_valid_version("2..0"));

        let latest = latest_installed(&extensions_root, &installed.id)
            .unwrap()
            .unwrap();
        assert_eq!(latest.version, "1.2.0");
        assert_eq!(latest.path, installed.path);

        assert!(
            available_update(&extensions_root, &installed.id, "1.2.0")
                .unwrap()
                .is_none()
        );
        assert!(
            available_update(&extensions_root, &installed.id, "1.1.9")
                .unwrap()
                .is_none()
        );
        let update = available_update(&extensions_root, &installed.id, "1.3.0")
            .unwrap()
            .unwrap();
        assert_eq!(update.version, "1.2.0");
        assert!(matches!(
            available_update(&extensions_root, &installed.id, "not-a-version"),
            Err(InstallError::Manifest(_))
        ));
        assert!(
            available_update(
                &extensions_root,
                "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
                "2.0.0"
            )
            .unwrap()
            .is_none()
        );
    }
}
