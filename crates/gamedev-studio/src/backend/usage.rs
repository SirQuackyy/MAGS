//! Usage dashboard backend: on-demand `account/rateLimits/read`.

use super::Backend;
use anyhow::Context;
use std::sync::Arc;
use studio_core::codex::protocol::RateLimitSnapshot;
use studio_core::events::Level;

impl Backend {
    /// Ask Codex for the current rate-limit windows (the app-server also pushes updates while
    /// agents run). Stored in the project db and the engine's gate.
    pub fn refresh_rate_limits(self: &Arc<Self>) {
        let this = self.clone();
        self.spawn("usage", async move {
            let s = this.admin().await?;
            let v = s.rate_limits().await?;
            let snap: RateLimitSnapshot = serde_json::from_value(v.get("rateLimits").cloned().unwrap_or_default()).context("unexpected account/rateLimits/read response")?;
            match this.studio() {
                Some(st) => {
                    studio_core::usage::save_rate_limits(&st.db, &snap)?;
                    st.gate.on_snapshot(snap);
                    this.log(Level::Info, "usage", "rate limits refreshed");
                }
                None => this.log(Level::Warn, "usage", "open a project to keep rate-limit snapshots"),
            }
            Ok(())
        });
    }
}
