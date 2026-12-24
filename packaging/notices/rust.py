"""Resolve the same package groups as lyracore build, including unified features."""

from collections import defaultdict
from hashlib import sha256
import json
from pathlib import Path
import re
import subprocess

HERE = Path(__file__).resolve().parent
SUPPLEMENTS = HERE / "supplements"
TOOLCHAIN = "1.97.1"
CARGO_SHA256 = "828980723df339d62434390e9fb8ef8831036583343ae2316b7ab5646b5c1953"
LINUX = "x86_64-unknown-linux-gnu"
WASM = "wasm32-unknown-unknown"


def output(root, *args):
    return subprocess.check_output(args, cwd=root, text=True).strip()


def verify_cargo():
    cargo = Path(output(".", "rustup", "which", "--toolchain", TOOLCHAIN, "cargo"))
    host = output(".", cargo, "-vV").split("host: ")[1].splitlines()[0]
    if host == LINUX and sha256(cargo.read_bytes()).hexdigest() != CARGO_SHA256:
        raise ValueError(f"expected official Linux x86_64 Cargo {TOOLCHAIN} at {cargo}")
    for directory in [".", "native-host"]:
        if f'channel = "{TOOLCHAIN}"' not in Path(directory, "rust-toolchain.toml").read_text():
            raise ValueError("review Rust.txt and the Cargo digest for the new Rust version")
    return host


def graph(root, packages, target=LINUX, features=()):
    def cargo(*args):
        return output(root, "cargo", f"+{TOOLCHAIN}", *args, "--locked", *features)

    metadata = json.loads(cargo("metadata", "--format-version", "1", "--filter-platform", target))
    by_key = defaultdict(list)
    for package in metadata["packages"]:
        by_key[package["name"], package["version"]].append(package)

    tree = cargo("tree", "--target", target, "--edges", "normal,no-proc-macro",
                 "--prefix", "depth", "--format", " {p}",
                 *(arg for name in packages for arg in ("-p", name)))
    # Cargo prints a repeated subtree only once, even across package roots.
    children = defaultdict(set)
    stack = []
    roots = {}
    for line in tree.splitlines():
        if not line:
            continue
        depth, name, version, *_ = line.split()
        key = name, version.removeprefix("v")
        stack = stack[:int(depth)]
        if stack:
            children[stack[-1]].add(key)
        else:
            roots[name] = key
        stack.append(key)
        if len(by_key[key]) != 1:
            raise ValueError(f"ambiguous Cargo source for {key}")
    for program in packages:
        pending = [roots[program]]
        seen = set()
        while pending:
            key = pending.pop()
            seen.add(key)
            pending.extend(children[key] - seen)
        yield program, [by_key[key][0] for key in sorted(seen)]


def inventory(cli, host, features):
    target = verify_cargo()
    return dict([
        *graph(cli, ["lyracore-cli"], target),
        *graph(".", ["lyracore-importer", "lyracore-package-delta"], target),
        *graph(".", ["lyracore-module"], WASM, ["--features", features]),
        *graph(host, ["spacetimedb-standalone", "spacetimedb-cli"], target),
    ])


def choice(expression):
    # Only the reviewed forms in the locks. A new combination needs review.
    selected = []
    for group in expression.split(" AND "):
        options = re.split(r" OR |\s*/\s*", group.strip("()"))
        for licence in ["Apache-2.0", "Apache-2.0 WITH LLVM-exception", "BSD-3-Clause",
                        "BSD-2-Clause", "MIT", "ISC", "Unicode-3.0", "Zlib", "bzip2-1.0.6",
                        "BSL-1.0", "CC0-1.0", "MPL-2.0", "CDDL-1.0", "BUSL-1.1", "Unlicense"]:
            if licence in options:
                selected.append(licence)
                break
        else:
            raise ValueError(f"review licence expression {expression}")
    return " AND ".join(selected)


def documents(root):
    for path in sorted(root.iterdir()):
        if re.match(r"(unlicen[cs]e|licen[cs]es?|copying|notice|copyright)([._-]|$)", path.name, re.I):
            if path.is_dir():
                yield from sorted(f for f in path.rglob("*") if f.is_file())
            elif "gpl" not in path.name.lower():
                yield path


