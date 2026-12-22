#!/usr/bin/env python3
"""Build the local `origins/` tree from the engine trees, voice archives and
old sound-pack tarballs. Idempotent: it rewrites generated files and reuses
cached clips by content hash."""

import concurrent.futures
import hashlib
import io
import json
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tarfile
import tempfile
import unicodedata

ROOT = Path(__file__).resolve().parent.parent
ORIGINS = ROOT / "origins"
ARCHIVE = ROOT / "tmp" / "workspace-archive"
PACK_TARS = ROOT / "profiles" / "pack"
RELEASE_TTS = ROOT / "backend" / "target" / "release" / "bm-tts"

ENGINES = ("vieneu", "chatterbox", "pocket")
VOICE_PACKS = {
    "beyond-myriads": ("vi-VN", ("dan-truyen", "dong-vat", "phim-cu")),
    "vampire-princess-rose-colored-dream": (
        "en-US",
        ("e-game", "j-game", "narrator"),
    ),
}
PROFILES = (
    "female+young",
    "female+adult",
    "female+old",
    "male+young",
    "male+adult",
    "male+old",
)
DROP_TAGS = {"english", "japanese"}

DRIVER = r'''#!/usr/bin/env python3
"""JSON-lines driver for one bm-tts engine folder.

The sidecar is started only on the first `speak`, under a supervisor that
stops it when this driver dies. `prepare` accepts a voice pack voice that the
sidecar already knows from models/voices.json."""

import base64
import io
import json
import os
import socket
import subprocess
import sys
import time
import urllib.error
import urllib.request
import wave


def send(value):
    sys.stdout.write(json.dumps(value, separators=(",", ":")) + "\n")
    sys.stdout.flush()


def fail(message, code="bad_request"):
    send({"ok": False, "error": str(message), "code": code})


def engine_languages():
    return ["vi-VN"] if os.path.isfile("models/sea_g2p.bin") else ["en-US"]


def preset_voices():
    with open("models/voices.json", encoding="utf-8") as f:
        doc = json.load(f)
    return doc.get("presets") or {}


class Sidecar:
    def __init__(self):
        self.proc = None
        self.port = None

    def start(self):
        if self.proc is not None and self.proc.poll() is None:
            return
        sock = socket.socket()
        sock.bind(("127.0.0.1", 0))
        port = sock.getsockname()[1]
        sock.close()
        cmd = [
            "./runtime/bm-tts",
            "--bind",
            "127.0.0.1",
            "--port",
            str(port),
            "--models",
            "models",
            "--voices",
            "models/voices.json",
        ]
        if os.path.isfile("models/sea_g2p.bin"):
            cmd += ["--codec", "models", "--dict", "models/sea_g2p.bin"]
        self.proc = subprocess.Popen(
            [sys.executable, "runtime/supervise.py", str(os.getpid())] + cmd,
            stdout=sys.stderr,
            stderr=sys.stderr,
        )
        self.port = port
        deadline = time.time() + 180
        base = f"http://127.0.0.1:{port}"
        while time.time() < deadline:
            if self.proc.poll() is not None:
                raise RuntimeError(
                    f"the bm-tts sidecar exited with code {self.proc.returncode}"
                )
            try:
                with urllib.request.urlopen(base + "/health", timeout=2) as answer:
                    if answer.status == 200:
                        return
            except Exception:
                pass
            time.sleep(0.5)
        raise RuntimeError("the bm-tts sidecar did not become ready in 180 s")

    def post(self, path, body, timeout=300):
        request = urllib.request.Request(
            f"http://127.0.0.1:{self.port}{path}",
            data=json.dumps(body).encode(),
            headers={"content-type": "application/json"},
        )
        return urllib.request.urlopen(request, timeout=timeout)

    def stop(self):
        if self.proc is None:
            return
        if self.proc.poll() is None and self.port is not None:
            try:
                self.post("/shutdown", {}, timeout=3).read()
            except Exception:
                pass
            try:
                self.proc.wait(timeout=5)
            except Exception:
                self.proc.kill()
        self.proc = None
        self.port = None


SIDECAR = Sidecar()


def describe():
    send(
        {
            "ok": True,
            "languages": engine_languages(),
            "tokens": [],
            "moods": {},
            "seed": True,
            "format": "wav",
            "chars_per_second": {"min": 1.0, "max": 1000.0},
            "accepts": {"clips": True, "prompt": False},
        }
    )


def voices():
    path = "voices_tags.json"
    listed = []
    if os.path.isfile(path):
        with open(path, encoding="utf-8") as f:
            listed = json.load(f)
    send({"ok": True, "voices": listed})


def prepare(request):
    voice = request.get("voice")
    material = request.get("material") or {}
    if not isinstance(voice, str) or not voice:
        return fail("prepare needs a voice", "bad_request")
    if not material.get("clips") and not material.get("prompt"):
        return fail("prepare needs clips or a prompt", "bad_material")
    try:
        presets = preset_voices()
    except Exception as error:
        return fail(error, "bad_material")
    if voice not in presets:
        return fail(
            f"voice {voice!r} is not enrolled in models/voices.json", "bad_material"
        )
    send({"ok": True, "state": {"voice": voice}, "ready": True})


def status(request):
    send({"ok": True, "state": request.get("state"), "ready": True})


def speak(request):
    voice = request.get("voice")
    text = request.get("text")
    if not isinstance(voice, str) or not voice:
        return fail("speak needs a voice")
    if not isinstance(text, str) or not text.strip():
        return fail("speak needs text")
    try:
        SIDECAR.start()
        controls = request.get("controls") or {}
        temperature = controls.get("temperature", 0.8)
        if not isinstance(temperature, (int, float)):
            temperature = 0.8
        body = {
            "text": text,
            "voice": voice,
            "temperature": float(temperature),
        }
        seed = request.get("seed")
        if isinstance(seed, int):
            body["seed"] = seed
        expression = controls.get("expression")
        if isinstance(expression, list):
            body["expression"] = [tag for tag in expression if isinstance(tag, str)]
        with SIDECAR.post("/infer", body) as answer:
            audio = answer.read()
    except urllib.error.HTTPError as error:
        detail = error.read().decode("utf-8", "replace")
        try:
            detail = json.loads(detail).get("error", detail)
        except Exception:
            pass
        code = "bad_request" if 400 <= error.code < 500 else "bad_audio"
        return fail(detail, code)
    except Exception as error:
        return fail(error, "transport")
    try:
        with wave.open(io.BytesIO(audio), "rb") as wav:
            duration = wav.getnframes() / float(wav.getframerate())
    except Exception:
        duration = None
    result = {
        "ok": True,
        "audio": base64.b64encode(audio).decode("ascii"),
        "format": "wav",
    }
    if duration and duration > 0:
        result["duration"] = duration
    send(result)


def main():
    try:
        for line in sys.stdin:
            line = line.strip()
            if not line:
                continue
            try:
                request = json.loads(line)
                op = request.get("op")
                if op == "describe":
                    describe()
                elif op == "voices":
                    voices()
                elif op == "prepare":
                    prepare(request)
                elif op == "status":
                    status(request)
                elif op == "speak":
                    speak(request)
                else:
                    fail(f"unknown op {op!r}", "bad_request")
            except Exception as error:
                fail(error, "transport")
    finally:
        SIDECAR.stop()


if __name__ == "__main__":
    main()
'''

