"""Collect license texts from the exact Rust dependencies in this build."""
from pathlib import Path
import subprocess
import json


def output(*args):
    return subprocess.check_output(args, text=True)


host = next(line.split()[1] for line in output("rustc", "-vV").splitlines()
            if line.startswith("host:"))
metadata = json.loads(output("cargo", "metadata", "--locked", "--offline",
                             "--format-version", "1", "--filter-platform", host))
deps = set(output("cargo", "tree", "--locked", "--offline", "--edges", "normal,build",
                  "--prefix", "none", "--format", "{p}").splitlines())
for package in metadata["packages"]:
    name = f'{package["name"]} v{package["version"]}'
    if not package["source"] or not any(d.split(" (")[0] == name for d in deps):
        continue
    path = Path(package["manifest_path"]).parent
    print(name, package["license"], sep=" · ")
    files = sorted(path.glob("LICENSE-MIT*")) or sorted(path.glob("LICENSE*"))
    if not files:
        raise ValueError(f"Missing license text: {name}")
    for file in sorted(set(files + list(path.glob("LICENSE-UNICODE*")) + list(path.glob("NOTICE*")))):
        print(file.read_text(), end="\n\n")
