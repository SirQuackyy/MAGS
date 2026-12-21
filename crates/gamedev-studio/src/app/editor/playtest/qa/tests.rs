use super::*;

fn pin() -> Pin {
    Pin::Clean("a".repeat(40))
}

fn result() -> Value {
    json!({
        "mode":"EditMode","passed":5,"failed":1,"skipped":0,"inconclusive":0,
        "failures":[{"name":"Pier.LightEnabled","message":"private failure output","stack":"private frames"}]
    })
}

fn stopped() -> Editor {
    let mut e = Editor {
        mode: Mode::Playtest,
        connected: true,
        state: json!({"activeScene":"Assets/Test.unity","playing":false,"dirty":false}),
        peer: Some(Peer {
            project: "test-project".into(),
            version: "fixture".into(),
            pid: 789,
            epoch: Some("before".into()),
            screenshot: false,
            shader_preview: false,
            shader_scene_mesh: false,
        }),
        ..Default::default()
    };
    e.journal.push(Event::Sent, Frames::default());
    e.received(Reply::Measured(
        Operation::Play("enter"),
        Ok(json!({"isPlaying":true})),
        Instant::now(),
        pin(),
    ));
    e.connected = true;
    e.peer.as_mut().unwrap().epoch = Some("play".into());
    e.state["playing"] = json!(true);
    e.record_play(Event::Input(1, true));
    e.record_play(Event::Input(1, false));
    e.received(Reply::Measured(
        Operation::Play("exit"),
        Ok(json!({"isPlaying":false})),
        Instant::now(),
        pin(),
    ));
    e.state["playing"] = json!(false);
    e.connected = true;
    e.peer.as_mut().unwrap().epoch = Some("stopped".into());
    e.journal.selected = Some(3);
    e
}

fn receipt(e: &mut Editor, revision: Pin) {
    e.received(Reply::Measured(
        Operation::Tests,
        Ok(result()),
        Instant::now(),
        revision,
    ));
}

#[test]
fn playtest_qa_reconnect_preserves_the_dispatched_event_and_failure_without_replay() {
    let mut e = stopped();
    assert_eq!(e.journal.play_candidate(3), Some("a".repeat(40).as_str()));
    assert_eq!(e.journal.play_candidate(5), None);
    e.qa_request();
    e.journal.selected = Some(4);
    receipt(&mut e, pin());
    assert_eq!(e.journal.selected, Some(4));
    assert_eq!(e.journal.counterpart(3), Some((6, "QA #6".to_owned())));
    assert_eq!(e.journal.counterpart(4), None);
    let mut reconnected = Editor {
        journal: std::mem::take(&mut e.journal),
        ..Default::default()
    };
    reconnected.received(Reply::Lost("offline".into()));
    let j = &mut reconnected.journal;
    assert_eq!(j.counterpart(6), Some((3, "Event #3".to_owned())));
    let Event::Qa(report) = &j.entries[0].2 else {
        panic!("missing test event")
    };
    assert_eq!(report.counts, Some([5, 1, 0, 0]));
    assert_eq!(report.pin, pin());
    assert_eq!(report.names, vec!["Pier.LightEnabled"]);
    assert!(!format!("{report:?}").contains("private"));
    assert!(report.alert());
    for _ in 0..HISTORY - 3 {
        j.push(Event::Capture(false), Frames::default());
    }
    assert_eq!(j.entries.back().unwrap().0, 4);
    assert_eq!(j.counterpart(6), None);
}

#[test]
fn playtest_qa_does_not_infer_a_match_from_selection_or_short_ids() {
    let replacement = Pin::Clean(format!("{}b", "a".repeat(39)));
    assert_eq!(bracket(pin(), replacement.clone()), Pin::Changed);
    assert_eq!(bracket(Pin::Dirty, pin()), Pin::Dirty);
    assert_eq!(bracket(Pin::Unverified, pin()), Pin::Unverified);
    for candidate in [replacement, Pin::Changed, Pin::Dirty, Pin::Unverified] {
        let mut e = stopped();
        e.qa_request();
        receipt(&mut e, candidate);
        assert_eq!(e.journal.counterpart(6), None);
    }
    for variation in 0..8 {
        let mut e = stopped();
        match variation {
            0 => e.peer.as_mut().unwrap().project = "another".into(),
            1 => e.peer.as_mut().unwrap().pid += 1,
            2 => e.state["activeScene"] = json!("Assets/Other.unity"),
            3 => e.state["dirty"] = json!(true),
            4 => e.journal.browsing = true,
            5 => e.journal.selected = Some(1), // Play requested, not an observed Play input
            6 => e.journal.selected = Some(5), // Stop reply, outside the original interval
            _ => e.journal.clear_context(),
        }
        e.qa_request();
        receipt(&mut e, pin());
        assert_eq!(e.journal.counterpart(6), None, "variation {variation}");
    }
}

