use anyhow::{Context, Result, bail, ensure};
use flate2::{Compression, read::GzDecoder, write::GzEncoder};
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeMap,
    env, fs,
    io::{Read, Write},
    path::{Component, Path, PathBuf},
    process::Command,
    time::Duration,
};
use tempfile::NamedTempFile;
use zip::{ZipWriter, write::SimpleFileOptions};

const VERSION: &str = env!("CARGO_PKG_VERSION");
const PDFIUM: &str = "7999";
const USAGE: &str = "cargo xtask prepare [--platform linux|windows]\ncargo xtask package [--tag vX.Y.Z] [--platform linux|windows --binary PATH]";

#[derive(Clone, Copy)]
struct Platform {
    name: &'static str,
    asset: &'static str,
    library: &'static str,
    digest: &'static str,
    binary: &'static str,
    extension: &'static str,
}

const LINUX: Platform = Platform {
    name: "linux",
    asset: "pdfium-linux-x64.tgz",
    library: "lib/libpdfium.so",
    digest: "c3af580f9df0fef9545b44115bc5ea440f286956b5f231df69fb373b8efc4f69",
    binary: "list-viewer",
    extension: "tar.gz",
};
const WINDOWS: Platform = Platform {
    name: "windows",
    asset: "pdfium-win-x64.tgz",
    library: "bin/pdfium.dll",
    digest: "55329d5cb5de8a379a2fc563106492d7f385a1f795d18970922c71f708f9fbb4",
    binary: "list-viewer.exe",
    extension: "zip",
};

fn sha256(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}

fn write_atomic(path: &Path, bytes: &[u8]) -> Result<()> {
    if fs::read(path).is_ok_and(|old| old == bytes) {
        return Ok(());
    }
    let mut tmp = NamedTempFile::new_in(path.parent().context("missing parent directory")?)?;
    tmp.write_all(bytes)?;
    tmp.persist(path)?;
    Ok(())
}

fn archive(root: &Path, platform: Platform) -> Result<Vec<u8>> {
    let dir = root.join("runtime/cache").join(PDFIUM);
    fs::create_dir_all(&dir)?;
    let path = dir.join(platform.asset);
    if let Ok(data) = fs::read(&path)
        && sha256(&data) == platform.digest
    {
        return Ok(data);
    }
    let url = format!(
        "https://github.com/bblanchon/pdfium-binaries/releases/download/chromium/{PDFIUM}/{}",
        platform.asset
    );
    println!("Downloading {url}");
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .timeout_global(Some(Duration::from_secs(120)))
        .https_only(true)
        .build()
        .into();
    let data = agent
        .get(&url)
        .call()?
        .body_mut()
        .with_config()
        .limit(16 * 1024 * 1024)
        .read_to_vec()?;
    ensure!(
        sha256(&data) == platform.digest,
        "PDFium SHA-256 mismatch for {}",
        platform.asset
    );
    write_atomic(&path, &data)?;
    Ok(data)
}

type Files = BTreeMap<String, Vec<u8>>;

fn prepare(root: &Path, platform: Platform) -> Result<Files> {
    let data = archive(root, platform)?;
    let mut files = Files::new();
    let lib = platform.library.split_once('/').unwrap().1;
    for entry in tar::Archive::new(GzDecoder::new(data.as_slice())).entries()? {
        let mut entry = entry?;
        if !entry.header().entry_type().is_file() {
            continue;
        }
        let path = entry.path()?;
        ensure!(
            path.components().all(|c| matches!(c, Component::Normal(_))),
            "Invalid PDFium path"
        );
        let name = if path == Path::new(platform.library) {
            lib.to_owned()
        } else if path == Path::new("LICENSE") {
            "licenses/pdfium/LICENSE".to_owned()
        } else if let Ok(relative) = path.strip_prefix("licenses") {
            format!(
                "licenses/pdfium/{}",
                relative.to_string_lossy().replace('\\', "/")
            )
        } else {
            continue;
        };
        let mut bytes = vec![];
        entry.read_to_end(&mut bytes)?;
        files.insert(name, bytes);
    }
    ensure!(
        files.contains_key("licenses/pdfium/LICENSE")
            && files.contains_key("licenses/pdfium/pdfium.txt"),
        "PDFium licenses missing"
    );
    let bytes = files.get(lib).context("PDFium library missing")?;
    write_atomic(&root.join("runtime").join(lib), bytes)?;
    Ok(files)
}

