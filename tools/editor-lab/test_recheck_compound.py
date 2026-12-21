"""Check rotation cards independently of the native renderer."""
from copy import deepcopy
import unittest
from recheck_review import compound_review


class RotationCard(unittest.TestCase):
    def setUp(self):
        self.manifest = dict(before=[0, 25, 0], after=[20, 25, 0])
        name = "Pier Lantern (prefab instance #167173607)"
        target = ("m_Modification.m_Modifications[7813200689646720730"
                  "@09122e1349d26439bb5cd24d8cb5eae6:m_LocalRotation.")
        self.scene = dict(
            added=[], removed=[], truncated=False,
            rotations=[dict(object=name, property="Local rotation · axis XYZ",
                            old="25° around (0, 1, 0)", new="31.916° around (0.617, 0.775, -0.137)")],
            changed=[dict(object=name, property=target + key + "].value", old=str(before), new=str(after))
                     for key, before, after in zip("xyzw", (0, .21643962, 0, .976296),
                                                   (.16953202, .2131514, -.03758434, .9614639))])

    def test_card_and_raw_values_agree(self):
        compound_review(self.scene, self.manifest, "167173607")

    def test_card_must_address_one_complete_exact_instance(self):
        for part, key, value in [
            ("rotations", "new", "31.916° around (0.617, 0.775, 0.137)"),
            ("rotations", "old", "0°"), ("changed", "object", "Pier Lantern"),
            ("changed", "property", self.scene["changed"][1]["property"]),
            ("changed", "old", "NaN"), ("changed", "new", "-0.16953202")
        ]:
            with self.subTest(part=part, key=key, value=value), self.assertRaises(ValueError):
                altered = deepcopy(self.scene)
                altered[part][0][key] = value
                compound_review(altered, self.manifest, "167173607")
