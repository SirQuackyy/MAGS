# Smart scene merge & devlog drafts

## Smart scene / prefab merge

Unity scenes, prefabs and other text-serialized assets are YAML files with one
document per object (`--- !u!<classId> &<fileID>`). Git's line merge treats two
edits on neighbouring lines as a conflict even when they touch different
objects or properties; UnityYAMLMerge (when installed) helps, but leaves real
overlaps as conflict markers.

The studio now merges these files structurally (`studio-core/src/yaml_merge/`):

* **Objects** are matched by fileID, **properties** by key, and lists with an
  identity per item — `m_Component`, `m_Children`, `m_Roots`, prefab
  `m_Modifications` (per target + property path), material property lists —
  item by item. A change on one side is taken; the same change on both sides is
  taken once; additions from both sides are all kept (yours first).
* **Real conflicts** remain: the same property changed to different values, an
  object deleted on one side and changed on the other, a list reordered
  differently on both sides, or the same new object added differently.
* **Formatting is preserved**: every object and property keeps its raw lines,
  so untouched parts are written back byte for byte (document order,
  `--- !u!` headers and `stripped` flags included).
* **Fallback**: binary-serialized assets, Git LFS pointers, delete/modify of a
  whole file, or any conflict in a non-Unity file keep the old behaviour — the
  merge is aborted and the conflict reported. Nothing is ever dropped silently.

Where it runs: the merge queue (role branches → integration branch) and
**Merge into my project**. When every conflict merges structurally, the merge
simply completes. When real conflicts remain, the merge is aborted (your
checkout is unchanged) and a session is saved in the repository's git dir
(`.git/studio-scene-merges/`, never committed). A yellow banner opens
**Resolve scene conflicts**:

* conflicts grouped by GameObject, written as sentences:
  `Level/Player › Transform › Local Position: yours (0, 1, 3) vs theirs (2, 1, 0)`
  (script names come from `.meta` GUIDs);
* click **Keep yours** / **Keep theirs**, or **Type a value** for one-line
  properties; bulk "keep yours/theirs for this object" and "for everything";
* **Preview result** shows what changes in your version (the same semantic
  summary as the diff review); **Show YAML** shows the raw lines;
* **Apply & finish merge** redoes the merge with your choices and commits it
  (your git identity, or the studio's when none is configured). Into your
  project it is recorded like a normal merge (Undo merge works); into an
  integration branch the merge queue runs again.

A session goes stale when your branch or the feature moves on; it then asks you
to merge again instead of applying old choices.

## Devlog drafts

The **Devlog** tab writes a draft post from what actually happened in a window
(this week, last week, last 14 days):

* merged features (titles + blueprint summaries), decision records
  (`Docs/decisions`), fixed bugs from the backlog, performance and build-size
  changes (Performance history), AI and human playtests, and the queued backlog
  as "What's next";
* media ranked best-first from `Marketing/` (store kit GIFs, screenshots),
  `Tests/Golden/`, `Docs/Playtests/` (heatmaps) and playtest shots — GIFs and
  store-kit output first, newer files and file names that mention a feature
  ranked up, oversized files pushed down, at most two per folder. **Capture a
  GIF** records 8 s from the open Unity Editor (explicit click);
* tone (casual / technical / patch notes), audience (players / developers) and
  length; the Ideation agent writes it in a read-only turn with structured
  output, and only the media that was offered can be used. **Quick template**
  makes a draft without an agent.

Drafts are Markdown with front-matter in `Docs/Devlog/<date>-<slug>.md`; edit
and preview them in the tab, insert media, and copy them out:

| export | for |
|---|---|
| Markdown | GitHub, Discord, Markdown blogs |
| Steam event (BBCode) | Steamworks → Events & Announcements. Steam's markup (`[h1]`, `[b]`, `[list][*]`, `[url=…]`, `[img]`) — images are uploaded in the event editor (JPG, PNG, animated GIF; shown up to 800 px wide) |
| HTML | rich-text editors such as itch.io's devlog editor |

Posting is always manual: the studio never posts and never stores Steam or
itch.io credentials for this.
