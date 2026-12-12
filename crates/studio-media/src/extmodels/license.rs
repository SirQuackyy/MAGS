//! Licences of third-party 3D models and the studio's import policy.

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum ExtLicense {
    #[serde(rename = "CC0-1.0")]
    Cc0,
    #[serde(rename = "CC-BY")]
    CcBy,
    #[serde(rename = "CC-BY-SA")]
    CcBySa,
    #[serde(rename = "CC-BY-ND")]
    CcByNd,
    #[serde(rename = "CC-BY-NC")]
    CcByNc,
    #[serde(rename = "CC-BY-NC-SA")]
    CcByNcSa,
    #[serde(rename = "CC-BY-NC-ND")]
    CcByNcNd,
    /// Sketchfab Store "Standard" (paid models).
    #[serde(rename = "Sketchfab-Standard")]
    SketchfabStandard,
    /// Sketchfab "Free Standard".
    #[serde(rename = "Sketchfab-Free-Standard")]
    SketchfabFreeStandard,
    /// Sketchfab "Editorial" — news / public-interest use only.
    #[serde(rename = "Editorial")]
    Editorial,
    /// Epic's Fab Standard License (declared by the user for a downloaded Fab file).
    #[serde(rename = "Fab-Standard")]
    FabStandard,
    #[serde(rename = "Other")]
    Other,
}

