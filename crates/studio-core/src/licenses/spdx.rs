//! License classification by simple text matching (full texts, SPDX ids, short names).
//! Deliberately conservative: anything not recognised is [`License::Unknown`].

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub enum License {
    #[serde(rename = "MIT")]
    Mit,
    #[serde(rename = "Apache-2.0")]
    Apache2,
    #[serde(rename = "BSD-2-Clause")]
    Bsd2,
    #[serde(rename = "BSD-3-Clause")]
    Bsd3,
    #[serde(rename = "ISC")]
    Isc,
    #[serde(rename = "Zlib")]
    Zlib,
    #[serde(rename = "MPL-2.0")]
    Mpl2,
    #[serde(rename = "LGPL")]
    Lgpl,
    #[serde(rename = "GPL")]
    Gpl,
    #[serde(rename = "AGPL")]
    Agpl,
    #[serde(rename = "Unlicense")]
    Unlicense,
    #[serde(rename = "CC0-1.0")]
    Cc0,
    #[serde(rename = "CC-BY")]
    CcBy,
    #[serde(rename = "CC-BY-SA")]
    CcBySa,
    #[serde(rename = "CC-BY-NC")]
    CcByNc,
    #[serde(rename = "OFL-1.1")]
    Ofl,
    #[serde(rename = "Unity-Companion")]
    UnityCompanion,
    #[serde(rename = "Asset-Store-EULA")]
    AssetStoreEula,
    /// AI-generated output under the provider's terms of use.
    #[serde(rename = "Provider-Terms")]
    ProviderTerms,
    #[serde(rename = "Unknown")]
    Unknown,
}

impl License {
    pub const ALL: [License; 20] = [
        License::Mit,
        License::Apache2,
        License::Bsd2,
        License::Bsd3,
        License::Isc,
        License::Zlib,
        License::Mpl2,
        License::Lgpl,
        License::Gpl,
        License::Agpl,
        License::Unlicense,
        License::Cc0,
        License::CcBy,
        License::CcBySa,
        License::CcByNc,
        License::Ofl,
        License::UnityCompanion,
        License::AssetStoreEula,
        License::ProviderTerms,
        License::Unknown,
    ];

    pub fn id(self) -> &'static str {
        match self {
            License::Mit => "MIT",
            License::Apache2 => "Apache-2.0",
            License::Bsd2 => "BSD-2-Clause",
            License::Bsd3 => "BSD-3-Clause",
            License::Isc => "ISC",
            License::Zlib => "Zlib",
            License::Mpl2 => "MPL-2.0",
            License::Lgpl => "LGPL",
            License::Gpl => "GPL",
            License::Agpl => "AGPL",
            License::Unlicense => "Unlicense",
            License::Cc0 => "CC0-1.0",
            License::CcBy => "CC-BY",
            License::CcBySa => "CC-BY-SA",
            License::CcByNc => "CC-BY-NC",
            License::Ofl => "OFL-1.1",
            License::UnityCompanion => "Unity Companion License",
            License::AssetStoreEula => "Asset Store EULA",
            License::ProviderTerms => "Provider terms",
            License::Unknown => "Unknown",
        }
    }

    pub fn parse_id(s: &str) -> Option<Self> {
        let t = s.trim();
        License::ALL.into_iter().find(|l| l.id().eq_ignore_ascii_case(t)).or_else(|| match classify(t) {
            License::Unknown => None,
            l => Some(l),
        })
    }

    /// Credits / license notice needed when shipping.
    pub fn requires_attribution(self) -> bool {
        matches!(
            self,
            License::Mit | License::Apache2 | License::Bsd2 | License::Bsd3 | License::Isc | License::Mpl2 | License::Lgpl | License::Gpl | License::Agpl | License::CcBy | License::CcBySa | License::CcByNc | License::Ofl
        )
    }

    pub fn copyleft(self) -> bool {
        matches!(self, License::Gpl | License::Agpl | License::Lgpl)
    }

    pub fn non_commercial(self) -> bool {
        self == License::CcByNc
    }

    /// What the license asks of a game that ships the item (one line, for the inventory).
    pub fn obligation(self) -> &'static str {
        match self {
            License::Mit | License::Isc | License::Bsd2 => "Keep the copyright + license notice (credits / licenses screen).",
            License::Bsd3 => "Keep the copyright + license notice; don't use the authors' names to promote the game.",
            License::Apache2 => "Keep the license + NOTICE file text; state changes if you modified it.",
            License::Zlib => "No attribution required in binaries; don't misrepresent the origin; mark altered sources.",
            License::Mpl2 => "Keep notices; publish the source of any MPL files you modified.",
            License::Lgpl => "Players must be able to replace/relink the library — hard with IL2CPP static linking; prefer an alternative.",
            License::Gpl => "Shipping GPL code generally obliges you to release the whole game's source under the GPL.",
            License::Agpl => "Like the GPL, plus source must be offered to network users — avoid in games.",
            License::Unlicense | License::Cc0 => "Public-domain dedication: no obligations (credit is a courtesy).",
            License::CcBy => "Credit the author with the license name/link and note changes.",
            License::CcBySa => "Credit the author; adapted versions of the asset must use the same license.",
            License::CcByNc => "Credit the author; NO commercial use.",
            License::Ofl => "Ship the OFL text with the font; don't sell the font alone; renamed if modified (Reserved Font Name).",
            License::UnityCompanion => "Usable in Unity projects only (Unity Companion License); no attribution required.",
            License::AssetStoreEula => "Asset Store EULA: ship it in your game; never redistribute the source assets.",
            License::ProviderTerms => "AI output under the provider's terms — check commercial-use rights for your plan.",
            License::Unknown => "Unknown license: find it before shipping.",
        }
    }
}

