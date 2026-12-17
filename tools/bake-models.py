#!/usr/bin/env python3
"""Bake a flat `models/` directory out of the Hugging Face cache.

The weights arrive from HF in a content-addressed layout — `blobs/<sha256>` with
a `snapshots/<rev>/` tree of symlinks, plus a `.no_exist/` record of what was
asked for and absent. That is an implementation detail of `huggingface_hub`, and
shipping it means every worker has to reason about symlinks and revisions to find
a file it already knows the name of.

This flattens it: named files, one directory, plus a manifest of sizes and
hashes. Two consequences worth stating:

* **Provisioning can rsync it.** A worker needs no internet, no `hf_xel`, no
  `huggingface_hub` — the host resolves the model once and pushes the bytes.
* **The `.data` files must keep their names and stay beside their `.onnx`.** An
  ONNX graph with external weights refers to them by a relative path baked into
  the graph, so moving one without the other produces a load error that names
  neither.

Everything lands in **one** directory, codec included: the codec's filenames do
not collide with the backbone's, and a single path is one fewer thing for
provisioning and the server's CLI to get wrong.

    python3 tools/bake-models.py [--out engines/vieneu/models] [--check]

`--check` re-hashes an existing bake and reports drift without writing anything.

The default lands in **VieNeu's own tree**, `engines/vieneu/models/`, which is
where the sidecar resolves its weights from (`Layout::models_dir`). A second
engine's bake would go to `engines/<its-name>/models/` by the same rule.
"""
from __future__ import annotations

import argparse
import hashlib
import json
import pathlib
import shutil
import sys

HF = pathlib.Path.home() / ".cache/huggingface/hub"
BACKBONE = "models--pnnbao-ump--VieNeu-TTS-v3-Turbo"
CODEC = "models--OpenMOSS-Team--MOSS-Audio-Tokenizer-Nano-ONNX"

# The backbone's own files live in the `onnx_update` subfolder; the speaker
# encoder and denoiser sit at the repository root.
BACKBONE_SUB = [
    "onnx_update/vieneu_prefill.onnx",
    "onnx_update/vieneu_decode_step.onnx",
    "onnx_update/vieneu_acoustic_cached.onnx",
    "onnx_update/vieneu_backbone_shared.data",
    "onnx_update/vieneu_v3_heads.npz",
    "onnx_update/config.json",
    "onnx_update/tokenizer.json",
    "speaker_encoder.onnx",
    "denoiser.onnx",
]
CODEC_FILES = [
    "moss_audio_tokenizer_decode_full.onnx",
    "moss_audio_tokenizer_decode_shared.data",
    "moss_audio_tokenizer_decode_step.onnx",
    "moss_audio_tokenizer_encode.onnx",
    "moss_audio_tokenizer_encode.data",
    "codec_browser_onnx_meta.json",
]

# Not from HF: the G2P dictionary and the voice roster.
DICT = pathlib.Path(
    "backend/vendor/sea-g2p/python/sea_g2p/sea_g2p.bin"
)
DICT_FALLBACKS = [
    pathlib.Path(".venv/lib/python3.12/site-packages/sea_g2p/sea_g2p.bin"),
]
STORE = pathlib.Path(
    ".venv/lib/python3.12/site-packages/vieneu/assets/voices_v3_turbo.json"
)

# Copied into the bake but deliberately **not** recorded in the manifest.
#
# `models/voices.json` is the voice roster, and unlike everything else here it is
# not a bake output. Two reasons it cannot be one:
#
#   * `pool::bake_missing_voices` rewrites it on the inductor during provisioning
#     whenever the clone manifest names a voice the store lacks, so its bytes are
#     expected to change without a re-bake; and
#   * its source is a *pip-installed package* (`vieneu`), not a pinned revision —
#     which is why it is the one entry out of seventeen that had drifted here.
#
# A recorded `bytes` + `sha256` therefore describe a file the manifest cannot
# stand behind. Recording it cost two things: `--check` reported a spurious
# CHANGED after any enrollment, and every consumer had to special-case one entry
# (the artifact publish gate, and the `sha256sum -c` list provisioning writes).
# A receipt that is occasionally wrong is worse than a receipt that omits a
# field, so `voices.json` is copied for the sidecar to load and left out of the
# record entirely.
#
# What it is no longer covered by: `--check`. Its presence is checked instead by
# the sidecar at startup, the remote roster check in `provision`, and
# `bake_missing_voices`, which re-enrolls a declared voice the store has lost.
DERIVED = {"voices.json"}

ROOT = pathlib.Path(__file__).resolve().parent.parent


def snapshot(repo: str) -> pathlib.Path | None:
    """The newest revision of `repo`, or `None` when the cache does not hold it.

    `None` is not an error: a machine that only has a bake (not the HF cache it
    came from) can still grow that bake — see the keep rule in `main`.
    """
    d = HF / repo / "snapshots"
    if not d.is_dir():
        return None
    revs = sorted(p for p in d.iterdir() if p.is_dir())
    if not revs:
        return None
    if len(revs) > 1:
        print(f"  note: {len(revs)} revisions of {repo}, using {revs[-1].name[:8]}")
    return revs[-1]


def sha256(p: pathlib.Path) -> str:
    h = hashlib.sha256()
    with open(p, "rb") as fh:
        for block in iter(lambda: fh.read(1 << 20), b""):
            h.update(block)
    return h.hexdigest()