impl ExtLicense {
    pub const ALL: &'static [ExtLicense] = &[
        ExtLicense::Cc0,
        ExtLicense::CcBy,
        ExtLicense::CcBySa,
        ExtLicense::CcByNd,
        ExtLicense::CcByNc,
        ExtLicense::CcByNcSa,
        ExtLicense::CcByNcNd,
        ExtLicense::SketchfabStandard,
        ExtLicense::SketchfabFreeStandard,
        ExtLicense::Editorial,
        ExtLicense::FabStandard,
        ExtLicense::Other,
    ];

    /// SPDX-style id written into licence sidecars (the licence audit classifies it).
    pub fn spdx(self) -> &'static str {
        match self {
            ExtLicense::Cc0 => "CC0-1.0",
            ExtLicense::CcBy => "CC-BY-4.0",
            ExtLicense::CcBySa => "CC-BY-SA-4.0",
            ExtLicense::CcByNd => "CC-BY-ND-4.0",
            ExtLicense::CcByNc => "CC-BY-NC-4.0",
            ExtLicense::CcByNcSa => "CC-BY-NC-SA-4.0",
            ExtLicense::CcByNcNd => "CC-BY-NC-ND-4.0",
            ExtLicense::SketchfabStandard => "Sketchfab Standard License",
            ExtLicense::SketchfabFreeStandard => "Sketchfab Free Standard License",
            ExtLicense::Editorial => "Sketchfab Editorial License",
            ExtLicense::FabStandard => "Fab Standard License",
            ExtLicense::Other => "Other",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            ExtLicense::Cc0 => "CC0 (public domain)",
            ExtLicense::CcBy => "CC Attribution",
            ExtLicense::CcBySa => "CC Attribution-ShareAlike",
            ExtLicense::CcByNd => "CC Attribution-NoDerivs",
            ExtLicense::CcByNc => "CC Attribution-NonCommercial",
            ExtLicense::CcByNcSa => "CC Attribution-NonCommercial-ShareAlike",
            ExtLicense::CcByNcNd => "CC Attribution-NonCommercial-NoDerivs",
            ExtLicense::SketchfabStandard => "Sketchfab Standard",
            ExtLicense::SketchfabFreeStandard => "Sketchfab Free Standard",
            ExtLicense::Editorial => "Editorial",
            ExtLicense::FabStandard => "Fab Standard License",
            ExtLicense::Other => "Other / unknown",
        }
    }

    /// Default licence deed (sources may supply a version-specific one).
    pub fn default_url(self) -> &'static str {
        match self {
            ExtLicense::Cc0 => "https://creativecommons.org/publicdomain/zero/1.0/",
            ExtLicense::CcBy => "https://creativecommons.org/licenses/by/4.0/",
            ExtLicense::CcBySa => "https://creativecommons.org/licenses/by-sa/4.0/",
            ExtLicense::CcByNd => "https://creativecommons.org/licenses/by-nd/4.0/",
            ExtLicense::CcByNc => "https://creativecommons.org/licenses/by-nc/4.0/",
            ExtLicense::CcByNcSa => "https://creativecommons.org/licenses/by-nc-sa/4.0/",
            ExtLicense::CcByNcNd => "https://creativecommons.org/licenses/by-nc-nd/4.0/",
            ExtLicense::SketchfabStandard | ExtLicense::SketchfabFreeStandard | ExtLicense::Editorial => "https://sketchfab.com/licenses",
            ExtLicense::FabStandard => "https://www.fab.com/eula",
            ExtLicense::Other => "",
        }
    }

    pub fn requires_attribution(self) -> bool {
        !matches!(self, ExtLicense::Cc0 | ExtLicense::SketchfabStandard | ExtLicense::SketchfabFreeStandard | ExtLicense::FabStandard)
    }

    pub fn commercial_ok(self) -> bool {
        !matches!(self, ExtLicense::CcByNc | ExtLicense::CcByNcSa | ExtLicense::CcByNcNd | ExtLicense::Editorial | ExtLicense::Other)
    }

    /// Modified versions (re-scaled, decimated, re-textured) may be distributed.
    pub fn derivatives_ok(self) -> bool {
        !matches!(self, ExtLicense::CcByNd | ExtLicense::CcByNcNd | ExtLicense::Editorial)
    }

    pub fn share_alike(self) -> bool {
        matches!(self, ExtLicense::CcBySa | ExtLicense::CcByNcSa)
    }

    /// Sketchfab licence slug (`/v3/licenses`: by, by-sa, by-nd, by-nc, by-nc-sa, by-nc-nd, cc0, free-st, st, ed).
    pub fn from_sketchfab_slug(slug: &str) -> ExtLicense {
        match slug.trim().to_ascii_lowercase().as_str() {
            "cc0" => ExtLicense::Cc0,
            "by" => ExtLicense::CcBy,
            "by-sa" => ExtLicense::CcBySa,
            "by-nd" => ExtLicense::CcByNd,
            "by-nc" => ExtLicense::CcByNc,
            "by-nc-sa" => ExtLicense::CcByNcSa,
            "by-nc-nd" => ExtLicense::CcByNcNd,
            "st" => ExtLicense::SketchfabStandard,
            "free-st" => ExtLicense::SketchfabFreeStandard,
            "ed" => ExtLicense::Editorial,
            _ => ExtLicense::Other,
        }
    }

    /// The slug Sketchfab's `license=` search filter takes.
    pub fn sketchfab_slug(self) -> Option<&'static str> {
        Some(match self {
            ExtLicense::Cc0 => "cc0",
            ExtLicense::CcBy => "by",
            ExtLicense::CcBySa => "by-sa",
            ExtLicense::CcByNd => "by-nd",
            ExtLicense::CcByNc => "by-nc",
            ExtLicense::CcByNcSa => "by-nc-sa",
            ExtLicense::CcByNcNd => "by-nc-nd",
            ExtLicense::SketchfabStandard => "st",
            ExtLicense::SketchfabFreeStandard => "free-st",
            ExtLicense::Editorial => "ed",
            _ => return None,
        })
    }

    /// Free text (labels such as "CC Attribution-NonCommercial", "CC-BY 3.0", "CC0 1.0", SPDX ids).
    pub fn parse(text: &str) -> ExtLicense {
        let t = text.trim().to_ascii_lowercase().replace(['_', '–'], "-");
        if t.is_empty() {
            return ExtLicense::Other;
        }
        if t.contains("cc0") || t.contains("public domain") || t.contains("publicdomain") {
            return ExtLicense::Cc0;
        }
        if t.contains("fab standard") || t == "fab" || t.contains("fab-standard") {
            return ExtLicense::FabStandard;
        }
        if t.contains("editorial") {
            return ExtLicense::Editorial;
        }
        if t.contains("free standard") || t == "free-st" {
            return ExtLicense::SketchfabFreeStandard;
        }
        if t.contains("sketchfab standard") || t == "st" || t == "standard" {
            return ExtLicense::SketchfabStandard;
        }
        let nc = t.contains("noncommercial") || t.contains("non-commercial") || t.contains("-nc") || t.contains(" nc");
        let nd = t.contains("noderiv") || t.contains("no-deriv") || t.contains("-nd") || t.contains(" nd");
        let sa = t.contains("sharealike") || t.contains("share-alike") || t.contains("-sa") || t.contains(" sa");
        let by = t.contains("attribution") || t.contains("cc-by") || t.contains("cc by") || t == "by" || t.starts_with("by-");
        if !by {
            return ExtLicense::Other;
        }
        match (nc, nd, sa) {
            (true, true, _) => ExtLicense::CcByNcNd,
            (true, false, true) => ExtLicense::CcByNcSa,
            (true, false, false) => ExtLicense::CcByNc,
            (false, true, _) => ExtLicense::CcByNd,
            (false, false, true) => ExtLicense::CcBySa,
            _ => ExtLicense::CcBy,
        }
    }
}

