"""Generate notices during staging. Verify them offline from the unpacked Release."""

import json
import os
from hashlib import sha256
from pathlib import Path
import re
import sys

from rust import HERE, SUPPLEMENTS, inventory, output, render

STATIC = {
    "Apache-2.0-LLVM.txt", "Bun-Rust.txt", "CDDL-1.0.txt", "ICU.txt",
    "LGPL-2.0.txt", "LGPL-2.1.txt", "MPL-2.0.txt", "OpenSSL.txt", "Rust.txt",
    "SQLite.txt", "Tracy.txt", "V8.txt", "jemalloc.txt", "zstd.txt",
}
UPSTREAM = "7c3ee551755dc0152d9e0b0d5241fff939d3eda0"


def cli_source(revision):
    home = Path(os.environ.get("CARGO_HOME", Path.home() / ".cargo"))
    for path in (home / "git/checkouts").glob(f"lyracore-cli-*/{revision[:7]}*"):
        if output(path, "git", "rev-parse", "HEAD") == revision:
            return path
    raise ValueError(f"missing cargo install checkout of lyracore-cli {revision}")


def source_access(programs, version, revision):
    covered = {("Bun", name, v, "MPL-2.0") for name, v in [
        ("cssparser", "0.36.0"), ("dtoa-short", "0.3.5"), ("selectors", "0.33.0")]}
    for program, packages in programs.items():
        for package in packages:
            if package["license"] in {"MPL-2.0", "CDDL-1.0"}:
                if not (package["source"] or "").startswith("registry+"):
                    raise ValueError(f"review covered source {package['id']}")
                covered.add((program, package["name"], package["version"], package["license"]))
    links = [f"- {program}, {licence}, [{name} {v}](https://static.crates.io/crates/{name}/{name}-{v}.crate)"
             for program, name, v, licence in sorted(covered)]
    return ((HERE / "source.txt").read_text().replace("@CRATES@", "\n".join(links))
            .replace("@CLI@", revision).replace("@CORE@", output(".", "git", "rev-parse", "HEAD"))
            .replace("@VERSION@", version))


def package_roots(modules):
    for path in sorted(modules.iterdir()):
        if path.is_symlink() or not path.is_dir() or path.name.startswith("."):
            continue
        if path.name.startswith("@"):
            yield from package_roots(path)
        elif (path / "package.json").is_file():
            yield path
            for subdir in ["node_modules", "vendor"]:
                if (path / subdir).is_dir():
                    yield from package_roots(path / subdir)


def npm(stage):
    modules = stage / "share/datascripts/node_modules"
    roots = list(package_roots(modules))
    for store in sorted(modules.glob(".bun/*/node_modules")):
        roots.extend(package_roots(store))
    lines = ["# Installed Datascript packages", "",
             "Paths below are relative to share/datascripts/node_modules/.", "",
             "| Package | Version | Manifest licence | Notices |", "|---|---|---|---|"]
    extras = []
    result = {}
    for root in sorted(roots):
        package = json.loads((root / "package.json").read_text())
        name, version = package["name"], package["version"]
        licence = package["license"]
        files = [f for f in sorted(root.iterdir()) if f.is_file()
                 and re.search("licen[cs]e|notice|copying", f.name, re.I)]
        if any(not f.stat().st_size for f in files):
            raise ValueError(f"empty licence for {name}")
        refs = ", ".join(f"`{f.relative_to(modules)}`" for f in files)
        if name == "spacetimedb":
            target = f"SpacetimeDB-npm-{version}-LICENSE.txt"
            result[target] = (root / "LICENSE.txt").read_bytes()
            extras.append(f"spacetimedb {version} package.json says {licence} while its LICENSE.txt "
                          f"is the Business Source License, and the licence file ({target}) governs "
                          "until upstream says otherwise.")
        if (name, version) == ("@typescript-to-lua/language-extensions", "1.19.0"):
            refs = "TypeScriptToLua licence below"
            extras.append((SUPPLEMENTS / "language-extensions-1.19.0.txt").read_text())
        if (name, version) == ("bun-types", "1.4.3"):
            refs = "Bun terms below"
            extras.append("bun-types 1.4.3 declares MIT in its published package.json. "
                          "Its docs/project/license.mdx states “Bun itself is MIT-licensed.” "
                          "The [source](https://github.com/oven-sh/bun/tree/bun-v1.4.3/packages/bun-types) "
                          "supplies no separate copyright line. The MIT terms follow.\n\n"
                          + (SUPPLEMENTS / "MIT.txt").read_text())
        if not refs or not licence:
            raise ValueError(f"missing npm terms for {name} {version}")
        lines.append(f"| {name} | {version} | {licence} | {refs} |")
    if len(result) != 1:
        raise ValueError("review the installed npm inventory")
    print(f"npm packages: {len(roots)}")
    result["npm-NOTICES.md"] = ("\n".join(lines) + "\n\n" + "\n\n".join(extras)).encode()
    return result


