use super::*;
#[test]
fn folded_rows_remain_searchable_and_reveal_by_id() {
    let mut tree = Hierarchy::default();
    let rows = vec![
        json!({"id":"a","scene":"A","name":"Parent","depth":0}),
        json!({"id":"b","scene":"A","name":"Pier Lantern","depth":1}),
        json!({"id":"c","scene":"A","name":"Pier Lantern","depth":1}),
        json!({"id":"d","scene":"B","name":"Pier Lantern","depth":0}),
    ];
    tree.rebuild(&rows, false);
    tree.toggle("a");
    assert_eq!(tree.visible(""), vec![0, 3]);
    assert_eq!(tree.visible("Lantern PIER"), vec![1, 2, 3]);
    assert_eq!(
        tree.selected_path(Some("c")).unwrap(),
        "A  /  Parent  /  Pier Lantern  ·  2"
    );
    assert_eq!(tree.nodes[3].parent, None);
    tree.reveal(2);
    assert_eq!(tree.visible(""), vec![0, 1, 2, 3]);
    tree.toggle("a");
    tree.rebuild(&rows[1..], false);
    assert!(tree.folded.is_empty());
}

fn groups() -> Vec<Value> {
    vec![
        json!({"id":"root","scene":"Assets/East/Pier.unity","name":"Wharf","depth":0}),
        json!({"id":"first","scene":"Assets/East/Pier.unity","name":"Lantern","depth":1}),
        json!({"id":"second","scene":"Assets/East/Pier.unity","name":"Lantern","depth":1}),
        json!({"id":"bulb","scene":"Assets/East/Pier.unity","name":"Bulb","depth":2}),
        json!({"id":"other","scene":"Assets/West/Pier.unity","name":"Lantern","depth":0}),
    ]
}

#[test]
fn review_delete_needs_an_unambiguous_visible_leaf() {
    let mut t = Hierarchy::default();
    t.rebuild(&groups(), false);
    assert!(t.delete_candidate("first"));
    assert!(!t.delete_candidate("unknown"));
    assert!(!t.delete_candidate("root"));
    assert!(!t.delete_candidate("second"));
    t.toggle("root");
    assert!(!t.delete_candidate("first"));
    t.toggle("root");
    t.scene_cursor = Some(0);
    assert!(!t.delete_candidate("first"));
    t.scene_cursor = None;
    t.pending_select = Some("other".into());
    assert!(!t.delete_candidate("first"));
    t.clear_requests();
    assert!(t.delete_candidate("first"));
    t.rebuild(&groups(), true);
    assert!(!t.delete_candidate("first"));
    t.rebuild(&groups(), false);
    t.toggle_scene(0);
    t.scene_cursor = None;
    assert!(!t.delete_candidate("first"));
    t.toggle_scene(0);
    let mut ambiguous = groups();
    ambiguous[4]["id"] = json!("first");
    t.rebuild(&ambiguous, false);
    assert!(!t.delete_candidate("first"));
}

#[test]
fn qualified_search_does_not_change_folds_or_select_descendants_by_accident() {
    let mut t = Hierarchy::default();
    t.rebuild(&groups(), false);
    assert_eq!(t.scenes[0].title(), "East/Pier");
    assert_eq!(t.scenes[1].title(), "West/Pier");
    t.toggle("root");
    t.toggle_scene(0);
    t.toggle_scene(1);
    assert!(t.visible("").is_empty());
    assert_eq!(t.items(&[], false), vec![Item::Scene(0), Item::Scene(1)]);
    assert_eq!(t.visible("wharf LANTERN"), vec![1, 2]);
    assert_eq!(t.visible("Lantern"), vec![1, 2, 4]);
    assert_eq!(t.visible("east BULB"), vec![3]);
    let west = t.visible("Lantern west");
    assert_eq!(t.items(&west, true), vec![Item::Scene(1), Item::Object(4)]);
    assert!(t.visible("").is_empty());
    t.reveal(2);
    assert_eq!(t.visible(""), vec![0, 1, 2, 3]);
    t.rebuild(&groups()[4..], false);
    assert!(t.visible("").is_empty());
    assert_eq!(t.closed.len(), 1);
    t.rebuild(&groups()[..4], false);
    assert!(t.closed.is_empty());
}

#[test]
fn arrows_can_visit_collapsed_scenes_without_dispatching_an_object_selection() {
    let mut t = Hierarchy::default();
    t.rebuild(&groups(), false);
    t.toggle_scene(1);
    t.toggle_scene(0);
    assert_eq!(t.navigate(Command::Row(false), "first"), None);
    assert_eq!(t.scene_cursor, Some(1));
    assert_eq!(t.navigate(Command::Branch(true), "first"), None);
    assert_eq!(t.visible(""), vec![4]);
    assert_eq!(t.navigate(Command::Branch(true), "first"), Some(4));
    assert_eq!(t.navigate(Command::Branch(false), "other"), None);
    assert_eq!(t.scene_cursor, Some(1));
    assert_eq!(t.navigate(Command::Branch(false), "other"), None);
    assert!(t.visible("").is_empty());
    t.reveal(1);
    assert_eq!(t.navigate(Command::Branch(false), "first"), Some(0));
    assert_eq!(t.navigate(Command::Branch(false), "root"), None);
    assert_eq!(t.visible(""), vec![0]);
    assert_eq!(t.navigate(Command::Branch(false), "root"), None);
    assert_eq!(t.scene_cursor, Some(0));
}