/// Whether a model may be imported into this project.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "verdict", rename_all = "camelCase")]
pub enum Verdict {
    Allowed { notes: Vec<String> },
    /// `overridable`: the user (or an agent with an explicit `overrideLicense` + reason) may import anyway.
    Blocked { reason: String, overridable: bool },
}

impl Verdict {
    pub fn allowed(&self) -> bool {
        matches!(self, Verdict::Allowed { .. })
    }
    pub fn short(&self) -> String {
        match self {
            Verdict::Allowed { notes } if notes.iter().any(|n| n.starts_with("Credit")) => "OK · credit required".into(),
            Verdict::Allowed { .. } => "OK".into(),
            Verdict::Blocked { overridable: true, .. } => "Blocked (override possible)".into(),
            Verdict::Blocked { .. } => "Blocked".into(),
        }
    }
}

/// The import policy. `commercial`: the project's `[licenses] commercial` flag; `will_modify`:
/// the studio will clean the model up (scale / decimate / LODs / re-export), i.e. distribute a
/// derivative.
pub fn check(license: ExtLicense, commercial: bool, will_modify: bool) -> Verdict {
    if license == ExtLicense::Editorial {
        return Verdict::Blocked { reason: "Editorial licence: only for news / public-interest use, not for products such as games".into(), overridable: false };
    }
    if license == ExtLicense::Other {
        return Verdict::Blocked { reason: "unknown licence — check the source page and declare the licence explicitly".into(), overridable: true };
    }
    if !license.commercial_ok() && commercial {
        return Verdict::Blocked {
            reason: format!("{}: no commercial use, but the project is marked commercial ([licenses] commercial = true)", license.label()),
            overridable: true,
        };
    }
    if !license.derivatives_ok() && will_modify {
        return Verdict::Blocked {
            reason: format!("{}: modified versions may not be distributed, and the studio's clean-up (scale, decimate, LODs, re-export) creates one — import without clean-up or pick another model", license.label()),
            overridable: true,
        };
    }
    let mut notes = vec![];
    if license.requires_attribution() {
        notes.push("Credit required: the attribution goes into Docs/CREDITS.md and the in-game credits (the licence audit picks the sidecar up).".to_string());
    } else if license == ExtLicense::Cc0 {
        notes.push("CC0: no credit required (the studio credits the author anyway when [licenses] credit_cc0 is on).".into());
    }
    if license.share_alike() {
        notes.push("ShareAlike: your modified model must be shared under the same licence (this does not affect the rest of the game).".into());
    }
    if !license.commercial_ok() {
        notes.push("Non-commercial: fine while the game is free; buy a licence from the author before selling it.".into());
    }
    match license {
        ExtLicense::SketchfabStandard | ExtLicense::SketchfabFreeStandard => {
            notes.push("Sketchfab Standard licence: use in your game (also commercially) is allowed; you may not redistribute or resell the model file itself (see sketchfab.com/licenses).".into())
        }
        ExtLicense::FabStandard => notes.push("Fab Standard License: use in games is allowed, the raw files may not be redistributed; check the listing's tier (Personal / Professional) for your revenue.".into()),
        _ => {}
    }
    Verdict::Allowed { notes }
}

