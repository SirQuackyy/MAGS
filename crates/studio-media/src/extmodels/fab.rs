//! Fab (fab.com, Epic Games): no public API — the listing search the website uses is an
//! undocumented internal endpoint and downloads need an Epic account login. So the studio does
//! not search or download Fab; the user downloads a model on fab.com and imports the file with a
//! licence declaration (listing URL, title, author, licence), which becomes the same licence
//! sidecar as the other sources.

use super::{ExtLicense, ExtModel, ExtSource, MODEL_EXTS};
use anyhow::{bail, Result};
use serde::{Deserialize, Serialize};
use std::path::Path;

/// What the user states about a downloaded Fab file.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FabDeclaration {
    /// `https://www.fab.com/listings/<uuid>`.
    pub listing_url: String,
    pub title: String,
    pub author: String,
    pub license: ExtLicense,
}

/// Licences that make sense for a Fab listing.
pub const FAB_LICENSES: &[ExtLicense] = &[ExtLicense::FabStandard, ExtLicense::CcBy, ExtLicense::Cc0, ExtLicense::Other];

impl FabDeclaration {
    pub fn validate(&self) -> Result<()> {
        let u = self.listing_url.trim();
        let Some(id) = listing_id(u) else {
            bail!("listing URL must be a fab.com listing (https://www.fab.com/listings/…), got `{u}`");
        };
        if id.is_empty() || !id.chars().all(|c| c.is_ascii_alphanumeric() || c == '-') {
            bail!("listing URL `{u}` has no listing id");
        }
        if self.title.trim().is_empty() || self.author.trim().is_empty() {
            bail!("title and author are required (they go into the credits)");
        }
        Ok(())
    }

    /// The declaration as a model record (for the licence sidecar and the policy check).
    pub fn to_model(&self) -> ExtModel {
        let id = listing_id(self.listing_url.trim()).unwrap_or_default().to_owned();
        ExtModel {
            source: ExtSource::Fab,
            id,
            name: self.title.trim().to_owned(),
            author: self.author.trim().to_owned(),
            author_url: None,
            page_url: self.listing_url.trim().to_owned(),
            license: self.license,
            license_label: self.license.label().to_owned(),
            license_url: self.license.default_url().to_owned(),
            thumbnail: None,
            triangles: None,
            vertices: None,
            formats: vec![],
            download_bytes: None,
            animated: false,
            downloadable: true,
            tags: vec![],
            direct_download: None,
        }
    }
}

/// The listing id after `/listings/` (query / trailing slash removed).
pub fn listing_id(url: &str) -> Option<&str> {
    let rest = url.strip_prefix("https://www.fab.com/listings/").or_else(|| url.strip_prefix("https://fab.com/listings/"))?;
    Some(rest.split(['?', '#', '/']).next().unwrap_or(""))
}

/// A downloaded file the import accepts: a model or a zip of one.
pub fn importable_file(p: &Path) -> bool {
    let e = crate::library::ext_lower(p);
    MODEL_EXTS.contains(&e.as_str()) || e == "zip"
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn declarations_are_validated() {
        let mut d = FabDeclaration { listing_url: "https://www.fab.com/listings/7b6a8e4c-1f2a-4c55-9d41-0a6e1a2b3c4d".into(), title: "Market Stall".into(), author: "Studio X".into(), license: ExtLicense::FabStandard };
        d.validate().unwrap();
        let m = d.to_model();
        assert_eq!((m.source, m.id.as_str()), (ExtSource::Fab, "7b6a8e4c-1f2a-4c55-9d41-0a6e1a2b3c4d"));
        assert!(super::super::check(m.license, true, true).allowed());
        d.listing_url = "https://evil.example/listings/x".into();
        assert!(d.validate().is_err());
        d.listing_url = "https://www.fab.com/listings/".into();
        assert!(d.validate().is_err());
        d.listing_url = "https://fab.com/listings/abc".into();
        d.author = " ".into();
        assert!(d.validate().is_err());
        assert!(importable_file(Path::new("x/Stall.FBX")) && importable_file(Path::new("pack.zip")) && !importable_file(Path::new("readme.pdf")));
    }
}
