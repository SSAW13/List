"""Build-time only. Verify and extract the native PDFium library and its notices."""
import argparse
import hashlib
import pathlib
import shutil
import subprocess
import sys
import tempfile
import tomllib
import zipfile

ROOT = pathlib.Path(__file__).resolve().parents[1]
VERSION = tomllib.loads((ROOT / "Cargo.toml").read_text())["package"]["version"]
WHEELS = {
    "linux": ("manylinux2014_x86_64", "libpdfium.so", "81df25c1ab4c13ff773102d3cbea1967511d079123b067fc077bd0c4d57d91d8"),
    "windows": ("win_amd64", "pdfium.dll", "47dcca2a8d507b5fd24f94c3c9d48fb379430f097bc20f01beff6c963ffbcedb"),
}


def prepare(platform, cache):
    tag, library, expected = WHEELS[platform]
    cache.mkdir(parents=True, exist_ok=True)
    wheels = list(cache.glob(f"pypdfium2-5.13.0-*{tag}.whl"))
    if not wheels:
        subprocess.run([sys.executable, "-m", "pip", "download", "--no-deps",
                        "--only-binary=:all:", "--platform", tag, "-d", str(cache),
                        "pypdfium2==5.13.0"], check=True)
        wheels = list(cache.glob(f"pypdfium2-5.13.0-*{tag}.whl"))
    wheel, = wheels
    if hashlib.sha256(wheel.read_bytes()).hexdigest() != expected:
        raise SystemExit("PDFium wheel checksum mismatch")
    runtime = ROOT / "runtime"
    runtime.mkdir(exist_ok=True)
    with zipfile.ZipFile(wheel) as z:
        (runtime / library).write_bytes(z.read("pypdfium2_raw/" + library))
        for name in z.namelist():
            if ".dist-info/licenses/" in name and not name.endswith("/"):
                target = runtime / platform / name.split(".dist-info/licenses/")[1]
                target.parent.mkdir(parents=True, exist_ok=True)
                target.write_bytes(z.read(name))
    return runtime / library


def package(platform, binary, library):
    dest = ROOT / "dist"
    dest.mkdir(exist_ok=True)
    name = f"list-viewer-{VERSION}-{platform}-x64"
    with tempfile.TemporaryDirectory() as tmp:
        folder = pathlib.Path(tmp) / name
        folder.mkdir()
        for src in [binary, library, ROOT / "README.md"]:
            shutil.copy2(src, folder)
        shutil.copytree(ROOT / "licenses", folder / "licenses")
        shutil.copytree(ROOT / "runtime" / platform, folder / "licenses" / "pdfium")
        fmt = "zip" if platform == "windows" else "gztar"
        archive = pathlib.Path(shutil.make_archive(str(dest / name), fmt, tmp, name))
        checksum = hashlib.sha256(archive.read_bytes()).hexdigest()
        pathlib.Path(str(archive) + ".sha256").write_text(f"{checksum}  {archive.name}\n", newline="\n")
        print(archive)


if __name__ == "__main__":
    cli = argparse.ArgumentParser()
    cli.add_argument("--platform", choices=WHEELS, default="windows" if sys.platform == "win32" else "linux")
    cli.add_argument("--cache", type=pathlib.Path, default=ROOT / "runtime" / "wheels")
    cli.add_argument("--binary", type=pathlib.Path)
    cli.add_argument("--tag")
    args = cli.parse_args()
    if args.tag and args.tag != "v" + VERSION:
        cli.error("Tag must match Cargo.toml")
    lib = prepare(args.platform, args.cache)
    if args.binary:
        package(args.platform, args.binary, lib)
