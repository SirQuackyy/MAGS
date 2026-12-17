"""Independent pixel oracle and negative receipt checks for Review texture costs."""
import json
import unittest
import zlib

import texture_impact as review


class TextureImpact(unittest.TestCase):
    def test_pixel_reference(self):
        def decode(lit):
            data = review.fixture(lit)
            pos = data.index(b"IDAT")
            length = int.from_bytes(data[pos - 4:pos], "big")
            body = zlib.decompress(data[pos+4:pos+4+length])
            self.assertEqual(len(body), 96*641)
            return {(x,y): body[y*641+1+x*4:y*641+5+x*4] for y in range(96) for x in range(160)}

        old, new = decode(False), decode(True)
        changes = [k for k in old if old[k] != new[k]]
        self.assertEqual(set(changes), {(x,y) for y in range(40,64) for x in range(84,116)})
        self.assertEqual(sum(old[k][3] != new[k][3] for k in changes), 234)
        self.assertEqual(old[99,52].hex(), "263951ff")
        self.assertEqual(new[100,52].hex(), "845237ff")

    def test_mismatch_stale_and_shifted_receipts(self):
        def simulate(**overrides):
            result = []
            for i, step in enumerate(["frame","before","after","fit","finish"]):
                scaled = i not in (0,4)
                data = dict(current="old", proposed="new", step=step, size=[640,480], split=.5,
                            pan=[-320,-64] if scaled else [0,0], zoom=4 if scaled else 1,
                            bounds=[84,40,116,64], pixels=768, alpha=234, base="60.0 KiB · unchanged",
                            mips="80.0 KiB · unchanged", pixel="Current  ·  99, 52  ·  #263951  ·  A 255"
                            if i==2 else "Proposed  ·  100, 52  ·  #845237  ·  A 255")
                if i==2:
                    data.update(overrides)
                result.append("MAGS_TEXTURE "+json.dumps(data))
            return review.verify("\n".join(result), {review.CURRENT:"old", review.STAGED:"new"})

        self.assertEqual(len(simulate()["observations"]), 5)
        for change in [dict(current="new"), dict(pixels=767), dict(alpha=235), dict(zoom=2),
                       dict(pan=[-320,-63]), dict(mips="80.0 KiB"), dict(pixel="Proposed")]:
            with self.subTest(change=change), self.assertRaises(ValueError):
                simulate(**change)


if __name__ == "__main__":
    unittest.main()
