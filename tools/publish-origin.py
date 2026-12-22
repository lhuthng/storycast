#!/usr/bin/env python3
"""Package one origin folder as a tar.zst and upload it to the R2 preset
bucket, then point latest.json at it.

Usage: tools/publish-origin.py <kind> <name> <source-dir> [version]

Kinds and their bundle prefix: engines/<name>, packs/<name>, voices/<name>,
adapters/<name>, scripts -> library/scripts/<name>. Credentials come from the
repository `.env` (R2_*)."""

import hashlib
import json
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile
import uuid
import urllib.request

ROOT = Path(__file__).resolve().parent.parent
PREFIX = {
    "engines": "engines",
    "packs": "packs",
    "voices": "voices",
    "adapters": "adapters",
    "scripts": "library/scripts",
}


def env_file():
    values = {}
    path = ROOT / ".env"
    if path.is_file():
        for line in path.read_text(encoding="utf-8").splitlines():
            line = line.strip()
            if not line or line.startswith("#") or "=" not in line:
                continue
            key, value = line.split("=", 1)
            values[key.strip()] = value.strip().strip('"').strip("'")
    return values


def setting(values, key):
    return os.environ.get(key) or values.get(key) or ""


def sha256(path):
    digest = hashlib.sha256()
    with open(path, "rb") as f:
        for chunk in iter(lambda: f.read(1 << 20), b""):
            digest.update(chunk)
    return digest.hexdigest()


def link_tree(source, dest):
    dest.mkdir(parents=True, exist_ok=True)
    for path in sorted(source.rglob("*")):
        rel = path.relative_to(source)
        target = dest / rel
        if path.is_dir():
            target.mkdir(parents=True, exist_ok=True)
        elif path.is_file():
            target.parent.mkdir(parents=True, exist_ok=True)
            try:
                os.link(path, target)
            except OSError:
                shutil.copy2(path, target)


def main():
    if len(sys.argv) not in (4, 5):
        sys.exit("usage: publish-origin.py <kind> <name> <source-dir> [version]")
    kind, name = sys.argv[1], sys.argv[2]
    source = Path(sys.argv[3]).resolve()
    version = sys.argv[4] if len(sys.argv) == 5 else ""
    if kind not in PREFIX:
        sys.exit(f"unknown kind {kind!r}: use one of {', '.join(PREFIX)}")
    if not source.is_dir():
        sys.exit(f"no source folder at {source}")
    env = env_file()
    account = setting(env, "R2_ACCOUNT_ID")
    access = setting(env, "R2_ACCESS_KEY_ID")
    secret = setting(env, "R2_SECRET_ACCESS_KEY")
    if not (account and access and secret):
        sys.exit("R2_ACCOUNT_ID, R2_ACCESS_KEY_ID and R2_SECRET_ACCESS_KEY are required")
    bucket = setting(env, "R2_BUCKET") or "storycast-presets"
    base = (setting(env, "R2_PUBLIC_BASE") or "https://storycast-presets.huuthangle.site").rstrip("/")
    endpoint = f"https://{account}.r2.cloudflarestorage.com"
    import datetime

    if not version:
        version = datetime.date.today().isoformat()
    aws_env = os.environ.copy()
    aws_env.update(
        {
            "AWS_ACCESS_KEY_ID": access,
            "AWS_SECRET_ACCESS_KEY": secret,
            "AWS_REGION": "auto",
            "AWS_DEFAULT_REGION": "auto",
        }
    )

    run_id = uuid.uuid4().hex[:10]
    stage = ROOT / "tmp" / f"publish-{run_id}"
    archive = ROOT / "tmp" / f"publish-{run_id}.tar.zst"
    latest_file = ROOT / "tmp" / f"publish-{run_id}.latest.json"
    try:
        prefix = f"{PREFIX[kind]}/{name}"
        bundle = stage / prefix
        link_tree(source, bundle)
        files = {}
        for path in sorted(bundle.rglob("*")):
            if path.is_file():
                rel = path.relative_to(stage).as_posix()
                files[rel] = sha256(path)
        manifest = {
            "name": name,
            "version": version,
            "piece": kind,
            "files": files,
            "deps": [],
        }
        (stage / "manifest.json").write_text(
            json.dumps(manifest, indent=2, sort_keys=True) + "\n", encoding="utf-8"
        )
        tree = hashlib.sha256()
        for rel in sorted(files):
            tree.update(rel.encode())
            tree.update(b"\0")
            tree.update(files[rel].encode())
            tree.update(b"\0")
        manifest_hash = tree.hexdigest()

        arcname = f"{name}.tar.zst"
        subprocess.run(
            [
                "tar",
                "--use-compress-program=zstd -q -T0 -3",
                "-cf",
                str(archive),
                "-C",
                str(stage),
                "manifest.json",
                prefix,
            ],
            check=True,
        )
        key = f"preset/{kind}/{name}/{version}/{arcname}"
        print(f"uploading {source} -> {key} ({archive.stat().st_size} bytes)", flush=True)
        subprocess.run(
            [
                "aws",
                "--endpoint-url",
                endpoint,
                "s3",
                "cp",
                str(archive),
                f"s3://{bucket}/{key}",
            ],
            check=True,
            env=aws_env,
        )
        latest = {
            "version": version,
            "manifest_hash": manifest_hash,
            "files": {
                arcname: {
                    "key": key,
                    "sha256": sha256(archive),
                    "bytes": archive.stat().st_size,
                }
            },
        }
        latest_file.write_text(json.dumps(latest, indent=2) + "\n", encoding="utf-8")
        subprocess.run(
            [
                "aws",
                "--endpoint-url",
                endpoint,
                "s3",
                "cp",
                str(latest_file),
                f"s3://{bucket}/preset/{kind}/{name}/latest.json",
                "--content-type",
                "application/json",
            ],
            check=True,
            env=aws_env,
        )
        url = f"{base}/preset/{kind}/{name}/latest.json"
        request = urllib.request.Request(url, headers={"User-Agent": "storycast-publish/1.0"})
        with urllib.request.urlopen(request, timeout=30) as answer:
            live = json.loads(answer.read())
        if live.get("manifest_hash") != manifest_hash:
            sys.exit(f"verify failed at {url}: manifest hash differs")
        print(f"published {kind}/{name} {version} ({manifest_hash[:12]})")
    finally:
        shutil.rmtree(stage, ignore_errors=True)
        archive.unlink(missing_ok=True)
        latest_file.unlink(missing_ok=True)


if __name__ == "__main__":
    main()
