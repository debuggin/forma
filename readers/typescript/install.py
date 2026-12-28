"""Stage the reader, the TypeScript compiler and the Svelte converter with their licences."""

import hashlib
import shutil
import sys
import tarfile
import urllib.request
from pathlib import Path

folder = Path(sys.argv[1])
folder.mkdir(exist_ok=True, parents=True)


def fetch(name, version, expected):
    archive = folder.parent / f"{name}-{version}.tgz"
    if not archive.is_file() or hashlib.sha256(archive.read_bytes()).hexdigest() != expected:
        url = f"https://registry.npmjs.org/{name}/-/{archive.name}"
        with urllib.request.urlopen(url, timeout=60) as source:
            data = source.read()
        if hashlib.sha256(data).hexdigest() != expected:
            sys.exit(f"The download of {url} does not have the expected SHA-256.")
        archive.write_bytes(data)
    return tarfile.open(archive)


with fetch("typescript", "6.0.3", "33cd0ee1beaa8c9e9d15a9da836c62ddea4c34a42d7c2d349dbc80d94165d22a") as package:
    for item in package:
        name = Path(item.name).name
        if name in ("LICENSE.txt", "ThirdPartyNoticeText.txt", "typescript.js") or name.endswith(".d.ts"):
            (folder / name).write_bytes(package.extractfile(item).read())

for name, version, expected, files in [
    ("svelte2tsx", "0.7.68", "b4626991eaf44e78e9081096e5ab6d0d863434228793e2fb1b64eb9fd2863a8f",
     ["dist/common.js", "svelte-shims-v4.d.ts", "LICENSE"]),
    ("svelte", "5.63.0", "c9a56d5b41bd831d2977de8d704f75277f922e6a6f0c326bfa816a6c685116ad",
     ["compiler/index.js", "LICENSE.md"]),
    ("dedent-js", "1.0.1", "9327b727b36079843be7ddab1330ca9a5e5b3ed334ef7d199b5c4ab638aa9dd5",
     ["lib/index.js", "LICENSE"]),
    ("scule", "1.3.0", "900aa1856e902a53de587ba5e302e188b060ddc854691610045e3c2a8b01f8d7",
     ["dist/index.cjs", "LICENSE"]),
]:
    with fetch(name, version, expected) as package:
        for file in files:
            target = folder / name / file
            target.parent.mkdir(parents=True, exist_ok=True)
            target.write_bytes(package.extractfile("package/" + file).read())

for name in ("forma-typescript.cjs", "forma-typescript.sha256", "forma-typescript.svelte.cjs"):
    shutil.copy2(Path(__file__).with_name(name), folder)
