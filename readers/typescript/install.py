"""Stage the reader with a compiler for trees that have none of their own."""

import hashlib
import shutil
import sys
import tarfile
import urllib.request
from pathlib import Path

URL = "https://registry.npmjs.org/typescript/-/typescript-6.0.3.tgz"
SUM = "33cd0ee1beaa8c9e9d15a9da836c62ddea4c34a42d7c2d349dbc80d94165d22a"

folder = Path(sys.argv[1])
folder.mkdir(exist_ok=True, parents=True)
archive = folder.parent / URL.split("/")[-1]
if not archive.is_file() or hashlib.sha256(archive.read_bytes()).hexdigest() != SUM:
    with urllib.request.urlopen(URL, timeout=60) as source:
        data = source.read()
    if hashlib.sha256(data).hexdigest() != SUM:
        sys.exit(f"The download of {URL} does not have the expected SHA-256.")
    archive.write_bytes(data)

with tarfile.open(archive) as package:
    for item in package:
        name = Path(item.name).name
        if name in ("LICENSE.txt", "ThirdPartyNoticeText.txt", "typescript.js") or name.endswith(".d.ts"):
            (folder / name).write_bytes(package.extractfile(item).read())
for name in ("forma-typescript.cjs", "forma-typescript.sha256"):
    shutil.copy2(Path(__file__).with_name(name), folder)
