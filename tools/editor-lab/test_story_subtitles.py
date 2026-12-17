"""Verify synthetic receipts only. No application or Unity launches."""
import unittest
from pathlib import Path
from tempfile import TemporaryDirectory

import story_subtitles as lab


def sample():
    rows = []
    for i, step in enumerate(lab.STEPS):
        language = lab.LANGUAGES[i]
        voice = .35 if i in {12, 13, 15} else .317
        second = step in ("fallback", "reload", "previous", "first")
        stamp = .875 if second else voice if i else 0.
        caption = None
        if step not in ("voice", "captions", "finish"):
            missing = second and language == "fr"
            text = {None: "Light the pier.", "en": "Light the pier.", "fr": lab.FR}.get(language)
            if second:
                text = "Listen." if missing else "聞いて。"
            speaker = "Mara · bell" if second else "Keeper · lamp"
            caption = dict(heading=f"{speaker} · {stamp:.3f} s", text=text,
                           source="Missing translation · Using script" if missing else (
                               "CSV snapshot · Dialog.csv" if language else "Saved script"),
                           warning=missing)
        rows.append(dict(before=step, scene=True, frame=int(stamp*30), time=stamp, locale=language, caption=caption,
                         line=voice, voice=voice, other=.875, motion=.4, duration=.75, draft=11 <= i <= 15,
                         lane="Dialogue" if second else "Voice" if i else None, viewport=[1200, 800],
                         position=None if i in (4, 11, 13, 14, 15, 18) else [560, 130]))
    return rows


class Tests(unittest.TestCase):
    def test_valid(self):
        rows = sample()
        self.assertEqual(len(rows), 19)
        lab.verify(rows)

    def test_clock_script_and_draft_guards(self):
        for i, field, value in [(2, "time", .3), (3, "lane", "Dialogue"), (4, "locale", "de"),
                                (5, "voice", .318), (6, "time", .867), (7, "frame", 27),
                                (8, "scene", False), (10, "motion", .5), (11, "draft", False),
                                (12, "line", .317), (13, "duration", .6), (14, "time", .35),
                                (16, "draft", True), (17, "position", [100, 790]), (18, "locale", "fr")]:
            with self.subTest(step=i, field=field), self.assertRaises(ValueError):
                rows = sample()
                rows[i][field] = value
                lab.verify(rows)

    def test_missing_translation_is_never_an_approved_or_live_caption(self):
        for i, field, value in [(4, "text", "Light the pier."), (6, "warning", False),
                                (6, "source", "CSV snapshot · Dialog.csv"), (7, "text", "Listen."),
                                (12, "heading", "Keeper · lamp · 0.317 s"), (17, "source", "Unity")]:
            with self.subTest(step=i, field=field), self.assertRaises(ValueError):
                rows = sample()
                rows[i]["caption"][field] = value
                lab.verify(rows)

    def test_no_extra_or_missing_actions(self):
        for trace in (sample()[1:], sample()*2, list(reversed(sample()))):
            with self.assertRaises(ValueError):
                lab.verify(trace)

    def test_unmarked_or_in_use_lab_rejected(self):
        with TemporaryDirectory() as folder:
            root = Path(folder).resolve()/"Lab"
            root.mkdir()
            with self.assertRaises(ValueError):
                lab.artist_sample(root)
            (root/".mags-disposable").touch()
            (root/"Temp").mkdir()
            (root/"Temp/UnityLockfile").touch()
            with self.assertRaises(ValueError):
                lab.artist_sample(root)


if __name__ == "__main__":
    unittest.main()
