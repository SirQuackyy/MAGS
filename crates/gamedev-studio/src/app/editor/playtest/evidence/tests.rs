use super::*;

fn pixels(w: u32, h: u32) -> Arc<RenderImage> {
    let data = image::RgbaImage::from_fn(w, h, |_, y| {
        image::Rgba(if y < h / 2 {
            [1, 81, 222, 255]
        } else {
            [211, 18, 3, 255]
        })
    });
    Arc::new(RenderImage::new(vec![image::Frame::new(data)]))
}

fn picture(seq: u64, capture: u64) -> Picture {
    Picture {
        size: PreviewSize::Compact,
        image: pixels(1, 1),
        input: false,
        camera_ack: None,
        transform_preview: false,
        axes: None,
        stream: 3,
        seq,
        capture,
        drops: 0,
    }
}

fn player() -> (Editor, [async_channel::Sender<Picture>; 2]) {
    let (game_source, game) = async_channel::bounded(1);
    let (scene_source, frames) = async_channel::bounded(1);
    let mut e = Editor {
        mode: Mode::Playtest,
        connected: true,
        state: json!({"playing":true,"paused":true}),
        game: Some(picture(595, 1000)),
        picture: Some(picture(633, 2320)),
        link: Some(Connection {
            root: Default::default(),
            send: async_channel::bounded(1).0,
            updates: async_channel::bounded(1).1,
            frames,
            game,
        }),
        ..Default::default()
    };
    e.journal.connected(0);
    (e, [game_source, scene_source])
}

#[test]
fn resize_keeps_bgra_order_top_down_on_both_wire_sizes_and_rejects_other_images() {
    for (w, h) in [(1280, 720), (960, 540)] {
        let image = thumbnail(&pixels(w, h)).unwrap();
        let data = image.as_bytes(0).unwrap();
        assert_eq!(data.len(), (W * H * 4) as usize);
        assert_eq!(&data[..4], &[1, 81, 222, 255]);
        assert_eq!(&data[data.len() - 4..], &[211, 18, 3, 255]);
    }
    assert!(thumbnail(&pixels(64, 64)).is_none());
}

#[test]
fn recorded_pair_uses_event_time_packets_even_after_reconnect_and_selection_changes() {
    let (mut e, _tx) = player();
    let pair = Frames::observe(&e, 2373, true);
    assert_eq!(pair.session, 1);
    assert_eq!(
        pair.slots[0].stamp,
        Some(Stamp {
            stream: 3,
            seq: 595,
            capture: 1000,
            held: true
        })
    );
    let scene = pair.slots[1].stamp.as_ref().unwrap();
    assert_eq!((scene.seq, pair.observed - scene.capture), (633, 53));
    assert_eq!(
        pair.observed - pair.slots[0].stamp.as_ref().unwrap().capture,
        1373
    );
    let original = e.game.as_ref().unwrap().image.clone();
    e.journal.push(Event::Reply("step", true, 13), pair);
    e.journal.selected = Some(1);
    e.game = Some(picture(688, 2500));
    let (id, token, images) = e.journal.take_job().unwrap();
    assert!(Arc::ptr_eq(images[0].as_ref().unwrap(), &original));
    e.received(Reply::Lost("Disconnected".into()));
    e.record_play(Event::Capture(false));
    assert!(e.journal.entries[0]
        .3
        .slots
        .iter()
        .all(|s| matches!(s.image, Image::Missing("Unity offline"))));
    let mut reconnect = Editor {
        journal: std::mem::take(&mut e.journal),
        ..Default::default()
    };
    let j = &mut reconnect.journal;
    j.connected(0);
    assert!(j.finish_job(id, &token, images));
    let old = &j.entries[1].3;
    assert_eq!(old.session, 1);
    assert_eq!(j.frames.session, 2);
    assert!(matches!(&old.slots[0].image,Image::Ready(image) if Arc::ptr_eq(image, &original)));
    j.advance(true);
    assert_eq!(j.selected, Some(2));
    assert!(j.entries[0].3.slots[0].stamp.is_none());
    j.advance(false);
    assert_eq!(j.selected, Some(1));
}

#[test]
fn blocked_replaced_still_and_stopped_sources_never_alias_each_other() {
    let (mut e, tx) = player();
    e.picture.as_mut().unwrap().stream = 4;
    let pair = Frames::observe(&e, 2373, true);
    assert!(pair.slots[0].stamp.is_none());
    assert_eq!(pair.slots[1].stamp.as_ref().unwrap().stream, 4);
    e.game.as_mut().unwrap().stream = 5;
    let pair = Frames::observe(&e, 2373, true);
    assert!(pair.slots[1].stamp.is_none());
    assert_eq!(pair.slots[0].stamp.as_ref().unwrap().stream, 5);
    e.state["playing"] = json!(false);
    e.still = Some("reference.png".into());
    let pair = Frames::observe(&e, 2373, true);
    assert!(matches!(
        pair.slots[0].image,
        Image::Missing("Outside Play")
    ));
    assert!(matches!(
        pair.slots[1].image,
        Image::Missing("Still selected")
    ));
    e.still = None;
    e.state["playing"] = json!(true);
    e.preview_gate = PreviewGate::resumed(3000);
    assert!(!Frames::observe(&e, 4000, true).queued());
    e.preview_gate = PreviewGate::default();
    drop(tx);
    assert!(!Frames::observe(&e, 4000, true).queued());
}