#[test]
fn playtest_qa_refuses_a_failed_stop_or_changed_checkout_and_forgets_the_previous_play() {
    let origin = Origin {
        root: "A".into(),
        pid: 14,
        scene: "Assets/Test.unity".into(),
    };
    for observed in [Pin::Clean("b".repeat(40)), Pin::Unverified, Pin::Dirty] {
        let mut context = ContextLink {
            playing: Some(Interval {
                origin: origin.clone(),
                head: "a".repeat(40),
                first: 1,
                last: 1,
            }),
            pending: Some(3),
            ..Default::default()
        };
        context.close(Some(origin.clone()), observed, 4);
        assert_eq!(context.resolve(Some(origin.clone()), &pin()), None);
    }
    let mut e = stopped();
    e.qa_request();
    e.qa_receipt(&Operation::Play("exit"), None, pin());
    receipt(&mut e, pin());
    assert!(e.journal.counterpart(6).is_none());
    e.journal.push(Event::Sent, Frames::default());
    assert_eq!(e.journal.entries.len(), 1);
    assert!(e.journal.selected.is_none());
    assert!(e.journal.qa.stopped.is_none());
}

#[test]
fn playtest_qa_treats_ambiguous_and_empty_results_as_unconfirmed_or_incomplete() {
    for bad in [
        None,
        Some(json!({})),
        Some(json!({"mode":"PlayMode","passed":1,"failed":0,"skipped":0,"inconclusive":0})),
        Some(json!({"mode":"EditMode","passed":5,"failed":-1,"skipped":0,"inconclusive":0})),
    ] {
        let report = Report::read(bad.as_ref(), pin(), Some(3));
        assert_eq!(report.context, None);
        assert_eq!(report.counts, None);
        assert!(report.alert());
    }
    let mut v = result();
    v["failed"] = json!(0);
    v["passed"] = json!(0);
    assert!(Report::read(Some(&v), pin(), Some(3)).alert());
    v["passed"] = json!(2);
    assert!(Report::read(Some(&v), pin(), Some(3)).alert());
    v["failures"] = json!([]);
    assert!(!Report::read(Some(&v), pin(), Some(3)).alert());
    v["skipped"] = json!(1);
    assert!(Report::read(Some(&v), pin(), Some(3)).alert());
}

#[test]
fn playtest_qa_failure_names_and_rows_are_bounded() {
    let mut v = result();
    v["failed"] = json!(200);
    v["failures"] = json!(vec![
        json!({"name":format!("a\n\u{202e}{}","z".repeat(600))});
        200
    ]);
    let report = Report::read(Some(&v), pin(), Some(3));
    assert_eq!(report.names.len(), MAX_FAILURES);
    assert!(report
        .names
        .iter()
        .all(|s| s.chars().count() == 240 && s.starts_with("a �")));
}

#[test]
fn playtest_qa_a_visit_to_another_scene_cannot_be_attributed_to_the_original_one() {
    let mut e = stopped();
    e.journal.push(Event::Sent, Frames::default());
    e.qa_receipt(
        &Operation::Play("enter"),
        Some(&json!({"isPlaying":true})),
        pin(),
    );
    assert!(e.journal.qa.playing.is_some());
    e.state["playing"] = json!(true);
    e.state["activeScene"] = json!("Assets/Transient.unity");
    e.record_play(Event::Input(1, true));
    e.state["activeScene"] = json!("Assets/Test.unity");
    e.qa_receipt(
        &Operation::Play("exit"),
        Some(&json!({"isPlaying":false})),
        pin(),
    );
    assert!(e.journal.qa.playing.is_none());
    assert!(e.journal.qa.stopped.is_none());
}

#[test]
fn visiting_another_scene_between_inputs_invalidates_candidate_even_on_return() {
    for playing in [true, false] {
        let mut editor = stopped();
        if playing {
            editor.journal.qa.playing = editor.journal.qa.stopped.take();
            editor.state["playing"] = json!(true);
        }
        editor.state["activeScene"] = json!("Assets/Other.unity");
        editor.check_play_origin();
        editor.state["activeScene"] = json!("Assets/Test.unity");
        editor.check_play_origin();
        assert!(editor.journal.qa.stopped.is_none());
        assert!(editor.journal.qa.playing.is_none());
        editor.qa_request();
        receipt(&mut editor, pin());
        assert_eq!(editor.journal.counterpart(6), None);
    }
}
