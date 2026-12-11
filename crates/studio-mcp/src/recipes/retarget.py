# Recipe: retarget
# Bake animation clips from source armatures (e.g. Mixamo FBX downloads, `mixamorig:` bone names)
# onto a target rig (e.g. an auto_rig output) through a bone-name map, and export one FBX per clip.
#
# Method (world-space delta retarget):
#   1. the source is scaled so its hips height matches the target's;
#   2. "reference pose": the source is posed so every mapped bone points like the target's rest
#      bone (fixes T-pose vs A-pose differences);
#   3. a helper bone per mapped pair is parented to the source bone such that, in the reference
#      pose, it coincides with the target rest bone;
#   4. target bones get Copy Rotation (world→world) from their helper; the root bone also gets
#      Copy Location (X/Y only with rootMotion, Z always);
#   5. per source action: NLA "Bake Action" (visual keying) on the target, push the baked action to
#      an NLA track, export `<prefix>@<clip>.fbx` with only that action.
# args: {"input": target model, "sources": [abs paths], "outputDir": abs dir, "prefix": "SK_Hero",
#        "boneMap": {"Hips": "Hips", "LeftArm": "LeftUpperArm", ...} (source names without the
#        "mixamorig:" style prefix -> target names), "aliases": {"Hips": "DEF-spine", ...}
#        (tried when a target name is missing), "rootBone": "Hips", "rootMotion": true,
#        "includeMesh": false, "clips": [], "scale": "auto" | number, "fps": 30,
#        "alignRest": true, "saveBlend": ""}
# Real-Blender behaviour is not exercised by the studio's CI (no Blender there).

from mathutils import Matrix

HELPER = "GDS_RT_"


def norm(name):
    return name.rsplit(":", 1)[-1] if ":" in name else name


def import_anim(path):
    ext = os.path.splitext(path)[1].lower()
    if ext == ".fbx":
        bpy.ops.import_scene.fbx(filepath=path, ignore_leaf_bones=True, automatic_bone_orientation=False)
    elif ext in (".glb", ".gltf"):
        bpy.ops.import_scene.gltf(filepath=path)
    else:
        raise ValueError("animation sources must be .fbx/.glb/.gltf: " + path)


def reset_pose(arm):
    for pb in arm.pose.bones:
        pb.matrix_basis = Matrix.Identity(4)
    bpy.context.view_layer.update()


def depth(pb):
    return len(pb.parent_recursive)


def assign_action(obj, act):
    if obj.animation_data is None:
        obj.animation_data_create()
    obj.animation_data.action = act
    # Blender 4.4+ slotted actions: make sure a slot is bound
    if act is not None and hasattr(obj.animation_data, "action_slot") and obj.animation_data.action_slot is None:
        slots = getattr(act, "slots", None)
        if slots is not None and len(slots) > 0:
            obj.animation_data.action_slot = slots[0]


def world_head_z(arm, bone_name):
    b = arm.data.bones[bone_name]
    return (arm.matrix_world @ b.head_local).z


def pair_bones(S, T, bone_map, aliases):
    pairs = []
    unmapped = []
    for pb in S.pose.bones:
        key = norm(pb.name)
        tn = bone_map.get(key)
        if tn is None:
            unmapped.append(pb.name)
            continue
        if tn not in T.pose.bones:
            tn = aliases.get(tn)
        if tn is None or tn not in T.pose.bones:
            unmapped.append(pb.name)
            continue
        pairs.append((pb.name, tn))
    pairs.sort(key=lambda p: depth(S.pose.bones[p[0]]))
    return pairs, unmapped


def align_reference_pose(S, T, pairs):
    """Pose the source so each mapped bone points along its target's rest direction."""
    smw = S.matrix_world
    for sn, tn in pairs:
        pb = S.pose.bones[sn]
        tb = T.data.bones[tn]
        d_t = (T.matrix_world @ tb.tail_local) - (T.matrix_world @ tb.head_local)
        h = smw @ pb.head
        d_s = (smw @ pb.tail) - h
        if d_t.length < 1e-6 or d_s.length < 1e-6:
            continue
        q = d_s.normalized().rotation_difference(d_t.normalized())
        new_w = Matrix.Translation(h) @ q.to_matrix().to_4x4() @ Matrix.Translation(-h) @ (smw @ pb.matrix)
        pb.matrix = smw.inverted() @ new_w
        bpy.context.view_layer.update()


