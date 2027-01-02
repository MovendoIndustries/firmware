import json
import os
from pathlib import Path
import tempfile
import unittest

from release_maps import HERE, digest, publish


class ReleaseTest(unittest.TestCase):
    def test_republish_corruption_and_rollback(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            dest = root / "origin"
            config = root / "build.json"
            source = HERE.parent / "maps/utrecht-test/source.osm"
            spec = json.loads((HERE / "utrecht.json").read_text())[0]
            spec.update(source=str(source), sha256=digest(source), filtered=False,
                        region_id="test", version="a", name="Test")
            receiver = Path(os.getenv("MOVENDO_RECEIVER", "target/debug/map-receiver")).resolve()

            def run():
                config.write_text(json.dumps([spec]))
                publish(dest, receiver, config)

            run()
            current = dest / "catalog.json"
            first = digest(current)
            run()
            self.assertEqual(digest(current), first)
            spec["version"] = "b"
            run()
            second = digest(current)
            self.assertNotEqual(first, second)
            publish(dest, receiver, rollback=first)
            self.assertEqual(digest(current), first)
            (dest / "test-b.source.osm").write_bytes(b"bad")
            with self.assertRaises(ValueError):
                publish(dest, receiver, rollback=second)
            with self.assertRaises(ValueError):
                run()
            spec["sha256"] = "0"*64
            with self.assertRaises(ValueError):
                run()
            self.assertEqual(digest(current), first)


if __name__ == "__main__":
    unittest.main()
