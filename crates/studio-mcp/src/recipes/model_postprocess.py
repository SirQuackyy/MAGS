# Recipe: model_postprocess
# Make a generated/raw model Unity-ready: bake transforms, scale to a real-world height, pivot to
# the bottom centre, decimate to a triangle budget, check UVs (missing / overlap / stretch /
# outside 0..1) and texture sizes, rename to Unity conventions (SM_<Name>, M_<Name>_NN), optional
# _LOD1.. copies, then export (fbx / glb by the output extension) with textures as sidecars.
# args: {"input", "output", "name": "SM_Lantern", "targetHeight": 1.2 | null, "triBudget": 3000 | 0,
#        "lods": [1.0, 0.5, 0.25] | [], "autoUv": true, "maxTexture": 2048, "copyTextures": true}
import bmesh


def total_tris(ms):
    return sum(tri_count(m) for m in ms)


def bake_decimate(o, ratio):
    mod = o.modifiers.new("GDS_Decimate", "DECIMATE")
    mod.ratio = ratio
    mod.use_collapse_triangulate = True
    dg = bpy.context.evaluated_depsgraph_get()
    ev = o.evaluated_get(dg)
    baked = bpy.data.meshes.new_from_object(ev)
    o.modifiers.remove(mod)
    old = o.data
    o.data = baked
    if old.users == 0:
        bpy.data.meshes.remove(old)


def tri_area_2d(a, b, c):
    return abs((b[0] - a[0]) * (c[1] - a[1]) - (c[0] - a[0]) * (b[1] - a[1])) * 0.5


def uv_report(ms, grid=192, max_faces=200000):
    """Approximate UV health over all meshes' active UV layer."""
    has_uv = all(len(o.data.uv_layers) > 0 for o in ms)
    if not ms or not has_uv:
        return {"hasUv": has_uv, "overlapPct": None, "stretchPct": None, "outOfBoundsPct": None}
    cells = {}
    area3_total = 0.0
    area2_total = 0.0
    faces = []
    oob = 0
    loops_total = 0
    seen = 0
    for o in ms:
        bm = bmesh.new()
        bm.from_mesh(o.data)
        bm.transform(o.matrix_world)
        uv = bm.loops.layers.uv.active
        if uv is None:
            bm.free()
            continue
        for f in bm.faces:
            if seen >= max_faces:
                break
            seen += 1
            pts = [l[uv].uv.copy() for l in f.loops]
            for p in pts:
                loops_total += 1
                if p.x < -1e-4 or p.x > 1.0001 or p.y < -1e-4 or p.y > 1.0001:
                    oob += 1
            a2 = 0.0
            for i in range(1, len(pts) - 1):
                a2 += tri_area_2d(pts[0], pts[i], pts[i + 1])
            a3 = f.calc_area()
            area3_total += a3
            area2_total += a2
            faces.append((a3, a2))
            # rasterise the face's UV bounding box at the face centre cells (cheap overlap proxy)
            for i in range(1, len(pts) - 1):
                tri = (pts[0], pts[i], pts[i + 1])
                cx = (tri[0].x + tri[1].x + tri[2].x) / 3.0
                cy = (tri[0].y + tri[1].y + tri[2].y) / 3.0
                key = (int(math.floor((cx % 1.0) * grid)), int(math.floor((cy % 1.0) * grid)))
                cells[key] = cells.get(key, 0) + 1
        bm.free()
    if area3_total <= 0 or area2_total <= 0:
        return {"hasUv": True, "overlapPct": None, "stretchPct": 100.0, "outOfBoundsPct": None}
    stretched = 0.0
    for a3, a2 in faces:
        if a3 <= 0:
            continue
        r = (a2 / area2_total) / (a3 / area3_total)
        if r < 0.5 or r > 2.0:
            stretched += a3
    used = len(cells)
    crowded = sum(1 for n in cells.values() if n > 1)
    return {
        "hasUv": True,
        "overlapPct": round(100.0 * crowded / used, 2) if used else 0.0,
        "stretchPct": round(100.0 * stretched / area3_total, 2),
        "outOfBoundsPct": round(100.0 * oob / loops_total, 2) if loops_total else 0.0,
        "uvCoveragePct": round(100.0 * min(area2_total, 1.0), 2),
        "faces": seen,
    }


def unwrap(o):
    select_only([o])
    bpy.ops.object.mode_set(mode="EDIT")
    bpy.ops.mesh.select_all(action="SELECT")
    bpy.ops.uv.smart_project(angle_limit=math.radians(66.0), island_margin=0.02)
    bpy.ops.object.mode_set(mode="OBJECT")


def strip_prefix(name):
    if name[:3].lower() == "sm_":
        return name[3:]
    return name