fn has(t: &str, needles: &[&str]) -> bool {
    needles.iter().any(|n| t.contains(n))
}

/// Classify a license text, SPDX expression or short name.
pub fn classify(text: &str) -> License {
    let raw = text.trim();
    if raw.is_empty() {
        return License::Unknown;
    }
    let t = raw.to_ascii_lowercase();
    let t = t.split_whitespace().collect::<Vec<_>>().join(" ");
    // ---- exact SPDX-style ids / short names first
    let id = t.trim_matches(|c: char| c == '"' || c == '\'' || c == '(' || c == ')');
    let exact = match id {
        "mit" | "mit license" | "expat" => Some(License::Mit),
        "apache-2.0" | "apache 2.0" | "apache license 2.0" | "apache2" | "apache-2" => Some(License::Apache2),
        "bsd-2-clause" | "bsd 2-clause" | "simplified bsd" | "freebsd" => Some(License::Bsd2),
        "bsd-3-clause" | "bsd 3-clause" | "new bsd" | "bsd" => Some(License::Bsd3),
        "isc" => Some(License::Isc),
        "zlib" | "zlib license" => Some(License::Zlib),
        "mpl-2.0" | "mpl 2.0" => Some(License::Mpl2),
        "unlicense" | "the unlicense" => Some(License::Unlicense),
        "cc0" | "cc0-1.0" | "cc0 1.0" | "cc0 1.0 universal" | "public domain" | "cc-0" => Some(License::Cc0),
        "cc-by-4.0" | "cc by 4.0" | "cc-by-3.0" | "cc by 3.0" | "cc-by" | "cc by" => Some(License::CcBy),
        "cc-by-sa-4.0" | "cc by-sa 4.0" | "cc-by-sa-3.0" | "cc by-sa 3.0" | "cc-by-sa" | "cc by-sa" => Some(License::CcBySa),
        "ofl-1.1" | "ofl" | "sil ofl 1.1" | "sil ofl" => Some(License::Ofl),
        _ => None,
    };
    if let Some(l) = exact {
        return l;
    }
    if id.starts_with("lgpl") {
        return License::Lgpl;
    }
    if id.starts_with("agpl") {
        return License::Agpl;
    }
    if id.starts_with("gpl") {
        return License::Gpl;
    }
    if id.starts_with("cc-by-nc") || id.starts_with("cc by-nc") {
        return License::CcByNc;
    }
    // ---- full texts / descriptive strings (order matters: specific before general)
    if has(&t, &["unity companion license"]) {
        return License::UnityCompanion;
    }
    if has(&t, &["asset store end user license", "asset store eula", "standard unity asset store eula", "unity asset store terms"]) {
        return License::AssetStoreEula;
    }
    // GNU texts reference each other (GPLv3 §13 names the AGPL, the LGPL builds on the GPL):
    // the family member whose title comes first is the license itself.
    let gnu = [
        ("gnu affero general public license", License::Agpl),
        ("gnu lesser general public license", License::Lgpl),
        ("gnu library general public license", License::Lgpl),
        ("gnu general public license", License::Gpl),
    ];
    if let Some((_, l)) = gnu.iter().filter_map(|(n, l)| t.find(n).map(|p| (p, *l))).min_by_key(|(p, _)| *p) {
        return l;
    }
    if has(&t, &["sil open font license", "open font license"]) {
        return License::Ofl;
    }
    if has(&t, &["mozilla public license"]) && has(&t, &["2.0"]) {
        return License::Mpl2;
    }
    if has(&t, &["apache license"]) && has(&t, &["version 2.0", "2.0"]) {
        return License::Apache2;
    }
    // Creative Commons legal codes name their variant in the title; later sections mention the
    // others, so only the head decides.
    let head: String = t.chars().take(600).collect();
    if has(&head, &["noncommercial", "non-commercial", "by-nc"]) && has(&head, &["creative commons", "attribution"]) {
        return License::CcByNc;
    }
    if has(&head, &["sharealike", "share-alike", "by-sa"]) && has(&head, &["creative commons", "attribution"]) {
        return License::CcBySa;
    }
    if has(&head, &["creativecommons.org/publicdomain/zero", "cc0", "no copyright", "creative commons zero"]) {
        return License::Cc0;
    }
    if has(&head, &["creativecommons.org/licenses/by/", "attribution 4.0 international", "attribution 3.0", "creative commons attribution"]) {
        return License::CcBy;
    }
    if has(&t, &["free and unencumbered software released into the public domain"]) {
        return License::Unlicense;
    }
    if has(&t, &["permission is hereby granted, free of charge"]) {
        return License::Mit;
    }
    if has(&t, &["permission to use, copy, modify, and/or distribute this software for any purpose", "permission to use, copy, modify, and distribute this software for any purpose"]) {
        return License::Isc;
    }
    if has(&t, &["altered source versions must be plainly marked"]) {
        return License::Zlib;
    }
    if has(&t, &["redistribution and use in source and binary forms"]) {
        return if has(&t, &["neither the name", "may be used to endorse or promote"]) { License::Bsd3 } else { License::Bsd2 };
    }
    if has(&t, &["mit license"]) {
        return License::Mit;
    }
    License::Unknown
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn spdx_ids_and_names() {
        for (s, l) in [
            ("MIT", License::Mit),
            ("Apache-2.0", License::Apache2),
            ("BSD-3-Clause", License::Bsd3),
            ("BSD-2-Clause", License::Bsd2),
            ("MPL-2.0", License::Mpl2),
            ("LGPL-2.1-or-later", License::Lgpl),
            ("GPL-3.0-only", License::Gpl),
            ("AGPL-3.0", License::Agpl),
            ("CC0 1.0", License::Cc0),
            ("CC-BY-4.0", License::CcBy),
            ("CC BY-SA 4.0", License::CcBySa),
            ("CC-BY-NC-4.0", License::CcByNc),
            ("OFL-1.1", License::Ofl),
            ("Unlicense", License::Unlicense),
            ("", License::Unknown),
            ("Proprietary", License::Unknown),
        ] {
            assert_eq!(classify(s), l, "{s}");
        }
        assert_eq!(License::parse_id("unity companion license"), Some(License::UnityCompanion));
        assert_eq!(License::parse_id("Provider terms"), Some(License::ProviderTerms));
        assert_eq!(License::parse_id("whatever"), None);
    }

    #[test]
    fn full_texts() {
        let fixtures = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/licenses/texts");
        for (file, want) in [
            ("MIT.txt", License::Mit),
            ("Apache-2.0.txt", License::Apache2),
            ("BSD-3-Clause.txt", License::Bsd3),
            ("BSD-2-Clause.txt", License::Bsd2),
            ("GPL-3.0.txt", License::Gpl),
            ("LGPL-3.0.txt", License::Lgpl),
            ("OFL-1.1.txt", License::Ofl),
            ("CC-BY-4.0.txt", License::CcBy),
            ("CC-BY-NC-4.0.txt", License::CcByNc),
            ("CC0-1.0.txt", License::Cc0),
            ("UnityCompanion.md", License::UnityCompanion),
            ("Zlib.txt", License::Zlib),
            ("ISC.txt", License::Isc),
            ("MPL-2.0.txt", License::Mpl2),
        ] {
            let text = std::fs::read_to_string(fixtures.join(file)).unwrap_or_else(|_| panic!("{file}"));
            assert_eq!(classify(&text), want, "{file}");
        }
    }

    #[test]
    fn obligations() {
        assert!(License::CcBy.requires_attribution() && License::Ofl.requires_attribution() && License::Mit.requires_attribution());
        assert!(!License::Cc0.requires_attribution() && !License::UnityCompanion.requires_attribution() && !License::AssetStoreEula.requires_attribution());
        assert!(License::Gpl.copyleft() && License::Lgpl.copyleft() && !License::Mpl2.copyleft());
        assert!(License::CcByNc.non_commercial() && !License::CcBy.non_commercial());
        for l in License::ALL {
            assert!(!l.obligation().is_empty());
            assert_eq!(License::parse_id(l.id()), Some(l), "{l:?}");
        }
    }
}
