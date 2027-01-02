"""Build or roll back a complete static Utrecht catalogue on a POSIX origin."""
import argparse
import fcntl
import hashlib
import json
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile
from urllib.parse import urlparse

HERE = Path(__file__).resolve().parent


def digest(path):
    with path.open("rb") as stream:
        return hashlib.file_digest(stream, "sha256").hexdigest()


def require(condition, message):
    if not condition:
        raise ValueError(message)


def build(config, stage):
    ids = {"europe", "nl", "nl-utrecht"}
    specs = json.loads(config.read_text())
    require(0 < len(specs) <= 9997, "invalid number of regions")
    for spec in specs:
        region = spec["region_id"]
        require(region not in ids and spec["name"].strip(), "duplicate or invalid region")
        ids.add(region)
        source = config.parent / spec["source"]
        require(digest(source) == spec["sha256"], "unexpected input extract")
        url = urlparse(spec["source_url"])
        require(url.scheme == "https" and url.hostname and url.username is None
                and not url.fragment, "invalid source")
        cmd = [sys.executable, HERE / "build_maps.py", source, stage]
        for field in ("region_id", "name", "version", "bounds", "overview_bounds", "source_url"):
            cmd.append("--" + field.replace("_", "-") + "=" + spec[field])
        if spec.get("filtered"):
            cmd.append("--filtered")
        subprocess.run(cmd, check=True)
    catalog = stage / "catalog.json"
    data = json.loads(catalog.read_bytes())
    sources = {spec["region_id"]: spec for spec in specs}
    for region in data["regions"]:
        if p := region["package"]:
            spec = sources[region["id"]]
            p["source_sha256"] = spec["sha256"]
            p["source_url"] = spec["source_url"]
            database = stage / p["database_url"]
            p["database_sha256"] = digest(database)
            p["database_size"] = database.stat().st_size
    (stage / "NOTICE.txt").write_text(
        "© OpenStreetMap contributors\nhttps://www.openstreetmap.org/copyright\n"
        "ODbL-1.0\nSee catalog.json for each source_url and corresponding database_url.\n")
    catalog.write_text(json.dumps(data, sort_keys=True, separators=(",", ":")) + "\n")


def validate(root, catalog, receiver):
    require(catalog.stat().st_size <= 4194304, "catalogue too large")
    data = json.loads(catalog.read_bytes())
    require(len(data["regions"]) <= 10000 and data["schema"] == 1, "invalid catalogue")
    require(data["attribution"] == "© OpenStreetMap contributors" and
            data["license"] == "ODbL-1.0" and (root / "NOTICE.txt").is_file(), "missing notice")
    for region in data["regions"]:
        if not (p := region["package"]):
            continue
        path = root / p["url"]
        report = json.loads(subprocess.check_output([receiver, "--verify", path]))
        require(report["region_id"] == region["id"] and
                all(report[k] == p[k] for k in ("size", "sha256", "version")) and
                p["size"] <= 512 * 1024**2, "package identity mismatch")
        database = root / p["database_url"]
        require(database.stat().st_size == p["database_size"] > 0 and
                digest(database) == p["database_sha256"], "database mismatch")


def publish(destination, receiver, config=None, rollback=None):
    destination.mkdir(parents=True, exist_ok=True)
    lockfile = destination.parent / ("." + destination.name + ".lock")
    with tempfile.TemporaryDirectory(dir=destination.parent) as tmp, lockfile.open("a") as lock:
        fcntl.flock(lock, fcntl.LOCK_EX)
        stage = Path(tmp)
        if rollback:
            require(len(rollback) == 64 and all(c in "0123456789abcdef" for c in rollback),
                    "expected snapshot SHA-256")
            catalog = destination / f"catalog-{rollback}.json"
            require(digest(catalog) == rollback, "snapshot mismatch")
        else:
            build(config, stage)
            candidate = stage / "catalog.json"
            validate(stage, candidate, receiver)
            catalog = destination / f"catalog-{digest(candidate)}.json"
            candidate.rename(stage / catalog.name)
            # Install the archived snapshot after its payloads too.
            for path in sorted(stage.iterdir(), key=lambda p: p.name == catalog.name):
                target = destination / path.name
                if target.exists():
                    require(digest(path) == digest(target), f"immutable conflict: {target}")
                else:
                    path.rename(target)
        validate(destination, catalog, receiver)
        pending = stage / "current.json"
        shutil.copyfile(catalog, pending)
        pending.replace(destination / "catalog.json")
        print("Active snapshot", digest(catalog))


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("destination", type=Path)
    parser.add_argument("--receiver", type=Path, default=Path("target/debug/map-receiver"))
    group = parser.add_mutually_exclusive_group()
    group.add_argument("--config", type=Path, default=HERE / "utrecht.json")
    group.add_argument("--rollback")
    args = parser.parse_args()
    publish(args.destination.resolve(), args.receiver.resolve(), args.config, args.rollback)
