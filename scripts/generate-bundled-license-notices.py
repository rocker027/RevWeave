#!/usr/bin/env python3
"""Collect third-party font, asset, vendored, and Cargo dependency notices."""

import argparse
from pathlib import Path
import re
import tomllib

ROOT = Path(__file__).resolve().parent.parent
OUTPUT = ROOT / "BUNDLED-LICENSE-NOTICES.txt"
CARGO_NOTICES = ROOT / "third-party-licenses" / "cargo-dependencies.txt"
TSV_PATH = ROOT / "crates/gitcomet-ui-gpui/assets/open_source_licenses.tsv"
FONT_LICENSES = (
    "crates/gitcomet-fonts/assets/fira_code/LICENSE-OFL.txt",
    "crates/gitcomet-fonts/assets/ibm_plex_sans/LICENSE-OFL.txt",
    "crates/gitcomet-fonts/assets/lilex/LICENSE-OFL.txt",
    "crates/gitcomet-fonts/assets/noto_emoji/OFL.txt",
    "crates/gitcomet-fonts/assets/openmono/LICENSE-OFL.txt",
)
COPYRIGHT_RE = re.compile(
    r"^(?:Copyright(?:\s+(?:\(c\)|\(C\)|©))?\s+(?:\d{4}|by\s+[A-Z]|[A-Z])|©\s*\d{4})"
)
BOILERPLATE_SUBSTRINGS = (
    "[yyyy]",
    "[name of copyright owner]",
    "free software foundation",
    "copyright holders",
    "copyright owner",
    "permission notice",
    "notice that is included",
    "license to reproduce",
    "without warranty",
)
STANDARD_LICENSE_SOURCES = (
    ("Apache-2.0", "LICENSE-APACHE", "apache"),
    ("MIT", "LICENSE-MIT", "mit"),
    ("BSD-2-Clause", "LICENSE", "arrayref"),
    ("BSD-3-Clause", "LICENSE", "avif-serialize"),
    ("ISC", "LICENSE", "inotify"),
    ("Zlib", "LICENSE-ZLIB", "bytemuck"),
    ("MPL-2.0", "LICENSE", "uluru"),
    ("BSL-1.0", "LICENSE", "xxhash-rust"),
    ("Unicode-3.0", "LICENSE", "icu_collections"),
    ("CC0-1.0", "LICENSE-CC0", "imgref"),
    ("CDLA-Permissive-2.0", "LICENSE", "webpki-roots"),
    ("0BSD", "LICENSE-0BSD", "adler2"),
    ("Unlicense", "UNLICENSE", "aho-corasick"),
)


def external_lock_packages():
    lock = tomllib.loads((ROOT / "Cargo.lock").read_text(encoding="utf-8"))
    return sorted(
        (
            (pkg["name"], pkg["version"], pkg["source"])
            for pkg in lock.get("package", [])
            if pkg.get("source")
        ),
        key=lambda item: (item[0], item[1]),
    )


def tsv_license_map():
    licenses = {}
    for line in TSV_PATH.read_text(encoding="utf-8").splitlines():
        if not line or line.startswith("#"):
            continue
        parts = line.split("\t")
        if len(parts) == 3:
            licenses[(parts[0], parts[1])] = parts[2]
    return licenses


def index_cached_sources(cargo_home, vendor_dir):
    by_name_ver = {}
    if vendor_dir:
        for entry in Path(vendor_dir).iterdir():
            if entry.is_dir():
                by_name_ver[entry.name] = (entry, entry)
    reg_root = Path(cargo_home) / "registry" / "src"
    if reg_root.is_dir():
        for idx in reg_root.iterdir():
            if idx.is_dir():
                for entry in idx.iterdir():
                    if entry.is_dir():
                        by_name_ver.setdefault(entry.name, (entry, entry))
    git_crates = {}
    git_root = Path(cargo_home) / "git" / "checkouts"
    if git_root.is_dir():
        for repo in git_root.glob("*/*"):
            if not repo.is_dir():
                continue
            for manifest in repo.rglob("Cargo.toml"):
                try:
                    pkg = tomllib.loads(manifest.read_text(errors="replace")).get("package", {})
                except Exception:
                    continue
                if "name" in pkg and "version" in pkg:
                    git_crates[(pkg["name"], pkg["version"])] = (manifest.parent, repo)
    return by_name_ver, git_crates


