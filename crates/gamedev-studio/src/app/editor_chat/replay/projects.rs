//! Replay the real toolbar and dock with two same-name, disconnected Studios.
use super::*;

impl Lab<'_> {
    async fn projects(
        &self,
        cx: &mut AsyncApp,
        active: &Fixture,
        other: &Fixture,
        from: Tab,
        hold: u64,
    ) -> Result<()> {
        self.click_on(cx, active, "editor-home", from).await?;
        self.this.update(cx, |s, cx| -> Result<()> {
            ensure!(owns(s, active) && s.offline_lab_window(self.hub) == Some(self.window));
            s.populated_home_fixture(&active.owner, &other.owner, cx)?;
            Ok(())
        })??;
        println!("MAGS_PROJECTS {} two-projects", active.label);
        wait(cx, hold.min(1850)).await;
        Ok(())
    }

    pub(super) async fn project_history(
        &self,
        cx: &mut AsyncApp,
        a: &Fixture,
        b: &Fixture,
        hold: u64,
    ) -> Result<()> {
        check_root(&a.owner.paths.root, false)?;
        check_root(&b.owner.paths.root, false)?;
        self.projects(cx, b, a, Tab::Chat, hold).await?;
        self.click_on(cx, b, "resume-queue", Tab::Workspace).await?;
        self.this.update(cx, |s, cx| -> Result<()> {
            ensure!(s.tab == Tab::Backlog && s.backlog_input.read(cx).text == "Queue Beta");
            Ok(())
        })??;
        self.projects(cx, b, a, Tab::Backlog, 0).await?;
        self.click_on(cx, b, "resume-knowledge", Tab::Workspace)
            .await?;
        let pending = self.this.update(cx, |s, cx| {
            s.knowledge_fixture("Beta", false, cx)?;
            s.delay_knowledge_fixture(cx)
        })??;
        self.switch(cx, Some(b), a, false).await?;
        self.projects(cx, a, b, Tab::Chat, 0).await?;
        self.click_on(cx, a, "resume-knowledge", Tab::Workspace)
            .await?;
        self.this
            .update(cx, |s, cx| s.knowledge_fixture("Alpha", false, cx))??;
        self.switch(cx, Some(a), b, false).await?;
        self.projects(cx, b, a, Tab::Chat, 0).await?;
        self.click_on(cx, b, "resume-knowledge", Tab::Workspace)
            .await?;
        let done = self.this.update(cx, |s, cx| {
            s.knowledge_fixture("Beta", true, cx)?;
            pending.release(s)
        })??;
        let start = Instant::now();
        while !done.load(std::sync::atomic::Ordering::Acquire) {
            ensure!(
                start.elapsed() < Duration::from_secs(5),
                "Missing late search"
            );
            wait(cx, 80).await;
        }
        self.this
            .update(cx, |s, cx| s.knowledge_fixture("Beta", true, cx))??;
        println!("MAGS_PROJECTS preserved-notes stale-refused");
        self.projects(cx, b, a, Tab::Knowledge, 0).await?;
        self.click_on(cx, b, "resume-scene", Tab::Workspace).await?;
        self.this.update(cx, |s, cx| -> Result<()> {
            ensure!(s.tab == Tab::Home && owns(s, b) && s.prompt.read(cx).text == "Beta");
            Ok(())
        })??;
        check_root(&a.owner.paths.root, false)?;
        check_root(&b.owner.paths.root, false)?;
        println!("MAGS_PROJECTS scene");
        Ok(())
    }
}