def main() -> int:
    ap = argparse.ArgumentParser()
    ap.add_argument("--out", default="engines/vieneu/models")
    ap.add_argument("--check", action="store_true")
    ap.add_argument(
        "--laya",
        default="",
        help="Directory holding the declared-sound judge: the ONNX graph, its "
        ".data beside it, and a tokenizer/ tree. Baked under laya/ and verified "
        "with the rest; omit it and the boxes simply answer no verdicts.",
    )
    args = ap.parse_args()
    out = (ROOT / args.out).resolve()

    manifest_path = out / "manifest.json"
    if args.check:
        if not manifest_path.is_file():
            sys.exit(f"no manifest at {manifest_path}; nothing to check")
        man = json.loads(manifest_path.read_text())
        bad = 0
        for name, want in man["files"].items():
            p = out / name
            if not p.is_file():
                print(f"  MISSING {name}")
                bad += 1
                continue
            got = sha256(p)
            if got != want["sha256"]:
                print(f"  CHANGED {name}\n    want {want['sha256']}\n    got  {got}")
                bad += 1
        print(f"{len(man['files']) - bad}/{len(man['files'])} files match the manifest")
        return 1 if bad else 0

    if out.exists() and any(out.iterdir()):
        print(f"{out} is not empty; files will be overwritten")

    bb = snapshot(BACKBONE)
    cd = snapshot(CODEC)
    if bb is None or cd is None:
        print("  note: no HF cache for the backbone/codec here — keeping what the bake already holds")
    out.mkdir(parents=True, exist_ok=True)

    plan: list[tuple[pathlib.Path | None, str]] = []
    for rel in BACKBONE_SUB:
        plan.append((bb / rel if bb else None, pathlib.Path(rel).name))
    for rel in CODEC_FILES:
        plan.append((cd / rel if cd else None, rel))

    dict_src = ROOT / DICT
    if not dict_src.is_file():
        dict_src = next((ROOT / p for p in DICT_FALLBACKS if (ROOT / p).is_file()), None)
    if dict_src is None and not (out / "sea_g2p.bin").is_file():
        sys.exit(
            "no sea_g2p.bin found. Install sea-g2p==0.9.1, or fetch it from the "
            "pinned upstream commit (hash in backend/vendor/sea-g2p/VENDORED.md)."
        )
    plan.append((dict_src, "sea_g2p.bin"))
    plan.append((ROOT / STORE, "voices.json"))

    if args.laya:
        laya = pathlib.Path(args.laya).expanduser().resolve()
        if not laya.is_dir():
            sys.exit(f"--laya is not a directory: {laya}")
        # Under its own tree: the graph's basename would otherwise have to dodge
        # the backbone's, and the tokenizer is a directory of its own.
        found = [
            (p, str(pathlib.Path("laya") / p.relative_to(laya)))
            for p in sorted(laya.rglob("*"))
            if p.is_file()
        ]
        if not found:
            sys.exit(f"--laya holds no files: {laya}")
        plan.extend(found)

    # What this bake already records. A source that has disappeared does not
    # erase a file that is present and recorded — an operator growing a bake
    # with `--laya` has no HF cache — and `--check` is what proves the bytes.
    prev: dict = json.loads(manifest_path.read_text()) if manifest_path.is_file() else {}
    recorded: dict[str, dict] = prev.get("files", {})

    files: dict[str, dict] = {}
    total = 0
    for src, name in plan:
        if src is None or not src.is_file():
            if (out / name).is_file() and name in DERIVED:
                print(f"  keep      {name} (derived, source gone)")
                continue
            if (out / name).is_file() and name in recorded:
                files[name] = recorded[name]
                total += recorded[name]["bytes"]
                print(f"  {recorded[name]['bytes'] / 1048576:8.1f} MB  {name}  (kept, source gone)")
                continue
            # Optional: the encoder and denoiser are only needed for cloning, and
            # a missing one should not stop a preset-only bake.
            optional = name in ("speaker_encoder.onnx", "denoiser.onnx", "codec_browser_onnx_meta.json")
            print(f"  {'skip' if optional else 'MISSING'} {name}{f' ({src})' if src else ''}")
            if not optional:
                return 1
            continue
        dst = out / name
        if dst.parent != out:
            dst.parent.mkdir(parents=True, exist_ok=True)
        shutil.copy2(src, dst)
        # The Hub cache keeps blobs read-only and copy2 keeps the mode, so the
        # next bake would fail writing over its own output.
        dst.chmod(0o644)
        size = dst.stat().st_size
        if name in DERIVED:
            # Copied, so the sidecar can load it — never recorded. See DERIVED.
            print(f"  {size / 1048576:8.1f} MB  {name}  (derived, not recorded)")
            continue
        total += size
        files[name] = {"bytes": size, "sha256": sha256(dst)}
        print(f"  {size / 1048576:8.1f} MB  {name}")

    manifest = {
        "_note": (
            "Baked by tools/bake-models.py from the Hugging Face cache. The .data "
            "files must keep these names and stay beside their .onnx: the graph "
            "refers to them by a relative path baked into the file. Verify with "
            "`python3 tools/bake-models.py --check`. `voices.json` sits in this "
            "directory but is deliberately absent from `files`: it is derived "
            "state, not a bake output (see DERIVED in the script)."
        ),
        "backbone_rev": bb.name if bb else prev.get("backbone_rev", ""),
        "codec_rev": cd.name if cd else prev.get("codec_rev", ""),
        "total_bytes": total,
        "files": files,
    }
    manifest_path.write_text(json.dumps(manifest, indent=1, ensure_ascii=False) + "\n")
    print(f"\n{len(files)} files, {total / 1048576:.0f} MB -> {out}")
    print(f"manifest: {manifest_path}")
    return 0


if __name__ == "__main__":
    sys.exit(main())