def find_crate_dirs(name, version, source, by_name_ver, git_crates):
    if f"{name}-{version}" in by_name_ver:
        return by_name_ver[f"{name}-{version}"]
    if source.startswith("git+") and (name, version) in git_crates:
        return git_crates[(name, version)]
    for key, pair in by_name_ver.items():
        if key.startswith(f"{name}-"):
            return pair
    return None, None


def is_real_copyright_line(line):
    if not COPYRIGHT_RE.match(line):
        return False
    lower = line.lower()
    return not any(token in lower for token in BOILERPLATE_SUBSTRINGS)


def extract_copyrights(crate_dir, repo_root):
    lines = []
    seen = set()
    dirs = [crate_dir] + ([repo_root] if repo_root and repo_root != crate_dir else [])
    for directory in dirs:
        if not directory:
            continue
        for path in sorted(directory.iterdir()):
            if not path.is_file():
                continue
            if not path.name.upper().startswith(("LICENSE", "LICENCE", "COPYING", "NOTICE")):
                continue
            for raw in path.read_text(errors="replace").splitlines():
                cleaned = " ".join(raw.strip().lstrip("/*#; ").split())
                if is_real_copyright_line(cleaned) and cleaned not in seen:
                    seen.add(cleaned)
                    lines.append(cleaned)
    if not lines and crate_dir:
        manifest = crate_dir / "Cargo.toml"
        if manifest.is_file():
            try:
                pkg = tomllib.loads(manifest.read_text(errors="replace")).get("package", {})
            except Exception:
                pkg = {}
            authors = pkg.get("authors", [])
            if authors:
                lines.append("Authors: " + ", ".join(authors))
            elif pkg.get("repository"):
                lines.append("Repository: " + str(pkg["repository"]))
    return lines


def collect_special_notices(packages, by_name_ver, git_crates):
    notices = []
    seen = set()
    for name, version, source in packages:
        crate_dir, repo_root = find_crate_dirs(name, version, source, by_name_ver, git_crates)
        dirs = [crate_dir] + ([repo_root] if repo_root and repo_root != crate_dir else [])
        for directory in dirs:
            if not directory:
                continue
            for path in sorted(directory.iterdir()):
                if not path.is_file():
                    continue
                upper = path.name.upper()
                if upper.startswith("NOTICE") or upper == "LICENSE-WHATWG":
                    key = (name, version, path.name)
                    if key not in seen:
                        seen.add(key)
                        notices.append((f"{name}@{version}/{path.name}", path.read_text(errors="replace").rstrip()))
    return notices


def find_standard_license_text(filename, crate_hint, by_name_ver):
    for key in sorted(by_name_ver):
        if crate_hint not in key.lower():
            continue
        candidate = by_name_ver[key][0] / filename
        if candidate.is_file():
            return candidate.read_text(errors="replace").rstrip()
    for key in sorted(by_name_ver):
        candidate = by_name_ver[key][0] / filename
        if candidate.is_file():
            return candidate.read_text(errors="replace").rstrip()
    return None