fn pack(root: &Path, platform: Platform, mut files: Files, binary: &Path) -> Result<PathBuf> {
    let exe = fs::read(binary).with_context(|| format!("Cannot read {}", binary.display()))?;
    let magic: &[u8] = if platform.name == "linux" {
        b"\x7fELF"
    } else {
        b"MZ"
    };
    ensure!(
        exe.starts_with(magic),
        "Wrong executable format for {}",
        platform.name
    );
    files.insert(platform.binary.into(), exe);
    files.insert("README.md".into(), fs::read(root.join("README.md"))?);
    for entry in fs::read_dir(root.join("licenses"))? {
        let entry = entry?;
        if entry.file_type()?.is_file() {
            files.insert(
                format!("licenses/{}", entry.file_name().to_string_lossy()),
                fs::read(entry.path())?,
            );
        }
    }
    let dist = root.join("dist");
    fs::create_dir_all(&dist)?;
    let folder = format!("list-viewer-{VERSION}-{}-x64", platform.name);
    let name = format!("{folder}.{}", platform.extension);
    let path = dist.join(&name);
    let mut tmp = NamedTempFile::new_in(&dist)?;
    if platform.extension == "zip" {
        let mut zip = ZipWriter::new(tmp.as_file_mut());
        for (file, data) in files {
            zip.start_file(
                format!("{folder}/{file}"),
                SimpleFileOptions::default().compression_method(zip::CompressionMethod::Deflated),
            )?;
            zip.write_all(&data)?;
        }
        zip.finish()?;
    } else {
        let mut tar = tar::Builder::new(GzEncoder::new(tmp.as_file_mut(), Compression::default()));
        for (file, data) in files {
            let mut header = tar::Header::new_gnu();
            header.set_mode(if file == platform.binary {
                0o755
            } else {
                0o644
            });
            header.set_size(data.len() as u64);
            header.set_cksum();
            tar.append_data(&mut header, format!("{folder}/{file}"), data.as_slice())?;
        }
        tar.into_inner()?.finish()?;
    }
    tmp.persist(&path)?;
    let digest = sha256(&fs::read(&path)?);
    write_atomic(
        &dist.join(format!("{name}.sha256")),
        format!("{digest}  {name}\n").as_bytes(),
    )?;
    Ok(path)
}

fn main() -> Result<()> {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap();
    let mut args = env::args().skip(1);
    let package = match args.next().as_deref() {
        Some("prepare") => false,
        Some("package") => true,
        None | Some("--help" | "-h") => {
            println!("{USAGE}");
            return Ok(());
        }
        _ => bail!("{USAGE}"),
    };
    let mut os = env::consts::OS.to_owned();
    let mut binary = None;
    while let Some(key) = args.next() {
        let value = args.next().context(USAGE)?;
        match key.as_str() {
            "--platform" => os = value,
            "--binary" if package => binary = Some(PathBuf::from(value)),
            "--tag" if package => {
                ensure!(value == format!("v{VERSION}"), "Tag must match v{VERSION}")
            }
            _ => bail!("{USAGE}"),
        }
    }
    let platform = match os.as_str() {
        "linux" => LINUX,
        "windows" => WINDOWS,
        _ => bail!("Unsupported platform: {os}"),
    };
    if package && binary.is_none() {
        ensure!(
            os == env::consts::OS && env::consts::ARCH == "x86_64",
            "Cross-packaging requires --binary"
        );
    }
    let files = prepare(root, platform)?;
    println!("Verified PDFium {PDFIUM} for {os} x64");
    if package {
        let exe = match binary {
            Some(path) => path,
            None => {
                let status = Command::new(env::var_os("CARGO").unwrap_or_else(|| "cargo".into()))
                    .current_dir(root)
                    .args([
                        "build",
                        "--locked",
                        "--release",
                        "--package",
                        "list-viewer",
                        "--target-dir",
                        "target",
                    ])
                    .status()?;
                ensure!(status.success(), "Release build failed");
                root.join("target/release").join(platform.binary)
            }
        };
        println!("{}", pack(root, platform, files, &exe)?.display());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn both_archives_include_runtime_and_licenses() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let root = temp.path();
        fs::create_dir(root.join("licenses"))?;
        fs::write(root.join("licenses/font.txt"), "license")?;
        fs::write(root.join("README.md"), "readme")?;
        for (platform, magic) in [(LINUX, &b"\x7fELF"[..]), (WINDOWS, &b"MZ"[..])] {
            let exe = root.join(platform.binary);
            fs::write(&exe, magic)?;
            let lib = platform.library.split_once('/').unwrap().1;
            let files = Files::from([
                (lib.to_owned(), b"library".to_vec()),
                ("licenses/pdfium/LICENSE".into(), b"notice".to_vec()),
            ]);
            let archive = pack(root, platform, files, &exe)?;
            let name = archive.file_name().unwrap().to_str().unwrap();
            let checksum = fs::read_to_string(archive.with_file_name(format!("{name}.sha256")))?;
            assert_eq!(
                checksum,
                format!("{}  {name}\n", sha256(&fs::read(&archive)?))
            );
            let base = format!("list-viewer-{VERSION}-{}-x64", platform.name);
            let input = fs::File::open(archive)?;
            let mut actual = Files::new();
            if platform.name == "linux" {
                for entry in tar::Archive::new(GzDecoder::new(input)).entries()? {
                    let mut entry = entry?;
                    let key = entry.path()?.to_string_lossy().replace('\\', "/");
                    if key.ends_with(platform.binary) {
                        assert_eq!(entry.header().mode()?, 0o755);
                    }
                    entry.read_to_end(actual.entry(key).or_default())?;
                }
            } else {
                let mut zip = zip::ZipArchive::new(input)?;
                for i in 0..zip.len() {
                    let mut entry = zip.by_index(i)?;
                    let key = entry.name().to_owned();
                    entry.read_to_end(actual.entry(key).or_default())?;
                }
            }
            assert_eq!(actual[&format!("{base}/{lib}")], b"library");
            assert_eq!(actual[&format!("{base}/{}", platform.binary)], magic);
            assert_eq!(
                actual[&format!("{base}/licenses/pdfium/LICENSE")],
                b"notice"
            );
            assert_eq!(actual[&format!("{base}/licenses/font.txt")], b"license");
            assert_eq!(actual[&format!("{base}/README.md")], b"readme");
        }
        Ok(())
    }
}