#[test]
fn slow_worker_cannot_block_key_release_or_revive_a_reset_or_foreign_journal() {
    let (mut e, _tx) = player();
    e.record_play(Event::Input(1, true));
    let (id, ticket, images) = e.journal.take_job().unwrap();
    assert!(e.journal.take_job().is_none());
    e.record_play(Event::Input(2, true));
    assert!(!e.journal.room());
    e.keys.store(195, Ordering::Release);
    e.capture = true;
    e.release();
    assert!(!e.capture);
    assert_eq!(e.keys.load(Ordering::Acquire), 64);
    assert_eq!(e.journal.entries[0].2, Event::Capture(false));
    assert!(e.journal.entries[0]
        .3
        .slots
        .iter()
        .all(|s| matches!(s.image, Image::Missing("Queue full"))));
    let (mut replacement, _tx2) = player();
    replacement.record_play(Event::Input(4, false));
    let (same_id, owner, _) = replacement.journal.take_job().unwrap();
    assert_eq!(same_id, id);
    assert!(!replacement.journal.finish_job(id, &ticket, images.clone()));
    assert!(Arc::ptr_eq(
        replacement.journal.frames.active.as_ref().unwrap(),
        &owner
    ));
    e.record_play(Event::Sent);
    assert_eq!(e.journal.entries.len(), 1);
    assert!(!e.journal.finish_job(id, &ticket, images));
    assert!(e.journal.frames.active.is_none());
    assert!(e.journal.room());
}

#[test]
fn finished_thumbnails_retire_on_eviction_and_new_play() {
    let (mut e, _tx) = player();
    for _ in 0..=HISTORY {
        e.record_play(Event::Input(1, false));
        let (id, ticket, images) = e.journal.take_job().unwrap();
        e.journal.finish_job(id, &ticket, images);
    }
    assert_eq!(e.journal.entries.len(), 64);
    assert_eq!(e.journal.frames.retired.len(), 2);
    e.journal.frames.retired.clear();
    e.record_play(Event::Sent);
    assert_eq!(e.journal.frames.retired.len(), 128);
    assert_eq!(e.journal.entries.len(), 1);
}

#[test]
fn capture_loss_and_reload_preserve_recorded_pixels_without_filling_missing_slots() {
    let (mut e, tx) = player();
    e.observe_play_origin(900);
    let mut pair = Frames::observe(&e, 2400, true);
    assert_eq!(pair.label(&e), "Recorded");
    let originals = pair.take();
    pair.finish(originals.clone());
    e.journal.push(Event::Input(1, true), pair);
    e.journal.selected = Some(1);
    e.journal.enlarged = Some(0);
    let owner = e.journal.identity.clone();
    drop(tx);
    assert_eq!(e.journal.entries[0].3.label(&e), "Recorded · Game lost");
    e.record_play(Event::Input(1, false));
    assert!(e.journal.entries[0]
        .3
        .slots
        .iter()
        .all(|slot| slot.stamp.is_none()));
    e.received(Reply::Lost("Offline".into()));
    assert_eq!(e.journal.entries[1].3.label(&e), "Recorded · Unity offline");
    let (mut reloaded, _active) = player();
    reloaded.record_play(Event::Capture(true));
    assert!(!reloaded.journal.owns_event(&owner, 1));
    reloaded.journal = std::mem::take(&mut e.journal);
    reloaded.journal.connected(3000);
    assert!(reloaded.journal.owns_event(&owner, 1));
    let old = &reloaded.journal.entries[1].3;
    assert_eq!(old.label(&reloaded), "Recorded · prior connection");
    for (slot, original) in old.slots.iter().zip(&originals) {
        assert!(
            matches!(&slot.image, Image::Ready(image) if Arc::ptr_eq(image, original.as_ref().unwrap()))
        );
    }
    reloaded.journal.advance(true);
    assert_eq!(reloaded.journal.enlarged, None);
    assert_eq!(reloaded.journal.selected, Some(2));
    assert!(reloaded.journal.entries[0]
        .3
        .slots
        .iter()
        .all(|slot| slot.stamp.is_none()));
    // Even with the same stream and packet numbers, both old packets predate attachment.
    assert!(!Frames::observe(&reloaded, 3100, true).queued());
    reloaded.game = Some(picture(595, 3101));
    reloaded.picture = Some(picture(633, 3102));
    assert!(Frames::observe(&reloaded, 3110, true).queued());
    assert!(!reloaded.journal.entries[0].3.queued());
}

#[test]
fn transient_scene_change_retires_both_old_packets_before_the_next_event() {
    let (mut e, _tx) = player();
    e.state["activeScene"] = json!("Assets/A.unity");
    e.observe_play_origin(900);
    let old = Frames::observe(&e, 2400, true);
    assert!(old.queued());
    e.state["activeScene"] = json!("Assets/B.unity");
    e.observe_play_origin(2500);
    e.state["activeScene"] = json!("Assets/A.unity");
    e.observe_play_origin(2600);
    assert_eq!(old.label(&e), "Recorded · earlier view");
    assert!(!Frames::observe(&e, 2700, true).queued());
    e.picture = Some(picture(634, 2701));
    let pair = Frames::observe(&e, 2702, true);
    assert!(matches!(
        pair.slots[0].image,
        Image::Missing("Earlier view")
    ));
    assert!(matches!(pair.slots[1].image, Image::Queued(_)));
}
