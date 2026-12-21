//! Local reads only. A runner probe describes its last reported configuration,
//! never connectivity, an active license or an installed signing identity.
use super::*;
use std::sync::Weak;
use studio_core::engine::{
    ship::build_profile::{Android, Route, RunnerCheck, Saved, UNREADABLE},
    Studio,
};

#[cfg(debug_assertions)]
pub(super) mod replay;

// Keep the settings card read-only. Its owner provides no operations to save,
// sign, probe or build. Even the input fixture cannot reach a live Studio.
pub(super) trait Source: Send + Sync {
    fn profile_root(&self) -> &PathBuf;
    fn runner(&self, target: BuildTarget, saved: Option<&Saved>) -> RunnerCheck;
}

impl Source for Studio {
    fn profile_root(&self) -> &PathBuf {
        &self.paths.root
    }
    fn runner(&self, target: BuildTarget, saved: Option<&Saved>) -> RunnerCheck {
        RunnerCheck::inspect(&self.config().runners, target, saved)
    }
}

pub(super) struct Check {
    owner: Weak<dyn Source>,
    token: Arc<()>,
    result: Option<(Saved, Instant)>,
}

impl Check {
    fn current(&self, owner: &Arc<dyn Source>) -> bool {
        self.owner.ptr_eq(&Arc::downgrade(owner))
    }
}

pub(super) struct Facts {
    pub runner: RunnerCheck,
    pub android: Option<Android>,
    pub checked: bool,
    pub changed: bool,
    pub project_version: Option<String>,
    age: Option<u64>,
}

// A stale press must not replace a newer check, even when reopening the
// same path under a fresh Studio or viewing an unchanged saved profile.
pub(super) fn current_control<T: ?Sized>(
    owner: &Weak<T>,
    active: &Arc<T>,
    shown: Option<&Arc<()>>,
    current: Option<(&Arc<()>, bool)>,
) -> bool {
    owner.ptr_eq(&Arc::downgrade(active))
        && match (shown, current) {
            (None, None) => true,
            (Some(old), Some((now, true))) => Arc::ptr_eq(old, now),
            _ => false,
        }
}

impl Facts {
    pub(super) fn remote(&self) -> bool {
        self.runner.remote()
    }

    pub(super) fn issue(&self, target: BuildTarget) -> Option<Blocker> {
        let signing = |why: &str| Some(Blocker(Detail::Signing, 0, why.to_owned()));
        if target == BuildTarget::Android {
            if self.checked && self.android.is_none() {
                return signing(UNREADABLE);
            }
            if let Some(reason) = self.android.and_then(|a| a.blocker(self.remote())) {
                if self.checked {
                    return signing(reason);
                }
                return signing("Check saved settings before using this Android signing draft.");
            }
            if self.changed {
                return signing("Android draft differs from the last saved check.");
            }
        }
        if let Some(reason) = self.runner.issue() {
            return Some(Blocker(Detail::Support, 0, reason.to_owned()));
        }
        if target == BuildTarget::Android && self.remote() && self.android.is_some_and(|a| a.bundle)
        {
            return signing("Runner returns an APK. App bundles require local Unity.");
        }
        None
    }

    pub(super) fn signing(&self) -> Div {
        let mut panel = div().child(field(
            "Settings",
            match self.age {
                Some(age) if self.changed => format!("Saved check {age}s ago · Draft differs"),
                Some(age) => format!("Saved check {age}s ago"),
                None => "Draft only · Read saved settings to compare".into(),
            },
            if self.changed { WARN } else { 0xadb8c9 },
        ));
        let Some(android) = self.android else {
            return panel.child(label(UNREADABLE).text_color(rgb(WARN)));
        };
        let format = match (self.remote(), android.bundle) {
            (true, true) => "APK on runner · Bundle setting applies locally",
            (false, true) => "Android App Bundle (.aab)",
            _ => "Android package (.apk)",
        };
        let keys = match (android.keystore, android.alias) {
            (true, true) => "Keystore and alias specified",
            (true, false) => "Keystore specified · Missing key alias",
            (false, true) => "No keystore · Alias unused",
            (false, false) => "No MAGS keystore · Check Unity signing",
        };
        panel = panel
            .child(field("Android output", format.into(), 0xd5dce8))
            .child(field("Signing", keys.into(), 0xd5dce8));
        if self.changed || !self.checked {
            panel = panel.child(label(
                "Build reads saved settings. Save your intended changes in Ship, then recheck.",
            ));
        }
        let note = if android.keystore && self.remote() {
            "Choose local Unity in Settings → Runners. Signing credentials stay on this machine."
        } else if android.keystore {
            "Close Unity before a signed build. Both Android passwords are required in the local vault."
        } else {
            "For distribution, configure a keystore and alias on the local build machine."
        };
        panel
            .child(label(note))
            .child(field("Credentials", "Not inspected".into(), 0xadb8c9))
    }

