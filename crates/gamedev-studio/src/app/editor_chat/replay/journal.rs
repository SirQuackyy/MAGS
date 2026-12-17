//! Only for the two fresh, same-name, provider-free Studios created by
//! thread-switch. Write synthetic journal values directly in their new DBs.
//! The controls under test cannot create a job, resend one or query a service.
use super::*;
const PREFIX: &str = "desktop-submit-v1:";

fn active() -> bool {
    enabled() && std::env::var("MAGS_WORKSPACE_JOURNAL").as_deref() == Ok("1")
}

impl StudioApp {
    pub(in crate::app) fn journal_lab_button(
        id: &'static str,
        view: Stateful<Div>,
        cx: &Context<Self>,
    ) -> Stateful<Div> {
        if !active() {
            return view;
        }
        let name = match id {
            "receipt-reload" => "thread-journal-reload",
            "receipt-next" => "thread-journal-next",
            "receipt-prev" => "thread-journal-prev",
            _ => return view,
        };
        mark(name, view, cx)
    }
    pub(in crate::app) fn journal_lab_row(row: Div, known: bool, cx: &Context<Self>) -> Div {
        if !active() {
            return row;
        }
        let name = if known {
            "thread-journal-ack"
        } else {
            "thread-journal-pending"
        };
        div().child(mark(name, row.id("thread-journal-row"), cx))
    }
}

fn fixture(f: &Fixture) -> Result<()> {
    let home = PathBuf::from(std::env::var_os("HOME").context("Missing fixture")?);
    let root = &f.owner.paths.root;
    ensure!(
        active() && matches!(f.label, "Alpha" | "Beta") && *root == home.join(f.label).join("Pier")
    );
    check_root(root, false)?;
    ensure!(f.owner.db.ideas()?.is_empty());
    Ok(())
}

fn job(f: &Fixture, i: usize) -> String {
    let suffix = if f.label == "Alpha" { 'a' } else { 'b' };
    format!("cloud-00000000-1111-4222-8333-{suffix}{i:011x}")
}

fn seed(f: &Fixture, pending: usize) -> Result<()> {
    fixture(f)?;
    let db = &f.owner.db;
    ensure!(db.meta_prefixed(PREFIX)?.is_empty());
    for i in 0..7 {
        let value = if i < pending {
            format!("pending-journal-{}-{i}", f.label)
        } else {
            job(f, i)
        };
        db.meta_set(&format!("{PREFIX}{i:x}{:063x}", 0), &value)?;
    }
    Ok(())
}

async fn open_jobs<'a>(
    lab: &Lab<'a>,
    cx: &mut AsyncApp,
    previous: Option<&Fixture>,
    f: &'a Fixture,
) -> Result<Lab<'a>> {
    fixture(f)?;
    lab.switch(cx, previous, f, false).await?;
    lab.this.update(cx, |s, cx| -> Result<()> {
        ensure!(owns(s, f) && s.journal_lab_root(lab.hub));
        s.editor_command(Command::Page(Tab::Workspace), cx);
        s.editor_command(Command::Maximize, cx);
        if s.workspace_section_key() == "Cloud jobs" {
            s.editor_command(Command::WorkspaceSection(false), cx);
        }
        // Use the production section action, which starts a fresh local read.
        for _ in 0..2 {
            if s.workspace_section_key() == "Cloud jobs" {
                break;
            }
            s.editor_command(
                Command::WorkspaceSection(s.workspace_section_key() != "Projects"),
                cx,
            );
        }
        ensure!(s.workspace_section_key() == "Cloud jobs");
        cx.notify();
        Ok(())
    })??;
    Ok(Lab {
        this: lab.this,
        window: lab.window,
        hub: &f.owner.paths.root,
    })
}