SUPERVISE = r'''#!/usr/bin/env python3
"""Runs the sidecar and stops it when its parent driver is gone."""

import os
import subprocess
import sys
import time


def alive(pid):
    try:
        os.kill(pid, 0)
        return True
    except OSError:
        return False


parent = int(sys.argv[1])
child = subprocess.Popen(sys.argv[2:])
try:
    while child.poll() is None:
        if not alive(parent):
            child.terminate()
            try:
                child.wait(timeout=3)
            except Exception:
                child.kill()
            break
        time.sleep(0.5)
finally:
    if child.poll() is None:
        child.kill()
        child.wait()
'''


def lua(value):
    if value is None:
        return "nil"
    if value is True:
        return "true"
    if value is False:
        return "false"
    if isinstance(value, (int, float)):
        return repr(value)
    if isinstance(value, str):
        return json.dumps(value, ensure_ascii=False)
    if isinstance(value, (list, tuple)):
        return "{ " + ", ".join(lua(item) for item in value) + " }"
    if isinstance(value, dict):
        return "{ " + ", ".join(f"{key} = {lua(item)}" for key, item in value.items()) + " }"
    raise TypeError(type(value))


def sha256(path):
    digest = hashlib.sha256()
    with open(path, "rb") as f:
        for chunk in iter(lambda: f.read(1 << 20), b""):
            digest.update(chunk)
    return digest.hexdigest()


