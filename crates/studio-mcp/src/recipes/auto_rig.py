# Recipe: auto_rig
# Rigify "Human (Meta-Rig)" scaled/aligned to the mesh bounds -> generate the Rigify rig -> parent the
# meshes with automatic (bone heat) weights -> build a clean deform-only armature (DEF bones,
# re-parented to their nearest deform ancestor, optionally renamed to Unity Humanoid names) and export
# meshes + that armature as FBX. Optionally saves the full Rigify rig as a .blend for hand animation.
# args: {"input", "output",
#        "rename": {"DEF-spine": "Hips", ...}   (empty = keep Rigify DEF names),
#        "humanBones": {"Hips": "DEF-spine", ...} (Unity human bone -> Rigify DEF bone, for the mapping file),
#        "facing": "-Y" | "+Y", "fingers": true, "face": false, "fitWidth": true,
#        "armatureName": "Armature", "saveBlend": "<abs .blend>" | "", "mappingFile": "<abs .json>" | ""}
# Requires Blender with the bundled Rigify add-on. Real-Blender behaviour is not exercised by the
# studio's CI (no Blender there): the fit is a bounds heuristic — check weightCoverage and the
# contact sheet / turntable before submitting.

import re

import addon_utils


def enable_rigify():
    try:
        addon_utils.enable("rigify", default_set=True, persistent=False)
    except Exception as e:  # noqa: BLE001
        warn("enabling rigify raised: %s" % e)
    if not hasattr(bpy.ops.object, "armature_human_metarig_add") or not hasattr(bpy.ops.pose, "rigify_generate"):
        raise RuntimeError("the Rigify add-on is not available in this Blender build")


def descendants(arm_data, name):
    out = []
    b = arm_data.edit_bones.get(name)
    if b is None:
        return out
    stack = list(b.children)
    while stack:
        c = stack.pop()
        out.append(c.name)
        stack.extend(c.children)
    return out


def strip_existing_rigs(objs):
    """Unbind meshes from any armature in the input and delete those armatures."""
    arms = [o for o in objs if o.type == "ARMATURE"]
    if arms:
        warn("input already had %d armature(s); they were removed and the mesh re-rigged" % len(arms))
    for m in meshes(objs):
        mw = m.matrix_world.copy()
        for mod in [x for x in m.modifiers if x.type == "ARMATURE"]:
            m.modifiers.remove(mod)
        m.vertex_groups.clear()
        m.parent = None
        m.matrix_world = mw
    for a in arms:
        bpy.data.objects.remove(a, do_unlink=True)


def fit_metarig(meta, ms, facing, fit_width, fingers, face):
    select_only([meta])
    bpy.ops.object.mode_set(mode="EDIT")
    doomed = []
    if not face:
        doomed += descendants(meta.data, "spine.006")
    if not fingers:
        for side in ("L", "R"):
            doomed += descendants(meta.data, "hand." + side)
    for n in doomed:
        eb = meta.data.edit_bones.get(n)
        if eb is not None:
            meta.data.edit_bones.remove(eb)
    bpy.ops.object.mode_set(mode="OBJECT")
    pts = []
    for b in meta.data.bones:
        pts.append(b.head_local)
        pts.append(b.tail_local)
    m_lo_z = min(p.z for p in pts)
    m_hi_z = max(p.z for p in pts)
    m_w = max(abs(p.x) for p in pts) * 2.0
    lo, hi = world_bbox(ms)
    height = hi.z - lo.z
    if height <= 1e-4:
        raise ValueError("mesh has no height")
    s = height / max(m_hi_z - m_lo_z, 1e-4)
    sx = s
    if fit_width and m_w > 1e-4:
        ratio = (hi.x - lo.x) / (m_w * s)
        sx = s * min(max(ratio, 0.8), 1.25)
        if ratio < 0.8 or ratio > 1.25:
            warn("mesh width/height ratio is unusual (%.2f x the metarig); arms may not line up — is it in a T/A pose facing %s?" % (ratio, facing))
    meta.scale = (sx, s, s)
    meta.rotation_euler = (0.0, 0.0, math.pi if facing == "+Y" else 0.0)
    meta.location = Vector(((lo.x + hi.x) / 2.0, (lo.y + hi.y) / 2.0, lo.z - m_lo_z * s))
    bpy.context.view_layer.update()
    select_only([meta])
    bpy.ops.object.transform_apply(location=True, rotation=True, scale=True)
    return {"scale": round(s, 4), "widthScale": round(sx / s, 4), "height": round(height, 4), "removedBones": len(doomed)}