#[test]
fn reordering_preserves_highlight_by_id_and_removal_invalidates_enter() {
    let mut rows = groups();
    let mut t = Hierarchy::default();
    t.rebuild(&rows, false);
    t.last_query = "Lantern".into();
    t.cursor = Some(1);
    let second = t.nodes[2].row_id.clone();
    rows.swap(1, 2);
    t.rebuild(&rows, false);
    assert_eq!(t.nodes[1].row_id, second);
    assert_eq!(t.cursor, Some(0));
    rows.remove(1);
    t.rebuild(&rows, false);
    assert_eq!(t.cursor, None);
    assert_eq!(t.visible("Lantern"), vec![1, 3]);
}

#[test]
fn selecting_a_parent_requires_the_same_live_tree_and_ancestry() {
    let mut editor = Editor {
        modern: true,
        connected: true,
        tree_revision: json!(6),
        state: json!({"selection":{"id":"second","parent":"root"},"treeRevision":6}),
        ..Default::default()
    };
    editor.tree.rebuild(&groups(), false);
    assert_eq!(editor.parent_index(), Some(0));
    editor.state["selection"]["parent"] = json!("other");
    assert_eq!(editor.parent_index(), None);
    editor.state["selection"]["parent"] = json!("root");
    editor.state["treeRevision"] = json!(7);
    assert_eq!(editor.parent_index(), None);
    editor.state["treeRevision"] = json!(6);
    editor.busy = true;
    assert_eq!(editor.parent_index(), None);
    editor.busy = false;
    editor.connected = false;
    assert_eq!(editor.parent_index(), None);
    editor.connected = true;
    editor.modern = false;
    assert_eq!(editor.parent_index(), None);
}

#[test]
fn legacy_rows_stay_distinct_and_empty_snapshots_clear_all_folds() {
    let mut t = Hierarchy::default();
    let rows = legacy_rows(&json!([{"name":"Pier Lantern"},{"name":"Pier Lantern"}]));
    t.rebuild(&rows, false);
    assert_ne!(t.nodes[0].row_id, t.nodes[1].row_id);
    assert!(t.index("").is_none());
    assert_eq!(t.visible("Lantern"), vec![0, 1]);
    t.rebuild(&groups(), false);
    t.toggle("root");
    t.toggle_scene(0);
    t.rebuild(&[], false);
    assert!(t.closed.is_empty() && t.folded.is_empty() && t.scene_cursor.is_none());
    assert_eq!(t.navigate(Command::Row(false), "root"), None);
}

#[test]
fn queued_hierarchy_frame_stays_on_the_selected_tree_pane_and_stream() {
    for change in ["none", "pane", "tree", "camera", "selection"] {
        let (send, ops) = async_channel::bounded(1);
        let mut editor = Editor {
            modern: true,
            connected: true,
            panel: Panel::Hierarchy,
            tree_revision: json!(6),
            state: json!({"revision":2,"playing":false,"treeRevision":6}),
            picture: Some(Picture {
                size: PreviewSize::Compact,
                image: Arc::new(RenderImage::new(vec![image::Frame::new(
                    image::RgbaImage::new(1, 1),
                )])),
                input: false,
                camera_ack: Some(1),
                transform_preview: false,
                axes: None,
                stream: 3,
                seq: 42,
                capture: now(),
                drops: 0,
            }),
            link: Some(Connection {
                root: PathBuf::new(),
                send,
                updates: async_channel::bounded(1).1,
                frames: async_channel::bounded(1).1,
                game: async_channel::bounded(1).1,
            }),
            ..Default::default()
        };
        editor.tree.rebuild(&groups(), false);
        editor.choose_row("first", false);
        editor.choose_row("first", true);
        let (select, start) = ops.try_recv().unwrap();
        let mut state = json!({
            "selection":{"id":"first"}, "revision":3, "playing":false, "treeRevision":6
        });
        match change {
            "pane" => editor.panel = Panel::Inspector,
            "tree" => state["treeRevision"] = json!(7),
            "camera" => editor.picture.as_mut().unwrap().stream += 1,
            "selection" => state["selection"]["id"] = json!("second"),
            _ => {}
        }
        editor.received(Reply::Result(select, Ok(state), start));
        assert!(editor.tree.pending_select.is_none() && editor.tree.frame_after_select.is_none());
        if change != "none" {
            assert!(ops.is_empty(), "{change}");
            continue;
        }
        let (Operation::Objects(mut frame), _) = ops.try_recv().unwrap() else {
            panic!("missing frame after double-click")
        };
        assert!(validate_camera_target(&mut frame, 4).is_err());
        assert!(validate_camera_target(&mut frame, 3).is_ok());
        assert_eq!(frame, json!({"action":"frame","id":"first","revision":3}));
    }
}