def add_helpers(S, T, pairs):
    smw = S.matrix_world
    ref = {sn: S.pose.bones[sn].matrix.copy() for sn, _ in pairs}  # armature space, reference pose
    s_scale = max(smw.to_scale().x, 1e-6)
    select_only([S])
    bpy.ops.object.mode_set(mode="EDIT")
    for sn, tn in pairs:
        b_rest = S.data.bones[sn].matrix_local
        t_rest_w = T.matrix_world @ T.data.bones[tn].matrix_local
        h_rest = b_rest @ ref[sn].inverted() @ smw.inverted() @ t_rest_w
        loc, rot, _sc = h_rest.decompose()
        eb = S.data.edit_bones.new(HELPER + tn)
        eb.head = Vector((0.0, 0.0, 0.0))
        eb.tail = Vector((0.0, max(T.data.bones[tn].length / s_scale, 0.01), 0.0))
        eb.matrix = Matrix.Translation(loc) @ rot.to_matrix().to_4x4()
        eb.parent = S.data.edit_bones[sn]
        eb.use_connect = False
        eb.use_deform = False
    bpy.ops.object.mode_set(mode="OBJECT")


def add_constraints(S, T, pairs, root, root_motion):
    made = []
    for _sn, tn in pairs:
        pb = T.pose.bones[tn]
        c = pb.constraints.new("COPY_ROTATION")
        c.name = "GDS retarget rot"
        c.target = S
        c.subtarget = HELPER + tn
        c.target_space = "WORLD"
        c.owner_space = "WORLD"
        c.mix_mode = "REPLACE"
        made.append(c)
        if tn == root:
            l = pb.constraints.new("COPY_LOCATION")
            l.name = "GDS retarget loc"
            l.target = S
            l.subtarget = HELPER + tn
            l.target_space = "WORLD"
            l.owner_space = "WORLD"
            l.use_x = bool(root_motion)
            l.use_y = bool(root_motion)
            l.use_z = True
            made.append(l)
    return made


def select_pose_bones(arm, names):
    for pb in arm.pose.bones:
        on = pb.name in names
        if hasattr(pb, "select"):  # Blender 5.x keeps pose selection on the pose bone
            pb.select = on
        else:
            arm.data.bones[pb.name].select = on


def export_clip(path, objs, f0, f1):
    d = os.path.dirname(path)
    if d and not os.path.isdir(d):
        os.makedirs(d)
    bpy.context.scene.frame_start = f0
    bpy.context.scene.frame_end = f1
    select_only(objs)
    bpy.ops.export_scene.fbx(
        filepath=path,
        use_selection=True,
        apply_unit_scale=True,
        apply_scale_options="FBX_SCALE_UNITS",
        global_scale=1.0,
        axis_forward="-Z",
        axis_up="Y",
        bake_space_transform=False,
        object_types={"ARMATURE", "MESH"} if any(o.type == "MESH" for o in objs) else {"ARMATURE"},
        use_mesh_modifiers=True,
        add_leaf_bones=False,
        use_armature_deform_only=True,
        bake_anim=True,
        bake_anim_use_all_bones=True,
        bake_anim_use_nla_strips=False,
        bake_anim_use_all_actions=False,
        bake_anim_force_startend_keying=True,
        bake_anim_simplify_factor=0.0,
        path_mode="STRIP",
        embed_textures=False,
    )


def clip_name(src, act, n_actions):
    stem = os.path.splitext(os.path.basename(src))[0]
    if n_actions == 1:
        return safe_name(stem)
    a = act.name.split("|")[-1]
    return safe_name(stem + "_" + a)