    pub(super) fn support(&self, panel: Div) -> Div {
        if !self.remote() {
            return match self.runner.issue() {
                Some(reason) => panel.child(label(reason).text_color(rgb(WARN))),
                None => panel,
            };
        }
        let project = self.project_version.as_deref().unwrap_or(if self.checked {
            "Unavailable"
        } else {
            "Read saved settings"
        });
        let status = match self.runner.route {
            Route::Unprobed => "No probe recorded",
            Route::NoEditor => "No Editor recorded",
            Route::UnsupportedHost => "Unsupported host",
            Route::Fallback => "Newest reported Editor · Version differs",
            Route::Exact => "Exact project version",
            _ => "Version match unverified",
        };
        let host = self.runner.os.map_or("Unverified", |os| os.label());
        let editor = self.runner.editor.as_deref().unwrap_or("Unverified");
        let color = if self.runner.route == Route::Exact {
            0xd5dce8
        } else {
            WARN
        };
        let note = "Last probe only. Check the runner in Settings → Runners. Local edits and unsaved scenes are excluded.";
        panel
            .child(field("Runner host", host.into(), 0xd5dce8))
            .child(field("Project Unity", project.into(), 0xd5dce8))
            .child(field("Runner Unity", editor.into(), 0xd5dce8))
            .child(field("Selection", status.into(), color))
            .child(label(note))
    }
}

impl StudioApp {
    pub(super) fn profile_owner(&self) -> Option<Arc<dyn Source>> {
        if self.editor.lab.is_some() {
            #[cfg(debug_assertions)]
            if let Some(fixture) = replay::owner(self) {
                return Some(fixture);
            }
            return None;
        }
        Some(self.backend.studio()?)
    }

    pub(super) fn profile_facts(&self, cx: &Context<Self>, target: BuildTarget) -> Option<Facts> {
        let owner = self.profile_owner()?;
        let read = self
            .editor
            .profile_check
            .settings
            .as_ref()
            .filter(|c| c.current(&owner))
            .and_then(|c| c.result.as_ref());
        let saved = read.map(|(result, _)| result);
        // A keyboard jump can precede the first render of the new project's
        // Ship form. Never evaluate the previous project's draft in that gap.
        let draft = (target == BuildTarget::Android
            && self.ship.loaded_for.as_ref() == Some(owner.profile_root()))
        .then(|| {
            Android::preview(
                self.ship.app_bundle,
                &self.ship.keystore.read(cx).text,
                &self.ship.key_alias.read(cx).text,
            )
        });
        let android = saved.map_or(draft, |s| s.android);
        Some(Facts {
            runner: owner.runner(target, saved),
            android,
            checked: saved.is_some(),
            changed: saved.is_some() && android.zip(draft).is_some_and(|(a, b)| a != b),
            project_version: saved.and_then(|s| s.project_version.clone()),
            age: read.map(|(_, at)| at.elapsed().as_secs()),
        })
    }