def generated_rig(meta):
    rig = getattr(meta.data, "rigify_target_rig", None)
    if rig is not None:
        return rig
    for o in bpy.data.objects:
        if o.type == "ARMATURE" and o is not meta and o.data.get("rig_id") is not None:
            return o
    return bpy.data.objects.get("rig")


def coverage(ms, deform_names):
    per = []
    tot_v = 0
    tot_w = 0
    for m in ms:
        idx = {vg.index for vg in m.vertex_groups if vg.name in deform_names}
        n = len(m.data.vertices)
        w = 0
        for v in m.data.vertices:
            for g in v.groups:
                if g.group in idx and g.weight > 0.001:
                    w += 1
                    break
        per.append({"mesh": m.name, "vertices": n, "weighted": w, "coverage": round(w / float(max(n, 1)), 4)})
        tot_v += n
        tot_w += w
    return round(tot_w / float(max(tot_v, 1)), 4), per


def clean_parents(rig, meta, deform):
    """Parent for each DEF bone in the game rig. Uses the metarig hierarchy (so legs hang under the
    hips and forearms under the last upper-arm twist segment), then segment order (`.001` follows
    its base bone), then the generated rig's own parent chain."""
    meta_parent = {b.name: (b.parent.name if b.parent is not None else None) for b in meta.data.bones}
    defs = set(deform)

    def seg_tail(p):
        best = "DEF-" + p if ("DEF-" + p) in defs else None
        i = 1
        while ("DEF-%s.%03d" % (p, i)) in defs and ("%s.%03d" % (p, i)) not in meta_parent:
            best = "DEF-%s.%03d" % (p, i)
            i += 1
        return best

    out = {}
    for dn in deform:
        x = dn[4:] if dn.startswith("DEF-") else dn
        parent = None
        if x in meta_parent:
            p = meta_parent[x]
            while p is not None and parent is None:
                parent = seg_tail(p)
                p = meta_parent.get(p)
        else:
            m = re.match(r"^(.*)\.(\d{3})$", x)
            if m:
                n = int(m.group(2))
                prev = "DEF-" + m.group(1) if n == 1 else "DEF-%s.%03d" % (m.group(1), n - 1)
                if prev in defs:
                    parent = prev
            if parent is None:
                b = rig.data.bones[dn].parent
                while b is not None and not b.use_deform:
                    b = b.parent
                parent = b.name if b is not None else None
        out[dn] = parent if parent != dn else None
    return out


def build_game_rig(rig, meta, rename, name):
    """Copy the DEF bones into a fresh armature with a clean deform-only hierarchy."""
    ensure_object_mode()
    deform = [b.name for b in rig.data.bones if b.use_deform]
    parents = clean_parents(rig, meta, deform)
    select_only([rig])
    bpy.ops.object.mode_set(mode="EDIT")
    rest = {}
    for n in deform:
        eb = rig.data.edit_bones[n]
        rest[n] = (eb.head.copy(), eb.tail.copy(), eb.roll)
    bpy.ops.object.mode_set(mode="OBJECT")
    data = bpy.data.armatures.new(name)
    arm = bpy.data.objects.new(name, data)
    bpy.context.scene.collection.objects.link(arm)
    arm.matrix_world = rig.matrix_world.copy()
    select_only([arm])
    bpy.ops.object.mode_set(mode="EDIT")

    def nn(n):
        return rename.get(n, n)

    for n in deform:
        h, t, r = rest[n]
        eb = data.edit_bones.new(nn(n))
        eb.head = h
        eb.tail = t
        eb.roll = r
        eb.use_deform = True
    for n in deform:
        if parents[n] is not None:
            data.edit_bones[nn(n)].parent = data.edit_bones[nn(parents[n])]
    bpy.ops.object.mode_set(mode="OBJECT")
    roots = [b.name for b in data.bones if b.parent is None]
    if len(roots) > 1:
        warn("the game rig has %d root bones (%s); Unity Humanoid expects one hierarchy under Hips" % (len(roots), ", ".join(roots[:6])))
    return arm, deform