async fn expect(
    lab: &Lab<'_>,
    cx: &mut AsyncApp,
    f: &Fixture,
    step: &str,
    first: usize,
    pending: usize,
    prior: Option<u64>,
    changed: bool,
) -> Result<u64> {
    let start = Instant::now();
    lab.this.update(cx, |s, cx| {
        s.editor.lab_targets.borrow_mut().clear();
        cx.notify();
    })?;
    loop {
        ensure!(
            start.elapsed() < Duration::from_secs(6),
            "No fresh painted journal for {step}"
        );
        wait(cx, 100).await;
        let read = lab.this.update(cx, |s, cx| -> Result<_> {
            ensure!(owns(s, f), "Studio or draft owner changed at {step}");
            ensure!(
                s.offline_lab_window(lab.hub) == Some(lab.window),
                "Offline journal root or window changed at {step}"
            );
            cx.notify();
            // A paint against the previous project link cannot prove this
            // visit. Keep waiting within the original six-second deadline.
            if !s.journal_lab_bound(lab.hub) {
                s.editor.lab_targets.borrow_mut().clear();
                return Ok(None);
            }
            s.inspect_journal_lab(&f.owner, first, pending)
        })??;
        let Some(read) = read else {
            continue;
        };
        if let Some(old) = prior {
            ensure!(
                if changed { read > old } else { read == old },
                "Wrong read identity at {step}"
            );
        }
        println!(
            "MAGS_JOURNAL {}",
            json!({"step":step,"project":f.label,"first":first,"known":7-pending,"pending":pending,"sample":read,"painted":true,"service":false})
        );
        return Ok(read);
    }
}

pub(super) async fn run(
    lab: &Lab<'_>,
    cx: &mut AsyncApp,
    a: &Fixture,
    b: &Fixture,
    hold: u64,
) -> Result<()> {
    ensure!(
        active()
            && !events::enabled()
            && [
                "MAGS_THREAD_RESTORE",
                "MAGS_THREAD_PICKER",
                "MAGS_PROJECTS_CHECK",
                "MAGS_THREAD_WORKFLOW_GUARDS",
                "MAGS_RESUME_REQUEST"
            ]
            .iter()
            .all(|k| std::env::var_os(k).is_none())
    );
    seed(a, 1)?;
    seed(b, 2)?;
    let alpha = open_jobs(lab, cx, None, a).await?;
    let initial = expect(&alpha, cx, a, "pending", 0, 1, None, true).await?;
    alpha
        .click_on(cx, a, "thread-journal-next", Tab::Workspace)
        .await?;
    expect(&alpha, cx, a, "last", 6, 1, Some(initial), false).await?;
    alpha
        .click_on(cx, a, "thread-journal-prev", Tab::Workspace)
        .await?;
    expect(&alpha, cx, a, "first", 0, 1, Some(initial), false).await?;
    fixture(a)?;
    let key = format!("{PREFIX}{:064x}", 0);
    let value = job(a, 0);
    let changed = a.owner.db.with(|db| {
        db.execute(
            "UPDATE meta SET value=?1 WHERE key=?2 AND value=?3",
            [value.as_str(), key.as_str(), "pending-journal-Alpha-0"],
        )
    })?;
    ensure!(changed == 1, "Changed synthetic journal");
    alpha
        .click_on(cx, a, "thread-journal-reload", Tab::Workspace)
        .await?;
    let ack = expect(&alpha, cx, a, "acknowledged", 0, 0, Some(initial), true).await?;
    wait(cx, hold).await;
    let beta = open_jobs(&alpha, cx, Some(a), b).await?;
    let second = expect(&beta, cx, b, "other-project", 0, 2, Some(ack), true).await?;
    beta.this
        .update(cx, |s, cx| s.refuse_stale_journal_lab(&a.owner, cx))??;
    expect(&beta, cx, b, "foreign-refused", 0, 2, Some(second), false).await?;
    beta.click_on(cx, b, "thread-journal-reload", Tab::Workspace)
        .await?;
    let refreshed = expect(&beta, cx, b, "still-pending", 0, 2, Some(second), true).await?;
    let restored = open_jobs(&beta, cx, Some(b), a).await?;
    expect(&restored, cx, a, "return", 0, 0, Some(refreshed), true).await?;
    fixture(a)?;
    fixture(b)
}