# The published archives and the repositories at their .cargo_vcs_info.json
# revisions declare MIT but have no licence file or copyright line.
MIT_DECLARATIONS = {
    "base-encode-0.3.1", "css-module-lexer-0.0.15", "deno_core_icudata-0.77.0",
    "json-escape-simd-3.0.1", "sigchld-0.2.4",
}


def terms(package, bun):
    root = Path(package["manifest_path"]).parent
    key = f"{package['name']}-{package['version']}"
    files = set(documents(root))
    expression = package["license"]
    if package["license_file"]:
        path = root / package["license_file"]
        files.add(path)
        if not expression:
            text = path.read_text()
            if "SPACETIMEDB BUSINESS SOURCE LICENSE AGREEMENT" in text:
                expression = "BUSL-1.1"
            elif "Apache License" in text and "Version 2.0" in text:
                expression = "Apache-2.0"
    if bun and not expression and not package["source"]:
        if package["name"] == "bun_clap":
            expression = "Unlicense"
        else:
            return "Bun project", "MIT", ["Bun-LICENSE.md", (SUPPLEMENTS / "MIT.txt").read_text()]
    if not expression:
        raise ValueError(f"no licence for {key}")
    selected = choice(expression)
    if package["source"] and package["source"].startswith("git+"):
        files.update(documents(Path(output(root, "git", "rev-parse", "--show-toplevel"))))
    supplement = SUPPLEMENTS / f"{key}.txt"
    if key == "vsimd-0.8.0":
        supplement = SUPPLEMENTS / "base64-simd-0.8.0.txt"
    if package["repository"] == "https://github.com/oxc-project/oxc" and package["version"] == "0.112.0":
        supplement = SUPPLEMENTS / "oxc-0.112.0.txt"
    if supplement.exists():
        files.add(supplement)
    texts = sorted({file.read_text().strip() for file in files})
    if key in MIT_DECLARATIONS:
        authors = ", ".join(package["authors"]) or "no authors listed"
        texts.append(f"MIT declaration in {key}/Cargo.toml ({authors})\n{package['repository']}\n\n"
                     + (SUPPLEMENTS / "MIT.txt").read_text())
    if "Apache-2.0 WITH LLVM-exception" in selected:
        texts.append("Apache-2.0-LLVM.txt")
    elif "Apache-2.0" in selected:
        texts.append("LICENSE-APACHE")
    if "MPL-2.0" in selected:
        texts.append("MPL-2.0.txt")
    if package["name"] == "tracy-client-sys":
        texts.append("Tracy.txt")
    if not texts or not all(texts):
        raise ValueError(f"missing licence text for {key}")
    return expression, selected, texts


def render(programs, bun=False):
    sections = ["# Locked Rust dependencies", "Normal target dependencies including the package roots. "
                "The selected licence applies where the author offers alternatives. "
                "The text appendix also preserves accompanying notices and licence options."]
    if bun:
        sections.append("Bun 1.4.3, bun-v1.4.3, c6da4a4d3010e5553438c60f6bd76d981976867c. "
                        "Bun project means no crate licence field. See the upstream MIT declaration in Bun-LICENSE.md.")
    else:
        sections.append("For self_cell 1.2.2 we select Apache-2.0 in place of GPL-2.0-only. "
                        "The Native Host contains modified cranelift-codegen 0.126.1 and "
                        "wasmtime-internal-cranelift 39.0.1 (Apache-2.0 WITH LLVM-exception). "
                        "See SOURCE-ACCESS.md for the patches and Apache-2.0-LLVM.txt for the terms.")
    appendix = {}
    for program, packages in programs.items():
        rows = ["| Crate | Version | Declared | Selected | Texts |", "|---|---|---|---|---|"]
        for package in packages:
            declared, selected, texts = terms(package, bun)
            refs = []
            for text in texts:
                if "\n" not in text and text.endswith((".txt", ".md", "-APACHE")):
                    refs.append(text)
                else:
                    number = appendix.setdefault(text, len(appendix) + 1)
                    refs.append(f"[{number}](#text-{number})")
            rows.append(f"| {package['name']} | {package['version']} | {declared} | {selected} | {', '.join(refs)} |")
        sections.extend([f"## {program}", "\n".join(rows)])
    sections.extend(f"## Text {i}\n\n````text\n{text}\n````" for text, i in appendix.items())
    return "\n".join(line.rstrip() for line in "\n\n".join(sections).splitlines()) + "\n"