def main(args):
    rename = args.get("rename") or {}
    human = args.get("humanBones") or {}
    objs = import_any(args["input"])
    ms = meshes(objs)
    if not ms:
        raise ValueError("no meshes in " + args["input"])
    strip_existing_rigs(objs)
    for o in [o for o in bpy.data.objects if o.type not in ("MESH",)]:
        bpy.data.objects.remove(o, do_unlink=True)
    ms = meshes(list(bpy.data.objects))
    apply_transforms(ms, "bottom-center")
    enable_rigify()
    ensure_object_mode()
    bpy.ops.object.armature_human_metarig_add()
    meta = bpy.context.active_object
    if meta is None or meta.type != "ARMATURE":
        raise RuntimeError("Rigify did not create a metarig")
    fit = fit_metarig(meta, ms, args.get("facing", "-Y"), args.get("fitWidth", True), args.get("fingers", True), args.get("face", False))
    select_only([meta])
    bpy.ops.pose.rigify_generate()
    rig = generated_rig(meta)
    if rig is None:
        raise RuntimeError("Rigify generation produced no rig")
    ensure_object_mode()
    select_only(ms + [rig])
    bpy.context.view_layer.objects.active = rig
    bpy.ops.object.parent_set(type="ARMATURE_AUTO")
    deform_names = {b.name for b in rig.data.bones if b.use_deform}
    cov, per = coverage(ms, deform_names)
    if cov < 0.98:
        warn("automatic weights covered only %.1f%% of the vertices (bone heat can fail on non-manifold or intersecting meshes) — fix the mesh or paint the rest" % (cov * 100.0))
    blend = args.get("saveBlend") or ""
    if blend:
        d = os.path.dirname(blend)
        if d and not os.path.isdir(d):
            os.makedirs(d)
        bpy.ops.wm.save_as_mainfile(filepath=blend, copy=True)
    arm, deform = build_game_rig(rig, meta, rename, args.get("armatureName") or "Armature")
    for m in ms:
        for vg in m.vertex_groups:
            if vg.name in rename:
                vg.name = rename[vg.name]
        for mod in m.modifiers:
            if mod.type == "ARMATURE":
                mod.object = arm
        m.parent = arm
        m.matrix_parent_inverse = arm.matrix_world.inverted()
    keep = set(ms + [arm])
    for o in list(bpy.data.objects):
        if o not in keep:
            bpy.data.objects.remove(o, do_unlink=True)
    names = [b.name for b in arm.data.bones]
    mapping = {}
    for unity, src in human.items():
        n = rename.get(src, src)
        if n in names:
            mapping[unity] = n
    missing = [u for u in (args.get("requiredHumanBones") or []) if u not in mapping]
    mf = args.get("mappingFile") or ""
    if mf:
        with open(mf, "w", encoding="utf-8") as f:
            json.dump({"format": "gds-humanoid-map/1", "rig": "rigify", "renamed": bool(rename), "human": mapping, "bones": names}, f, indent=2)
    export_any(args["output"], [arm] + ms, anim=False)
    return {
        "output": args["output"],
        "boneCount": len(names),
        "bones": names[:300],
        "weightCoverage": cov,
        "meshes": per,
        "humanMap": mapping,
        "missingHumanBones": missing,
        "fit": fit,
        "blend": blend,
        "mappingFile": mf,
        "summary": summary(list(bpy.data.objects)),
    }


run(main)
