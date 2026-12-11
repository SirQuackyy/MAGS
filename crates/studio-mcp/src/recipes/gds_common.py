# gamedev-studio Blender batch prelude (prepended to every recipe).
# Runs inside `blender -b --factory-startup --disable-autoexec --python-exit-code 1 --python <script> -- <args.json>`.
# Keep this file valid for Python 3.7+ syntax (the studio's tests py_compile it on the host).
import json
import math
import os
import shutil
import sys
import traceback

import bpy
from mathutils import Vector

GDS_WARNINGS = []


def gds_args():
    argv = sys.argv
    raw = argv[argv.index("--") + 1:] if "--" in argv else []
    if not raw:
        return {}
    arg = raw[0]
    if arg.endswith(".json") and os.path.isfile(arg):
        with open(arg, "r", encoding="utf-8") as f:
            return json.load(f)
    return json.loads(arg)


def gds_result(ok, **kw):
    kw["ok"] = ok
    kw["warnings"] = GDS_WARNINGS
    sys.stdout.write("GDS_RESULT " + json.dumps(kw) + "\n")
    sys.stdout.flush()


def warn(msg):
    GDS_WARNINGS.append(msg)


def safe_name(s):
    out = "".join(c if (c.isalnum() or c in "._-") else "_" for c in s)
    return out.strip("._") or "asset"


def clear_scene():
    bpy.ops.wm.read_factory_settings(use_empty=True)


def import_any(path):
    """Import a model file into an empty scene; returns the imported objects."""
    ext = os.path.splitext(path)[1].lower()
    if ext == ".blend":
        # --disable-autoexec keeps any embedded scripts from running
        bpy.ops.wm.open_mainfile(filepath=path, load_ui=False)
        return list(bpy.data.objects)
    clear_scene()
    if ext == ".fbx":
        bpy.ops.import_scene.fbx(filepath=path)
    elif ext in (".glb", ".gltf"):
        bpy.ops.import_scene.gltf(filepath=path)
    elif ext == ".obj":
        if hasattr(bpy.ops.wm, "obj_import"):
            bpy.ops.wm.obj_import(filepath=path)
        else:
            bpy.ops.import_scene.obj(filepath=path)
    elif ext == ".dae" and hasattr(bpy.ops.wm, "collada_import"):
        bpy.ops.wm.collada_import(filepath=path)
    else:
        raise ValueError("unsupported input format: " + ext)
    return list(bpy.data.objects)


def ensure_object_mode():
    if bpy.context.object is not None and bpy.context.object.mode != "OBJECT":
        bpy.ops.object.mode_set(mode="OBJECT")


def select_only(objs):
    ensure_object_mode()
    for o in bpy.context.view_layer.objects:
        o.select_set(False)
    for o in objs:
        o.select_set(True)
    if objs:
        bpy.context.view_layer.objects.active = objs[0]


def meshes(objs):
    return [o for o in objs if o.type == "MESH"]


def world_bbox(objs):
    lo = Vector((1e30, 1e30, 1e30))
    hi = Vector((-1e30, -1e30, -1e30))
    found = False
    for o in objs:
        for c in o.bound_box:
            w = o.matrix_world @ Vector(c)
            lo = Vector((min(lo.x, w.x), min(lo.y, w.y), min(lo.z, w.z)))
            hi = Vector((max(hi.x, w.x), max(hi.y, w.y), max(hi.z, w.z)))
            found = True
    if not found:
        return Vector((0, 0, 0)), Vector((0, 0, 0))
    return lo, hi


def tri_count(obj):
    dg = bpy.context.evaluated_depsgraph_get()
    ev = obj.evaluated_get(dg)
    me = ev.to_mesh()
    n = sum(max(len(p.vertices) - 2, 0) for p in me.polygons)
    ev.to_mesh_clear()
    return n


def is_animated(o):
    return o.animation_data is not None and o.animation_data.action is not None


def apply_transforms(objs, pivot="bottom-center"):
    """Bake rotation/scale (and the pivot move) into the mesh data. Animated objects are left alone."""
    ensure_object_mode()
    animated = [o for o in objs if is_animated(o)]
    if animated:
        warn("animated objects kept their transforms (applying would break the animation): " + ", ".join(o.name for o in animated))
    static = [o for o in objs if o not in animated and o.type in ("MESH", "EMPTY", "ARMATURE")]
    if not static:
        return
    select_only(static)
    try:
        bpy.ops.object.make_single_user(object=True, obdata=True, material=False, animation=False)
    except Exception as e:  # noqa: BLE001 - linked libraries etc.
        warn("make_single_user failed: %s" % e)
    bpy.ops.object.transform_apply(location=False, rotation=True, scale=True)
    if pivot == "bottom-center" and not animated:
        ms = meshes(objs)
        if ms:
            lo, hi = world_bbox(ms)
            offset = Vector(((lo.x + hi.x) / 2.0, (lo.y + hi.y) / 2.0, lo.z))
            for r in [o for o in objs if o.parent is None]:
                r.location = r.location - offset
            bpy.context.view_layer.update()
            select_only(static)
            bpy.ops.object.transform_apply(location=True, rotation=False, scale=False)