def main(args):
    bone_map = {norm(k): v for k, v in (args.get("boneMap") or {}).items()}
    if not bone_map:
        raise ValueError("boneMap is required (use the retarget tool, which supplies the Mixamo map)")
    aliases = args.get("aliases") or {}
    root = args.get("rootBone") or "Hips"
    objs = import_any(args["input"])
    targets = [o for o in objs if o.type == "ARMATURE"]
    if len(targets) != 1:
        raise ValueError("the target must contain exactly one armature (found %d)" % len(targets))
    T = targets[0]
    if root not in T.pose.bones:
        root = aliases.get(root, root)
    if root not in T.pose.bones:
        raise ValueError("root bone `%s` is not in the target rig" % (args.get("rootBone") or "Hips"))
    T.animation_data_clear()
    reset_pose(T)
    tmeshes = [o for o in objs if o.type == "MESH"] if args.get("includeMesh") else []
    bpy.context.scene.render.fps = int(args.get("fps") or 30)
    wanted = set(args.get("clips") or [])
    clips = []
    out_dir = args["outputDir"]
    prefix = safe_name(args.get("prefix") or T.name)
    for src in args["sources"]:
        before_objs = set(bpy.data.objects)
        before_acts = set(bpy.data.actions)
        import_anim(src)
        new_objs = [o for o in bpy.data.objects if o not in before_objs]
        sources = [o for o in new_objs if o.type == "ARMATURE"]
        acts = [a for a in bpy.data.actions if a not in before_acts]
        if not sources or not acts:
            warn("%s: no armature animation found" % os.path.basename(src))
            for o in new_objs:
                bpy.data.objects.remove(o, do_unlink=True)
            continue
        S = sources[0]
        for o in new_objs:
            if o is not S:
                bpy.data.objects.remove(o, do_unlink=True)
        pairs, unmapped = pair_bones(S, T, bone_map, aliases)
        if not pairs:
            raise ValueError("%s: no source bones matched the bone map (source bones: %s)" % (os.path.basename(src), ", ".join(b.name for b in S.pose.bones[:15])))
        sroot = next((sn for sn, tn in pairs if tn == root), None)
        assign_action(S, None)
        reset_pose(S)
        scale = args.get("scale", "auto")
        if scale == "auto" and sroot is not None:
            sh = world_head_z(S, sroot) - min(world_head_z(S, b.name) for b in S.data.bones)
            th = world_head_z(T, root) - min(world_head_z(T, b.name) for b in T.data.bones)
            if sh > 1e-4 and th > 1e-4:
                S.scale = S.scale * (th / sh)
        elif isinstance(scale, (int, float)) and scale > 0:
            S.scale = S.scale * float(scale)
        bpy.context.view_layer.update()
        if args.get("alignRest", True):
            align_reference_pose(S, T, pairs)
        add_helpers(S, T, pairs)
        reset_pose(S)
        cons = add_constraints(S, T, pairs, root, args.get("rootMotion", True))
        for act in acts:
            name = clip_name(src, act, len(acts))
            if wanted and name not in wanted and act.name not in wanted:
                continue
            assign_action(S, act)
            f0 = int(math.floor(act.frame_range[0]))
            f1 = int(math.ceil(act.frame_range[1]))
            for c in cons:
                c.mute = False
            select_only([T])
            bpy.ops.object.mode_set(mode="POSE")
            select_pose_bones(T, {tn for _sn, tn in pairs})
            bpy.ops.nla.bake(frame_start=f0, frame_end=f1, step=1, only_selected=True, visual_keying=True, clear_constraints=False, clear_parents=False, use_current_action=False, clean_curves=False, bake_types={"POSE"})
            bpy.ops.object.mode_set(mode="OBJECT")
            baked = T.animation_data.action
            baked.name = name
            baked.use_fake_user = True
            for c in cons:
                c.mute = True
            out = os.path.join(out_dir, "%s@%s.fbx" % (prefix, name))
            export_clip(out, [T] + tmeshes, f0, f1)
            track = T.animation_data.nla_tracks.new()
            track.name = name
            track.strips.new(name, f0, baked)
            track.mute = True
            assign_action(T, None)
            reset_pose(T)
            clips.append({"name": name, "source": os.path.basename(src), "action": act.name, "output": out, "frames": [f0, f1], "mappedBones": len(pairs), "unmappedSourceBones": unmapped[:30]})
        for pb in T.pose.bones:
            for c in [c for c in pb.constraints if c.name.startswith("GDS retarget")]:
                pb.constraints.remove(c)
        bpy.data.objects.remove(S, do_unlink=True)
        for a in acts:
            if a.users == 0:
                bpy.data.actions.remove(a)
    if not clips:
        raise ValueError("no clips were baked (check `clips` and the source files)")
    blend = args.get("saveBlend") or ""
    if blend:
        bpy.ops.wm.save_as_mainfile(filepath=blend, copy=True)
    return {"target": T.name, "rootBone": root, "fps": bpy.context.scene.render.fps, "clips": clips, "blend": blend}


run(main)
