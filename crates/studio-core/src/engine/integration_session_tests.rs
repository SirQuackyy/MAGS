//! Project startup and the independent integration poller use the same
//! authority. Everything here lives in a disposable project, with the
//! external binding injected in memory instead of an account config file.
use super::*;

const OWNER: &str = "11111111-1111-4111-8111-111111111111/22222222-2222-4222-8222-222222222222";

#[test]
fn account_startup_respects_expiry_and_local_mode() -> Result<()> {
    let root = tempfile::tempdir()?;
    let db = Db::open(&root.path().join("startup.db"))?;
    let local = Control::from_binding(&db, Ok(None));
    assert!(local.integrations_ready(0));
    let mut bound = Control::from_binding(&db, Ok(Some(OWNER.into())));
    assert!(!bound.integrations_ready(0));
    bound.session = AdmissionSession::Verified(1_000);
    assert!(!bound.integrations_ready(999));
    assert!(bound.integrations_ready(1_000));
    assert!(bound.integrations_ready(90_999));
    assert!(!bound.integrations_ready(91_000));
    bound.session = AdmissionSession::Disconnected;
    assert!(!bound.integrations_ready(1_001));
    Ok(())
}

#[tokio::test]
async fn account_startup_requires_sync_before_work() -> Result<()> {
    let root = crate::worktree::tests::init_repo();
    // A restored journal can be newer than the external binding. Opening a
    // project must not treat this ambiguity as offline authorization.
    let path = ProjectPaths::new(root.path()).db_path();
    {
        let db = Db::open(&path)?;
        db.meta_set(MARKER, OWNER)?;
        db.meta_set(DURABLE, OWNER)?;
    }
    let (tx, _rx) = crate::events::channel();
    let studio = Studio::open(root.path(), StudioConfig::default(), tx).await?;
    assert!(!studio.session_ready());
    assert!(!studio.integrations_ready());
    studio.set_session_ready(true);
    assert!(!studio.integrations_ready());
    *studio.dispatch_control.write() = Control::from_binding(&studio.db, Ok(Some(OWNER.into())));
    assert!(!studio.session_ready());
    studio.set_session_ready(true);
    // A verified credential can deliver a result before fresh starts or
    // integration scans are allowed. Never invoke the worker callback here.
    assert!(studio.session_ready());
    assert!(!studio.integrations_ready());
    let callback: Arc<DispatchAuthorizer> = Arc::new(|_| panic!("unexpected worker admission"));
    studio.set_settlement_authorizer(callback.clone());
    assert!(!studio.integrations_ready());
    studio.set_dispatch_authorizer(Some(callback.clone()));
    assert!(studio.integrations_ready());
    studio.set_session_ready(false);
    assert!(!studio.integrations_ready());
    studio.set_dispatch_authorizer(None);
    studio.set_session_ready(true);
    assert!(!studio.integrations_ready());
    studio.set_dispatch_authorizer(Some(callback));
    assert!(studio.integrations_ready());
    studio.start_drain()?;
    assert!(!studio.integrations_ready());
    studio.abort_drain();
    assert!(studio.integrations_ready());
    studio.shutdown().await;
    assert!(!studio.integrations_ready());
    Ok(())
}