def build_cargo_notices(cargo_home, vendor_dir):
    packages = external_lock_packages()
    licenses = tsv_license_map()
    by_name_ver, git_crates = index_cached_sources(cargo_home, vendor_dir)

    out = [
        "Cargo.lock external dependency copyright attributions, upstream NOTICE\n"
        "files, and full license texts.\n"
        "Regenerate with: python3 scripts/generate-bundled-license-notices.py --refresh-cargo\n\n"
        "=== DEPENDENCY ATTRIBUTIONS ===\n"
    ]
    for name, version, source in packages:
        crate_dir, repo_root = find_crate_dirs(name, version, source, by_name_ver, git_crates)
        lic = licenses.get((name, version), "UNKNOWN")
        copyrights = extract_copyrights(crate_dir, repo_root)
        attribution = "; ".join(copyrights[:3]) if copyrights else "See upstream crate metadata"
        out.append(f"- {name}@{version} | {lic} | {attribution}\n")

    specials = collect_special_notices(packages, by_name_ver, git_crates)
    if specials:
        out.append("\n=== UPSTREAM NOTICE AND SPECIAL LICENSE FILES ===\n")
        for label, body in specials:
            out.append(f"\n--- {label} ---\n{body}\n")

    out.append("\n=== STANDARD LICENSE TEXTS FOR CARGO DEPENDENCIES ===\n")
    for label, filename, hint in STANDARD_LICENSE_SOURCES:
        text = find_standard_license_text(filename, hint, by_name_ver)
        if text:
            out.append(f"\n--- {label} ---\n{text}\n")
    return "".join(out)


def check_cargo_notices_cover_lockfile():
    if not CARGO_NOTICES.exists():
        return ["third-party-licenses/cargo-dependencies.txt is missing"]
    recorded = set()
    for line in CARGO_NOTICES.read_text(encoding="utf-8").splitlines():
        if line.startswith("- ") and " | " in line:
            recorded.add(line[2:].split(" | ", 1)[0])
    lock_keys = {f"{name}@{version}" for name, version, _ in external_lock_packages()}
    missing = sorted(lock_keys - recorded)
    extra = sorted(recorded - lock_keys)
    errors = []
    if missing:
        errors.append(f"{CARGO_NOTICES.relative_to(ROOT)} missing Cargo.lock crates: {', '.join(missing[:10])}")
    if extra:
        errors.append(f"{CARGO_NOTICES.relative_to(ROOT)} has stale crates not in Cargo.lock: {', '.join(extra[:10])}")
    return errors


def build_notices():
    files = [ROOT / path for path in FONT_LICENSES]
    files += sorted((ROOT / "third-party-licenses").rglob("*.txt"))
    files += sorted(
        path
        for path in (ROOT / "vendor").glob("*/**/*")
        if path.is_file() and path.name.upper().startswith(("LICENSE", "LICENCE", "COPYING", "NOTICE"))
    )
    sections = [
        "Third-party copyright notices and license texts for bundled fonts,\n"
        "embedded assets, vendored components, and Cargo.lock dependencies.\n"
        "Regenerate with scripts/generate-bundled-license-notices.py.\n"
    ]
    for path in files:
        sections.append(f"\n{'=' * 72}\n{path.relative_to(ROOT).as_posix()}\n{'=' * 72}\n")
        sections.append(path.read_text(encoding="utf-8").rstrip() + "\n")
    return "".join(sections)


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--check", action="store_true")
    parser.add_argument("--refresh-cargo", action="store_true")
    parser.add_argument("--cargo-home", default=str(Path.home() / ".cargo"))
    parser.add_argument("--cargo-vendor", default=None)
    args = parser.parse_args()

    if args.refresh_cargo:
        CARGO_NOTICES.parent.mkdir(parents=True, exist_ok=True)
        CARGO_NOTICES.write_text(build_cargo_notices(args.cargo_home, args.cargo_vendor), encoding="utf-8")
        print(f"Wrote {CARGO_NOTICES.relative_to(ROOT)}")

    notices = build_notices()
    if args.check:
        errors = check_cargo_notices_cover_lockfile()
        if errors:
            parser.exit(1, "\n".join(errors) + "\n")
        if not OUTPUT.exists() or OUTPUT.read_text(encoding="utf-8") != notices:
            parser.exit(1, f"{OUTPUT.name} is stale; regenerate it\n")
        print(f"{OUTPUT.name} matches checked-in notices and Cargo.lock")
    else:
        OUTPUT.write_text(notices, encoding="utf-8")
        print(f"Wrote {OUTPUT.name}")


if __name__ == "__main__":
    main()