def main(args):
    name = safe_name(args.get("name") or "SM_Generated")
    if not name.startswith("SM_"):
        name = "SM_" + strip_prefix(name)
    base = strip_prefix(name)
    objs = import_any(args["input"])
    ms = meshes(objs)
    if not ms:
        raise ValueError("no meshes in " + args["input"])
    apply_transforms(objs, "keep")
    lo, hi = world_bbox(ms)
    height_before = hi.z - lo.z
    scale = 1.0
    target = args.get("targetHeight")
    if target is not None:
        target = float(target)
        if not (0.01 <= target <= 500.0):
            raise ValueError("targetHeight must be 0.01..500 m")
        if height_before <= 1e-6:
            raise ValueError("the model has no height to scale")
        scale = target / height_before
        for r in [o for o in objs if o.parent is None]:
            r.scale = r.scale * scale
        bpy.context.view_layer.update()
    apply_transforms(objs, args.get("pivot", "bottom-center"))
    tris_before = total_tris(ms)
    budget = int(args.get("triBudget") or 0)
    ratio = 1.0
    if budget > 0 and tris_before > budget:
        ratio = max(0.01, float(budget) / float(tris_before))
        for o in ms:
            bake_decimate(o, ratio)
        # one corrective pass: collapse decimation overshoots on some topologies
        after = total_tris(ms)
        if after > budget * 1.1:
            fix = max(0.01, float(budget) / float(after))
            for o in ms:
                bake_decimate(o, fix)
            ratio = ratio * fix
    tris_after = total_tris(ms)
    unwrapped = []
    if args.get("autoUv", True):
        for o in ms:
            if len(o.data.uv_layers) == 0:
                o.data.uv_layers.new(name="UVMap")
                unwrap(o)
                unwrapped.append(o.name)
    uv = uv_report(ms)
    if uv.get("overlapPct") is not None and uv["overlapPct"] > 25.0:
        warn("UVs overlap in about %.0f%% of used UV cells (mirrored/stacked islands bake badly into lightmaps)" % uv["overlapPct"])
    if uv.get("stretchPct") is not None and uv["stretchPct"] > 20.0:
        warn("about %.0f%% of the surface has strongly stretched UVs" % uv["stretchPct"])
    max_tex = int(args.get("maxTexture") or 0)
    textures = []
    for img in bpy.data.images:
        if img.source != "FILE":
            continue
        w, h = int(img.size[0]), int(img.size[1])
        textures.append({"name": img.name, "width": w, "height": h})
        if max_tex and max(w, h) > max_tex:
            warn("texture %s is %dx%d, over the %d px budget (downscale on import or in the audit fix)" % (img.name, w, h, max_tex))
    # Unity naming
    for i, o in enumerate(ms):
        n = name if len(ms) == 1 else "%s_%02d" % (name, i + 1)
        o.name = n
        o.data.name = n
    mats = []
    k = 0
    for o in ms:
        for s in o.material_slots:
            if s.material is not None and s.material.name not in mats:
                k += 1
                s.material.name = "M_%s_%02d" % (base, k)
                mats.append(s.material.name)
    lods = []
    ratios = [float(r) for r in (args.get("lods") or [])]
    if ratios:
        if len(ratios) > 6 or any(r <= 0.0 or r > 1.0 for r in ratios):
            raise ValueError("lods must be 1-6 ratios in (0, 1]")
        coll = bpy.context.scene.collection
        for o in list(ms):
            src = o.name
            variants = []
            for i, r in enumerate(ratios):
                if i == 0:
                    o.name = src + "_LOD0"
                    variants.append((o, r))
                else:
                    c = o.copy()
                    c.data = o.data.copy()
                    c.name = src + "_LOD" + str(i)
                    (o.users_collection[0] if o.users_collection else coll).objects.link(c)
                    variants.append((c, r))
            for t, r in variants:
                if r < 0.999:
                    bake_decimate(t, r)
                lods.append({"name": t.name, "ratio": r, "triangles": tri_count(t)})
    lo2, hi2 = world_bbox(meshes(list(bpy.data.objects)))
    written = flatten_textures(args["output"]) if args.get("copyTextures", True) else []
    export_any(args["output"], None, anim=False)
    return {
        "output": args["output"],
        "name": name,
        "heightBefore": round(height_before, 4),
        "height": round(hi2.z - lo2.z, 4),
        "scale": round(scale, 6),
        "trianglesBefore": tris_before,
        "triangles": tris_after,
        "decimateRatio": round(ratio, 4),
        "triBudget": budget,
        "uv": uv,
        "unwrapped": unwrapped,
        "textures": textures,
        "textureFiles": written,
        "materials": mats,
        "lods": lods,
        "boundsMin": [round(lo2.x, 4), round(lo2.y, 4), round(lo2.z, 4)],
        "boundsMax": [round(hi2.x, 4), round(hi2.y, 4), round(hi2.z, 4)],
    }


run(main)