def hardlink_or_copy(source, dest):
    dest.parent.mkdir(parents=True, exist_ok=True)
    if dest.exists():
        return
    try:
        os.link(source, dest)
    except OSError:
        shutil.copy2(source, dest)


def move_engines():
    for name in ENGINES:
        old = ROOT / "engines" / name
        new = ORIGINS / "engines" / name
        if old.is_dir() and not new.exists():
            new.parent.mkdir(parents=True, exist_ok=True)
            shutil.move(str(old), str(new))
    old = ROOT / "engines"
    if old.is_dir():
        try:
            old.rmdir()
        except OSError:
            pass


def setup_engine(name):
    folder = ORIGINS / "engines" / name
    models = folder / "models"
    if not (models / "voices.json").is_file():
        return None
    if name not in ("vieneu", "chatterbox"):
        return f"{name}: weights only (bm-tts has no pocket feature in this build)"
    runtime = folder / "runtime"
    runtime.mkdir(parents=True, exist_ok=True)
    for filename, text in (("driver.py", DRIVER), ("supervise.py", SUPERVISE)):
        path = runtime / filename
        path.write_text(text, encoding="utf-8")
        path.chmod(0o755)
    target = runtime / "bm-tts"
    if target.exists() or target.is_symlink():
        target.unlink()
    try:
        os.link(RELEASE_TTS, target)
    except OSError:
        shutil.copy2(RELEASE_TTS, target)
    target.chmod(0o755)
    (folder / "model.lua").write_text(
        "return {\n"
        f'  name = "{name}",\n'
        '  runtime = { command = { "python3", "runtime/driver.py" } },\n'
        "}\n",
        encoding="utf-8",
    )
    with open(models / "voices.json", encoding="utf-8") as f:
        presets = json.load(f).get("presets") or {}
    listed = []
    if name == "vieneu":
        for key, entry in sorted(presets.items()):
            if "/" in key:
                continue
            tags = []
            gender = entry.get("gender")
            if gender:
                tags.append(gender)
            tags.append("adult")
            if entry.get("style") == "doc_truyen":
                tags.append("narrator")
            listed.append({"id": key, "name": key, "tags": sorted(set(tags))})
    (folder / "voices_tags.json").write_text(
        json.dumps(listed, ensure_ascii=False, indent=2) + "\n", encoding="utf-8"
    )
    return f"{name}: {len(listed)} driver voices"


def clip_for(folder, slug):
    clones = folder / "clones" / slug
    if not clones.is_dir():
        return None
    for name in ("vieneu-clean.wav", "reference-clean.wav"):
        path = clones / name
        if path.is_file():
            return path
    wavs = sorted(clones.glob("*.wav"))
    return wavs[0] if wavs else None


def setup_voice_packs():
    count = 0
    for workspace, (language, packs) in VOICE_PACKS.items():
        base = ARCHIVE / workspace / "voices"
        for pack in packs:
            source = base / pack
            preset_path = source / "preset.json"
            if not preset_path.is_file():
                print(f"warning: no voice preset at {preset_path}", file=sys.stderr)
                continue
            with open(preset_path, encoding="utf-8") as f:
                preset = json.load(f)
            dest = ORIGINS / "voices" / pack
            clips = dest / "clips"
            clips.mkdir(parents=True, exist_ok=True)
            voices = []
            for item in preset.get("voices", []):
                slug = item.get("voice")
                clip = clip_for(source, slug) if slug else None
                if clip is None:
                    print(f"warning: no clip for {pack}/{slug}", file=sys.stderr)
                    continue
                digest = sha256(clip)
                target = clips / digest
                if not target.exists():
                    shutil.copy2(clip, target)
                tags = sorted(
                    {tag for tag in item.get("tags", []) if tag not in DROP_TAGS}
                )
                voice_id = f"{pack}/{slug}"
                if pack == "dan-truyen":
                    tags = sorted(set(tags) | {"narrator"})
                    if slug == "unnamed-1":
                        tags = sorted(set(tags) | {"system"})
                if pack == "narrator":
                    tags = sorted(set(tags) | {"narrator"})
                    if slug == "unnamed-2":
                        tags = sorted(set(tags) | {"system"})
                voices.append(
                    {
                        "id": voice_id,
                        "tags": tags,
                        "clips": [{"hash": digest, "format": "wav"}],
                    }
                )
            lines = [
                "return {",
                f"  name = {lua(pack)},",
                f"  language = {lua(language)},",
                "  voices = {",
            ]
            for voice in voices:
                lines.append(
                    "    { id = "
                    + lua(voice["id"])
                    + ", tags = "
                    + lua(voice["tags"])
                    + ", clips = { { hash = "
                    + lua(voice["clips"][0]["hash"])
                    + ', format = "wav" } } },'
                )
                count += 1
            lines += ["  },", "}", ""]
            (dest / "manifest.lua").write_text("\n".join(lines), encoding="utf-8")
    return count