def sniff_ext(data):
    if data[:8] == b"\x89PNG\r\n\x1a\n":
        return ".png"
    if data[:3] == b"\xff\xd8\xff":
        return ".jpg"
    return ".png"


def flatten_textures(out_path):
    """Copy every image next to the output as `<stem>_<name>.<ext>` (so the review queue moves them
    with the model as sidecars) and point the images there; FBX is then exported with path_mode STRIP."""
    out_dir = os.path.dirname(os.path.abspath(out_path))
    stem = os.path.splitext(os.path.basename(out_path))[0]
    written = []
    seen = set()
    for img in bpy.data.images:
        if img.source != "FILE":
            continue
        data = None
        src = None
        if img.packed_file is not None:
            data = bytes(img.packed_file.data)
            base = os.path.basename(img.filepath_raw or "") or img.name
        else:
            src = bpy.path.abspath(img.filepath)
            if not os.path.isfile(src):
                warn("missing texture file: " + img.filepath)
                continue
            base = os.path.basename(src)
        root, ext = os.path.splitext(base)
        if not ext:
            ext = sniff_ext(data or b"")
        prefix = stem + "_"
        name = safe_name(root if root.startswith(prefix) else prefix + root) + ext.lower()
        if name in seen:
            continue
        seen.add(name)
        dest = os.path.join(out_dir, name)
        if data is not None:
            with open(dest, "wb") as f:
                f.write(data)
        elif os.path.abspath(src) != os.path.abspath(dest):
            shutil.copyfile(src, dest)
        img.filepath = dest
        written.append(dest)
    return written


def export_any(path, objs=None, anim=False):
    ext = os.path.splitext(path)[1].lower()
    d = os.path.dirname(os.path.abspath(path))
    if not os.path.isdir(d):
        os.makedirs(d)
    if objs:
        select_only(objs)
    if ext == ".fbx":
        has_rig = any(o.type == "ARMATURE" for o in (objs or bpy.data.objects))
        bpy.ops.export_scene.fbx(
            filepath=path,
            use_selection=bool(objs),
            apply_unit_scale=True,
            apply_scale_options="FBX_SCALE_UNITS",
            global_scale=1.0,
            axis_forward="-Z",
            axis_up="Y",
            # "Apply Transform" is unreliable with armatures; static meshes get it
            bake_space_transform=not has_rig,
            object_types={"MESH", "ARMATURE", "EMPTY"},
            use_mesh_modifiers=True,
            mesh_smooth_type="FACE",
            add_leaf_bones=False,
            use_armature_deform_only=True,
            bake_anim=anim,
            path_mode="STRIP",
            embed_textures=False,
        )
    elif ext in (".glb", ".gltf"):
        bpy.ops.export_scene.gltf(filepath=path, export_format="GLB" if ext == ".glb" else "GLTF_SEPARATE", use_selection=bool(objs))
    elif ext == ".blend":
        bpy.ops.wm.save_as_mainfile(filepath=path, copy=True)
    else:
        raise ValueError("unsupported output format: " + ext)
    return path


def summary(objs):
    ms = meshes(objs)
    lo, hi = world_bbox(ms)
    return {
        "objects": [o.name for o in objs][:200],
        "meshes": len(ms),
        "armatures": len([o for o in objs if o.type == "ARMATURE"]),
        "triangles": sum(tri_count(m) for m in ms),
        "materials": sorted({s.material.name for m in ms for s in m.material_slots if s.material is not None}),
        "boundsMin": [round(lo.x, 4), round(lo.y, 4), round(lo.z, 4)],
        "boundsMax": [round(hi.x, 4), round(hi.y, 4), round(hi.z, 4)],
        "actions": [a.name for a in bpy.data.actions][:100],
    }


def run(main):
    try:
        args = gds_args()
        out = main(args) or {}
        gds_result(True, **out)
    except Exception as e:  # noqa: BLE001
        gds_result(False, error=str(e), trace=traceback.format_exc()[-3000:])
        sys.exit(1)