def verify(licenses, expected, programs):
    index = (licenses / "README.md").read_text()
    required = set(expected) | {"Bun-LICENSE.md", "Meld-LICENSE", "Meld-THIRD_PARTY_NOTICES.md"}
    for name in sorted(required):
        data = (licenses / name).read_bytes()
        if not data.strip() or data != expected.get(name, data) or f"]({name})" not in index:
            raise ValueError(f"missing, changed or unindexed licence: {name}")
    bun_pin = json.loads(Path("datascripts/bun-downloads.json").read_text())
    if sha256((licenses / "Bun-LICENSE.md").read_bytes()).hexdigest() != bun_pin["license_sha256"]:
        raise ValueError("wrong Bun licence")
    meld = (licenses / "Meld-THIRD_PARTY_NOTICES.md").read_text()
    if "### svelte " not in meld or "Svelte Contributors" not in meld:
        raise ValueError("missing Svelte runtime notice")
    terms = (licenses / "SpacetimeDB-LICENSE.txt").read_text()
    if terms[terms.index("Additional Use Grant:"):terms.index("Change Date:")].rstrip() not in index:
        raise ValueError("missing SpacetimeDB grant")
    notices = (licenses / "THIRD_PARTY_NOTICES.md").read_text()
    for program, packages in programs.items():
        table = notices.split(f"## {program}\n", 1)[1].split("\n## ", 1)[0]
        for package in packages:
            if f"\n| {package['name']} | {package['version']} | " not in table:
                raise ValueError(f"missing {program} notice for {package['id']}")
        print(f"{program}: {len(packages)} crates")
    for path in sorted(licenses.iterdir()):
        print(f"{path.name} {path.stat().st_size} bytes")


def main(action, stage, host, features, bun, version):
    stage, host = Path(stage), Path(host)
    licenses = stage / "licenses"
    if action == "verify":
        os.environ["CARGO_NET_OFFLINE"] = "true"
    elif action != "generate":
        raise ValueError(action)
    if bun != "1.4.3" or output(host, "git", "rev-parse", "HEAD") != UPSTREAM:
        raise ValueError("review SOURCE-ACCESS.md for new Bun or SpacetimeDB pin")
    for root, pins in [(host, {"v8": "145.0.0", "openssl-src": "300.5.3+3.5.4",
                               "tracy-client-sys": "0.22.2", "zstd-sys": "2.1.1+zstd.1.5.7",
                               "tikv-jemalloc-sys": "0.6.1+5.3.0-1-ge13ca993e8ccb9ba9847cc330696e02839f328f7",
                               "cranelift-codegen": "0.126.1", "wasmtime-internal-cranelift": "39.0.1"}),
                       (Path("."), {"libsqlite3-sys": "0.39.1"})]:
        lock = (root / "Cargo.lock").read_text()
        for name, pin in pins.items():
            if f'name = "{name}"\nversion = "{pin}"' not in lock:
                raise ValueError(f"review native notices for {name}")
    revision = Path(".lyracore-cli-rev").read_text().strip()
    programs = inventory(cli_source(revision), host, features)
    expected = {name: (HERE / "files" / name).read_bytes() for name in STATIC}
    expected.update(npm(stage))
    expected["SOURCE-ACCESS.md"] = source_access(programs, version, revision).encode()
    expected["THIRD_PARTY_NOTICES.md"] = render(programs).encode()
    if action == "generate":
        for name, data in expected.items():
            (licenses / name).write_bytes(data)
    else:
        for name in ["LICENSE-MIT", "LICENSE-APACHE"]:
            expected[name] = Path(name).read_bytes()
        expected["SpacetimeDB-LICENSE.txt"] = (host / "LICENSE.txt").read_bytes()
        if Path("native-host/SpacetimeDB-LICENSE.txt").read_bytes() != expected["SpacetimeDB-LICENSE.txt"]:
            raise ValueError("native-host/SpacetimeDB-LICENSE.txt is not the pinned SpacetimeDB's licence")
        verify(licenses, expected, programs)


if __name__ == "__main__":
    main(*sys.argv[1:])