/// TASL attribution line ("Title, Author, Source, Licence") for credits.
pub fn attribution(title: &str, page_url: &str, author: &str, license: ExtLicense, license_url: &str) -> String {
    let title = if title.trim().is_empty() { "Untitled model" } else { title.trim() };
    let author = if author.trim().is_empty() { "unknown author" } else { author.trim() };
    let lic_url = if license_url.is_empty() { license.default_url() } else { license_url };
    let src = if page_url.is_empty() { String::new() } else { format!(" ({page_url})") };
    let lic = if lic_url.is_empty() { license.label().to_string() } else { format!("{} ({lic_url})", license.label()) };
    match license {
        ExtLicense::Cc0 => format!("\"{title}\"{src} by {author} — {lic}, no attribution required"),
        _ => format!("\"{title}\"{src} by {author}, licensed under {lic}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sketchfab_slugs_round_trip() {
        for l in ExtLicense::ALL {
            if let Some(slug) = l.sketchfab_slug() {
                assert_eq!(ExtLicense::from_sketchfab_slug(slug), *l);
            }
        }
        assert_eq!(ExtLicense::from_sketchfab_slug("weird"), ExtLicense::Other);
    }

    #[test]
    fn labels_and_free_text_parse() {
        assert_eq!(ExtLicense::parse("CC Attribution"), ExtLicense::CcBy);
        assert_eq!(ExtLicense::parse("CC Attribution-NonCommercial-ShareAlike"), ExtLicense::CcByNcSa);
        assert_eq!(ExtLicense::parse("CC Attribution-NoDerivs"), ExtLicense::CcByNd);
        assert_eq!(ExtLicense::parse("CC0 Public Domain"), ExtLicense::Cc0);
        assert_eq!(ExtLicense::parse("CC-BY 3.0"), ExtLicense::CcBy);
        assert_eq!(ExtLicense::parse("CC0 1.0"), ExtLicense::Cc0);
        assert_eq!(ExtLicense::parse("cc-by-nc-nd-4.0"), ExtLicense::CcByNcNd);
        assert_eq!(ExtLicense::parse("Fab Standard License"), ExtLicense::FabStandard);
        assert_eq!(ExtLicense::parse("Free Standard"), ExtLicense::SketchfabFreeStandard);
        assert_eq!(ExtLicense::parse("All rights reserved"), ExtLicense::Other);
        assert_eq!(ExtLicense::parse(""), ExtLicense::Other);
    }

    #[test]
    fn policy_blocks_nc_in_commercial_and_nd_with_cleanup() {
        assert!(check(ExtLicense::Cc0, true, true).allowed());
        assert!(check(ExtLicense::CcBy, true, true).allowed());
        let Verdict::Allowed { notes } = check(ExtLicense::CcBySa, true, true) else { panic!() };
        assert!(notes.iter().any(|n| n.starts_with("Credit")) && notes.iter().any(|n| n.starts_with("ShareAlike")));
        assert!(matches!(check(ExtLicense::CcByNc, true, true), Verdict::Blocked { overridable: true, .. }));
        assert!(check(ExtLicense::CcByNc, false, true).allowed(), "a free game may use NC");
        assert!(matches!(check(ExtLicense::CcByNd, false, true), Verdict::Blocked { overridable: true, .. }));
        assert!(check(ExtLicense::CcByNd, false, false).allowed(), "ND without clean-up is fine");
        assert!(matches!(check(ExtLicense::CcByNcNd, false, true), Verdict::Blocked { .. }));
        assert!(matches!(check(ExtLicense::Editorial, false, false), Verdict::Blocked { overridable: false, .. }));
        assert!(matches!(check(ExtLicense::Other, false, false), Verdict::Blocked { overridable: true, .. }));
        assert!(check(ExtLicense::SketchfabStandard, true, true).allowed());
        assert_eq!(check(ExtLicense::CcBy, true, true).short(), "OK · credit required");
    }

    #[test]
    fn attribution_follows_tasl() {
        let a = attribution("Old Barrel", "https://sketchfab.com/3d-models/x", "Jane", ExtLicense::CcBy, "http://creativecommons.org/licenses/by/4.0/");
        assert_eq!(a, "\"Old Barrel\" (https://sketchfab.com/3d-models/x) by Jane, licensed under CC Attribution (http://creativecommons.org/licenses/by/4.0/)");
        let c = attribution("Rock", "", "Sam", ExtLicense::Cc0, "");
        assert!(c.contains("no attribution required") && c.contains("publicdomain/zero"));
        assert!(attribution("", "", "", ExtLicense::CcBy, "").starts_with("\"Untitled model\" by unknown author"));
    }
}