    pub(super) fn settings_check_control(
        &self,
        owner: &Arc<dyn Source>,
        target: BuildTarget,
        picker: bool,
        cx: &mut Context<Self>,
    ) -> Div {
        let prior = self
            .editor
            .profile_check
            .settings
            .as_ref()
            .filter(|c| c.current(owner));
        if prior.is_some_and(|p| p.result.is_none()) {
            return row().child(label("Reading saved profile…"));
        }
        let shown = prior.map(|p| p.token.clone());
        let title = if prior.is_some() {
            "Recheck settings"
        } else {
            "Read saved settings"
        };
        let owner = Arc::downgrade(owner);
        row().child(measured(
            &self.editor,
            "read-build-settings",
            choice("read-build-settings", title, false).on_click(cx.listener(
                move |s, _, w, cx| {
                    let Some(studio) = s.profile_owner() else {
                        return;
                    };
                    if !w.is_window_active()
                        || !s.owns_build_card(Some(studio.profile_root()), picker, w)
                        || s.ship.loaded_for.as_ref() != Some(studio.profile_root())
                    {
                        return;
                    }
                    let profile = &mut s.editor.profile_check;
                    let current_target = if picker {
                        profile.chooser.as_ref().map(|c| c.target)
                    } else {
                        s.ship.target
                    };
                    if current_target != Some(target) {
                        return;
                    }
                    let active = profile.settings.as_ref().filter(|c| c.current(&studio));
                    if !current_control(
                        &owner,
                        &studio,
                        shown.as_ref(),
                        active.map(|c| (&c.token, c.result.is_some())),
                    ) {
                        return;
                    }
                    let token = Arc::new(());
                    let root = studio.profile_root().clone();
                    profile.show_detail(
                        if target == BuildTarget::Android {
                            Detail::Signing
                        } else {
                            Detail::Support
                        },
                        0,
                    );
                    profile.settings = Some(Check {
                        owner: owner.clone(),
                        token: token.clone(),
                        result: None,
                    });
                    cx.notify();
                    cx.spawn(async move |this, cx| {
                        let read = cx
                            .background_executor()
                            .spawn(async move { Saved::read(&root) })
                            .await;
                        let _ = this.update(cx, |s, cx| {
                            let owner = s.profile_owner();
                            let profile = &mut s.editor.profile_check;
                            let Some(check) = profile
                                .settings
                                .as_mut()
                                .filter(|c| Arc::ptr_eq(&token, &c.token))
                            else {
                                return;
                            };
                            if owner.as_ref().is_some_and(|studio| check.current(studio)) {
                                check.result = Some((read, Instant::now()));
                            } else {
                                profile.settings = None;
                            }
                            cx.notify();
                        });
                    })
                    .detach();
                },
            )),
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn facts(route: Route, android: Option<Android>) -> Facts {
        Facts {
            runner: RunnerCheck {
                route,
                os: None,
                editor: None,
            },
            android,
            checked: true,
            changed: false,
            project_version: None,
            age: Some(0),
        }
    }

    #[test]
    fn settings_read_is_bound_to_owner_and_completed_request() {
        let studio = Arc::new("project");
        let same_path = Arc::new("project");
        let owner = Arc::downgrade(&studio);
        let token = Arc::new(());
        let old = Arc::new(());
        let current = Some((&token, true));
        assert!(current_control(&owner, &studio, None, None));
        assert!(!current_control(&owner, &same_path, None, None));
        assert!(!current_control(&owner, &studio, None, current));
        assert!(!current_control(&owner, &studio, Some(&old), current));
        assert!(!current_control(
            &owner,
            &studio,
            Some(&token),
            Some((&token, false))
        ));
        assert!(!current_control(&owner, &same_path, Some(&token), current));
        assert!(current_control(&owner, &studio, Some(&token), current));
    }

    #[test]
    fn android_settings_never_mask_an_unrelated_target_or_route() {
        let invalid = facts(Route::Unprobed, None);
        assert_eq!(
            invalid.issue(BuildTarget::Android),
            Some(Blocker(Detail::Signing, 0, UNREADABLE.into()))
        );
        assert_eq!(
            invalid.issue(BuildTarget::Webgl).unwrap().0,
            Detail::Support
        );
        assert!(facts(Route::Local, None).issue(BuildTarget::Ios).is_none());
        let mut changed = facts(Route::Exact, Some(Android::preview(false, "", "")));
        changed.changed = true;
        assert_eq!(
            changed.issue(BuildTarget::Android).unwrap().0,
            Detail::Signing
        );
        assert!(changed.issue(BuildTarget::Webgl).is_none());
    }

    #[test]
    fn runner_bundle_and_draft_signing_have_explicit_diagnostics() {
        let bundle = Some(Android::preview(true, "", ""));
        assert!(facts(Route::Local, bundle)
            .issue(BuildTarget::Android)
            .is_none());
        let remote = facts(Route::Exact, bundle);
        let Blocker(detail, _, why) = remote.issue(BuildTarget::Android).unwrap();
        assert_eq!(detail, Detail::Signing);
        assert!(why.contains("APK"));
        let mut draft = facts(
            Route::Exact,
            Some(Android::preview(true, "private", "private")),
        );
        draft.checked = false;
        let draft_note = draft.issue(BuildTarget::Android).unwrap().2;
        assert!(draft_note.contains("draft") && !draft_note.contains("private"));
    }
}
