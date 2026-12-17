use super::*;

fn ticket(owner: &Arc<()>, view: &Connection) -> Ticket<()> {
    Ticket {
        owner: Arc::downgrade(owner),
        tab: Tab::Workspace,
        scope: Scope::new(view),
        gate: Gate::capture(None),
        branch: Some((Some("art/pier".into()), Some("1".repeat(40)), false)),
    }
}

#[test]
fn checkout_scope_and_overlay_are_owned_by_the_same_active_project_and_tab() {
    let owner = Arc::new(());
    let view = Connection::default();
    let current = ticket(&owner, &view);
    let gate = Gate::capture(None);
    let branch = current.branch.as_ref();
    let valid = |owner: &Arc<()>, tab, section, gate: Option<&Gate>, branch: Option<&Branch>| {
        current.matches(owner, tab, section, gate, branch, &view)
    };
    assert!(valid(
        &owner,
        Tab::Workspace,
        Section::Sync,
        Some(&gate),
        branch
    ));
    assert!(!valid(
        &Arc::new(()),
        Tab::Workspace,
        Section::Sync,
        Some(&gate),
        branch
    ));
    assert!(!valid(
        &owner,
        Tab::Settings,
        Section::Sync,
        Some(&gate),
        branch
    ));
    assert!(!valid(
        &owner,
        Tab::Workspace,
        Section::Jobs,
        Some(&gate),
        branch
    ));
    assert!(!valid(&owner, Tab::Workspace, Section::Sync, None, branch));
    let changed_gate = Gate::capture(Some(&serde_json::json!({"dirty":true})));
    assert!(!valid(
        &owner,
        Tab::Workspace,
        Section::Sync,
        Some(&changed_gate),
        branch
    ));
    assert!(!valid(
        &owner,
        Tab::Workspace,
        Section::Sync,
        Some(&gate),
        None
    ));
    for changed in [
        (Some("other".into()), Some("1".repeat(40)), false),
        (Some("art/pier".into()), Some("2".repeat(40)), false),
        (None, Some("1".repeat(40)), true),
    ] {
        assert!(!valid(
            &owner,
            Tab::Workspace,
            Section::Sync,
            Some(&gate),
            Some(&changed)
        ));
    }
    assert!(surface(Tab::Setup, Section::Projects));
    assert!(surface(Tab::Settings, Section::Repository));
    assert!(!surface(Tab::Workspace, Section::Repository));
}

#[test]
fn checked_report_cannot_survive_a_rebind_route_change_pair_or_prior_attempt() {
    let owner = Arc::new(());
    for i in 0..7 {
        let mut view = Connection::default();
        let current = ticket(&owner, &view);
        match i {
            0 => view.reset_reports(),
            1 => view.head = "Checkpoint 20".into(),
            2 => view.route = "Local first · other".into(),
            3 => view.pending_pair = Some(("pair-cloud", "harbour".into())),
            4 => {
                view.reserve_sync().unwrap();
            }
            5 => view.manual.leave_project(),
            _ => view.conflicting = true,
        }
        assert!(!current.matches(
            &owner,
            Tab::Workspace,
            Section::Sync,
            Some(&current.gate),
            current.branch.as_ref(),
            &view
        ));
    }
}

#[test]
fn reviewed_binding_drift_never_sends_or_confirms_a_sync() {
    let project = tempfile::tempdir().unwrap();
    let root = project.path();
    let marker = root.join(".mags-workspace.json");
    std::fs::write(&marker, br#"{"workspace":"private-value"}"#).unwrap();
    let plan = Arc::new(SyncImpact::inspect(root).unwrap());
    let mut view = Connection::default();
    let mut request = view.reserve_sync().unwrap();
    request.guard_checkpoint();
    std::fs::write(&marker, br#"{"workspace":"other-value"}"#).unwrap();
    let rt = tokio::runtime::Builder::new_current_thread()
        .build()
        .unwrap();
    assert!(!rt.block_on(request.recheck_files(plan, root)));
    let (_, reason) = request.finish(&mut view, true, false, true).unwrap();
    assert_eq!(reason, explanation(SyncBlock::Changed));
    assert_eq!(view.manual.last.unwrap().0, Outcome::NotStarted);
    assert!(!view.manual.pending() && view.manual.reported_head.is_none());
    assert!(!view.message.contains("private-value") && !view.message.contains("other-value"));
    assert_eq!(
        std::fs::read(&marker).unwrap(),
        br#"{"workspace":"other-value"}"#
    );
}
