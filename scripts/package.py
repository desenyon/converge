"""Prepare and smoke-test a local release candidate. Never upload artifacts."""
import argparse
import hashlib
import json
import platform
import subprocess
import tempfile
import tomllib
import zipfile
from pathlib import Path


def sha(path):
    return hashlib.sha256(path.read_bytes()).hexdigest()


def run(*args, cwd=None):
    return subprocess.check_output(args, text=True, cwd=cwd).strip()


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("binary", type=Path)
    parser.add_argument("output", type=Path, help="New output directory")
    parser.add_argument("--signing-key", type=Path, help="Explicit OpenSSH signing key")
    options = parser.parse_args()
    binary = options.binary.resolve(strict=True)
    if binary.name not in ("converge", "converge.exe"):
        parser.error("expected a Converge binary")
    license_file = Path("LICENSE")
    if license_file.is_symlink() or not license_file.is_file():
        parser.error("the repository LICENSE must be a regular file")
    with Path("crates/converge-cli/Cargo.toml").open("rb") as manifest:
        metadata = tomllib.load(manifest)["package"]
    license_id = metadata.get("license")
    if license_id != "MIT" or not license_file.read_text(encoding="utf-8").startswith("MIT License\n"):
        parser.error("expected MIT in the crate manifest and repository LICENSE")
    version = run(binary, "--version")
    expected = metadata["version"]
    if version != f"converge {expected}":
        parser.error(f"expected converge {expected}, got {version}")
    host = f"{platform.system().lower()}-{platform.machine().lower()}"
    fingerprint = json.loads(run(binary, "context", ".", "--json"))["sourceFingerprint"]
    out = options.output
    out.mkdir(parents=True, exist_ok=False)
    archive = out / f"converge-{expected}-{host}.zip"
    with zipfile.ZipFile(archive, "x", compression=zipfile.ZIP_DEFLATED) as package:
        package.write(binary, binary.name)
        package.write("README.md")
        package.write(license_file)
        for folder in ["examples", "schemas", "docs"]:
            for path in sorted(Path(folder).rglob("*")):
                if path.name.startswith("._"):
                    continue
                if path.is_file() and not path.is_symlink() and path.suffix in {".json", ".yaml", ".md", ".svg"}:
                    package.write(path)
    with tempfile.TemporaryDirectory() as tmp:
        with zipfile.ZipFile(archive) as package:
            if package.read("LICENSE") != license_file.read_bytes():
                raise RuntimeError("packaged license mismatch")
            installed = Path(package.extract(binary.name, tmp))
        installed.chmod(0o755)
        if sha(installed) != sha(binary) or run(installed, "--version", cwd=tmp) != version:
            raise RuntimeError("installed binary mismatch")
        result = json.loads(run(installed, "context", ".", "--json", cwd=tmp))
        if result["exitCode"] or result["kind"] != "context":
            raise RuntimeError("installed binary failed context check")
    provenance = archive.with_suffix(".provenance.json")
    record = {
        "version": version,
        "license": license_id,
        "licenseSha256": sha(license_file),
        "host": host,
        "compiler": run("rustc", "-Vv"),
        "binarySha256": sha(binary),
        "lockSha256": sha(Path("Cargo.lock")),
        "sourceFingerprint": fingerprint,
        "archiveSha256": sha(archive),
    }
    provenance.write_text(json.dumps(record, indent=2) + "\n", encoding="utf-8")
    sums = out / "SHA256SUMS"
    sums.write_bytes("".join(f"{sha(p)}  {p.name}\n" for p in [archive, provenance]).encode())
    if options.signing_key:
        subprocess.run(["ssh-keygen", "-Y", "sign", "-n", "converge-release",
                        "-f", options.signing_key, sums], check=True)
    print(archive)


if __name__ == "__main__":
    main()