def ffprobe(path):
    result = subprocess.run(
        [
            "ffprobe",
            "-v",
            "error",
            "-show_entries",
            "format=duration",
            "-of",
            "default=nw=1:nk=1",
            str(path),
        ],
        capture_output=True,
        text=True,
    )
    if result.returncode != 0:
        return None
    try:
        value = float(result.stdout.strip())
        return value if value > 0 else None
    except ValueError:
        return None


def setup_sound_packs():
    tar_files = sorted(
        path for path in PACK_TARS.glob("*.tar.zst") if path.name != "--help.tar.zst"
    )
    durations = {}
    summary = []
    for archive in tar_files:
        name = archive.name[: -len(".tar.zst")]
        with tempfile.TemporaryDirectory(prefix=f"pack-{name}-") as temp:
            subprocess.run(
                [
                    "tar",
                    "--use-compress-program=unzstd",
                    "-xf",
                    str(archive),
                    "-C",
                    temp,
                ],
                check=True,
            )
            assets = Path(temp) / "assets"
            dest = ORIGINS / "packs" / name
            files_dir = dest / "assets" / "files"
            files_dir.mkdir(parents=True, exist_ok=True)
            entries = []
            missing = 0
            for pool_name, mode in (
                ("effect-pool.json", "bed"),
                ("music-pool.json", "music"),
                ("inject-pool.json", "hit"),
            ):
                pool_path = assets / pool_name
                if not pool_path.is_file():
                    continue
                with open(pool_path, encoding="utf-8") as f:
                    pool = json.load(f)
                for entry_id, raw in pool.items():
                    if entry_id.startswith("_") or not isinstance(raw, dict):
                        continue
                    found = []
                    for relative in raw.get("files", []):
                        source = assets / relative
                        if not source.is_file():
                            missing += 1
                            continue
                        digest = sha256(source)
                        if digest not in durations:
                            durations[digest] = ffprobe(source)
                        duration = durations[digest]
                        if not duration:
                            missing += 1
                            continue
                        hardlink_or_copy(source, files_dir / digest)
                        found.append(
                            {
                                "hash": digest,
                                "duration": round(duration, 3),
                                "looped": raw.get("looped", mode != "hit")
                                if mode != "music"
                                else True,
                                "format": "mp3",
                            }
                        )
                    if not found:
                        continue
                    entry = {
                        "id": entry_id,
                        "mode": mode,
                        "tags": raw.get("tags", []),
                        "files": found,
                    }
                    if raw.get("negative_tags"):
                        entry["negative_tags"] = raw["negative_tags"]
                    if raw.get("level") is not None:
                        entry["level"] = raw["level"]
                    if raw.get("hold") is not None:
                        entry["hold"] = raw["hold"]
                    entries.append(entry)
            lines = ["return {"]
            for entry in entries:
                head = (
                    "  { id = "
                    + lua(entry["id"])
                    + ", mode = "
                    + lua(entry["mode"])
                    + ", tags = "
                    + lua(entry["tags"])
                )
                if "negative_tags" in entry:
                    head += ", negative_tags = " + lua(entry["negative_tags"])
                parts = [
                    "{ hash = "
                    + lua(item["hash"])
                    + ", duration = "
                    + lua(item["duration"])
                    + ", looped = "
                    + lua(item["looped"])
                    + ', format = "mp3" }'
                    for item in entry["files"]
                ]
                head += ", files = { " + ", ".join(parts) + " }"
                if "level" in entry:
                    head += ", level = " + lua(entry["level"])
                if "hold" in entry:
                    head += ", hold = " + lua(entry["hold"])
                lines.append(head + " },")
            lines += ["}", ""]
            (dest / "assets" / "sounds.lua").write_text(
                "\n".join(lines), encoding="utf-8"
            )
            (dest / "manifest.lua").write_text(
                "return {\n"
                f"  name = {lua(name)},\n"
                '  assets = "assets/",\n'
                "}\n",
                encoding="utf-8",
            )
            summary.append(f"{name}: {len(entries)} entries, {missing} missing files")
    return summary


def fold_table():
    table = {}
    for code in range(0x00C0, 0x1EF9 + 1):
        char = chr(code)
        lower = char.lower()
        decomposed = unicodedata.normalize("NFD", lower)
        base = "".join(c for c in decomposed if not unicodedata.combining(c))
        if lower == "đ":
            base = "d"
        if base != lower and base.isascii():
            table[lower] = base
            table[char] = base
    return table


def normalize_lua():
    table = fold_table()
    entries = ", ".join(
        f"[{lua(key)}] = {lua(value)}" for key, value in sorted(table.items())
    )
    return (
        "local FOLD = { " + entries + " }\n"
        "return {\n"
        "  anonymous = " + lua(PROFILES) + ",\n"
        "  normalize = function(text)\n"
        "    local out = {}\n"
        "    for _, code in utf8.codes(text) do\n"
        "      local ch = utf8.char(code)\n"
        "      out[#out + 1] = FOLD[ch] or ch:lower()\n"
        "    end\n"
        "    return table.concat(out)\n"
        "  end,\n"
        "}\n"
    )


def setup_adapters():
    for language in ("vi-VN", "en-US"):
        folder = ORIGINS / "adapters" / language
        folder.mkdir(parents=True, exist_ok=True)
        (folder / "manifest.lua").write_text(
            "return {\n"
            f"  name = {lua(language)},\n"
            "}\n",
            encoding="utf-8",
        )
        if language == "vi-VN":
            source = normalize_lua()
        else:
            source = (
                "return {\n"
                "  anonymous = " + lua(PROFILES) + ",\n"
                "  normalize = function(text)\n"
                "    return text:lower()\n"
                "  end,\n"
                "}\n"
            )
        (folder / "vocab.lua").write_text(source, encoding="utf-8")


def setup_provider():
    providers = {
        "openrouter": """return {
  name = "openrouter",
  runtime = { kind = "http", wire = "openai-chat" },
  endpoint = { base = "https://openrouter.ai/api/v1", auth = { secret = "OPENROUTER_API_KEY" } },
  models = { "poolside/laguna-s-2.1:free" },
  capabilities = { json = "schema", context = 131072, reasoning = { max = 8000, default = 0 } },
  policy = { timeout = 120, transport_retries = 3, backoff = { 2, 30 }, breaker = { fails = 5, skip = 300 } },
}
""",
        "gemini": """return {
  name = "gemini",
  runtime = { kind = "http", wire = "openai-chat" },
  endpoint = { base = "https://generativelanguage.googleapis.com/v1beta/openai", auth = { secret = "GEMINI_API_KEY" } },
  models = { "gemini-3.5-flash-lite" },
  capabilities = { json = "schema", context = 131072, reasoning = { max = 8000, default = 0 } },
  policy = { timeout = 120, transport_retries = 3, backoff = { 2, 30 }, breaker = { fails = 5, skip = 300 } },
}
""",
    }
    for name, manifest in providers.items():
        folder = ORIGINS / "engines" / name
        folder.mkdir(parents=True, exist_ok=True)
        (folder / "model.lua").write_text(manifest, encoding="utf-8")


def tag_counts():
    counts = {}
    for engine in ("vieneu", "chatterbox"):
        path = ORIGINS / "engines" / engine / "voices_tags.json"
        if not path.is_file():
            continue
        voices = json.loads(path.read_text(encoding="utf-8"))
        for profile in PROFILES:
            required = set(profile.split("+"))
            counts.setdefault(engine, {})[profile] = sum(
                1 for voice in voices if required <= set(voice.get("tags", []))
            )
    for manifest in sorted((ORIGINS / "voices").glob("*/manifest.lua")):
        text = manifest.read_text(encoding="utf-8")
        for line in text.splitlines():
            if "voice_pack" in line:
                continue
    return counts


def main():
    ORIGINS.mkdir(parents=True, exist_ok=True)
    move_engines()
    for engine in ("vieneu", "chatterbox"):
        print(setup_engine(engine))
    print(setup_engine("pocket"))
    print(f"voice pack voices: {setup_voice_packs()}")
    for line in setup_sound_packs():
        print(line)
    setup_adapters()
    setup_provider()
    print("adapters: vi-VN, en-US")
    print("providers: openrouter, gemini")


if __name__ == "__main__":
    main()
