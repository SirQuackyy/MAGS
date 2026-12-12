import random

import bmesh
from mathutils import Vector
from mathutils.bvhtree import BVHTree

# fracture: split a mesh into chunks for a destructible prop.
# args: input, output (.fbx), sidecar (.json with per-chunk volume/centre/triangles), chunks,
#       seed, method auto|cell_fracture|bisect, margin, interiorMaterial, centerBias.
# * cell_fracture — the "Cell Fracture" add-on (bundled up to Blender 4.1 as
#   object_fracture_cell; an extension since 4.2). Used when available (method auto) or asked for.
# * bisect — Voronoi cells without any add-on: every seed point keeps the part of the mesh on
#   its side of the bisector plane with every other seed (bmesh.ops.bisect_plane), the cut is
#   filled and tagged with the interior material.


def joined_world_mesh(objs):
    """One bmesh with every mesh object's evaluated geometry in world space."""
    bm = bmesh.new()
    dg = bpy.context.evaluated_depsgraph_get()
    mats = []
    for o in meshes(objs):
        ev = o.evaluated_get(dg)
        me = ev.to_mesh()
        offset = len(mats)
        for slot in o.material_slots:
            mats.append(slot.material)
        tmp = bmesh.new()
        tmp.from_mesh(me)
        tmp.transform(o.matrix_world)
        for f in tmp.faces:
            f.material_index = f.material_index + offset
        me_tmp = bpy.data.meshes.new("gds_tmp")
        tmp.to_mesh(me_tmp)
        tmp.free()
        bm.from_mesh(me_tmp)
        bpy.data.meshes.remove(me_tmp)
        ev.to_mesh_clear()
    return bm, mats


def inside(bvh, p):
    """Ray parity test along +X (odd number of hits = inside)."""
    hits = 0
    origin = Vector(p)
    direction = Vector((1.0, 0.0, 0.0))
    for _ in range(64):
        loc, normal, index, dist = bvh.ray_cast(origin, direction)
        if loc is None:
            break
        hits += 1
        origin = loc + direction * 1e-4
    return hits % 2 == 1


def seed_points(bm, count, seed, bias):
    rnd = random.Random(seed)
    lo = Vector((min(v.co.x for v in bm.verts), min(v.co.y for v in bm.verts), min(v.co.z for v in bm.verts)))
    hi = Vector((max(v.co.x for v in bm.verts), max(v.co.y for v in bm.verts), max(v.co.z for v in bm.verts)))
    center = (lo + hi) * 0.5
    bvh = BVHTree.FromBMesh(bm)
    pts = []
    tries = 0
    while len(pts) < count and tries < count * 200:
        tries += 1
        p = Vector((rnd.uniform(lo.x, hi.x), rnd.uniform(lo.y, hi.y), rnd.uniform(lo.z, hi.z)))
        if bias > 0:
            p = p.lerp(center, bias * rnd.random())
        if inside(bvh, p):
            pts.append(p)
    if len(pts) < 2:
        # open or very thin meshes: fall back to bounds samples
        warn("the mesh is not closed (or very thin): seed points were taken from its bounds")
        pts = [Vector((rnd.uniform(lo.x, hi.x), rnd.uniform(lo.y, hi.y), rnd.uniform(lo.z, hi.z))) for _ in range(count)]
    return pts, lo, hi


def fill_cut(bm, cut, interior_index):
    edges = [e for e in cut if isinstance(e, bmesh.types.BMEdge) and e.is_valid]
    if not edges:
        return
    faces = []
    try:
        faces = bmesh.ops.edgeloop_fill(bm, edges=edges).get("faces", [])
    except Exception:  # noqa: BLE001 - several loops / non-manifold cut
        faces = []
    if not faces:
        boundary = [e for e in edges if e.is_valid and e.is_boundary]
        if boundary:
            faces = bmesh.ops.holes_fill(bm, edges=boundary, sides=0).get("faces", [])
    for f in faces:
        f.material_index = interior_index


def bisect_cells(src, points, margin, interior_index):
    cells = []
    for i, p in enumerate(points):
        bm = src.copy()
        for j, q in enumerate(points):
            if i == j or not bm.verts:
                continue
            n = (q - p)
            if n.length < 1e-6:
                continue
            n.normalize()
            co = (p + q) * 0.5 - n * (margin * 0.5)
            geom = list(bm.verts) + list(bm.edges) + list(bm.faces)
            res = bmesh.ops.bisect_plane(bm, geom=geom, plane_co=co, plane_no=n, clear_outer=True, clear_inner=False, dist=1e-5)
            fill_cut(bm, res.get("geom_cut", []), interior_index)
        if len(bm.faces) >= 4:
            cells.append(bm)
        else:
            bm.free()
    return cells


def try_cell_fracture(obj, count, seed, margin):
    """Run the Cell Fracture add-on if it can be enabled; returns the new objects or None."""
    import addon_utils

    enabled = False
    for module in ("object_fracture_cell", "bl_ext.blender_org.cell_fracture"):
        try:
            addon_utils.enable(module, default_set=False)
            enabled = hasattr(bpy.ops.object, "add_fracture_cell_objects")
        except Exception:  # noqa: BLE001
            enabled = False
        if enabled:
            break
    if not enabled:
        return None
    random.seed(seed)
    before = set(bpy.data.objects)
    select_only([obj])
    try:
        bpy.ops.object.add_fracture_cell_objects(source={"VERT_OWN", "PARTICLE_OWN"}, source_limit=count, source_noise=0.5, margin=margin, use_recenter=True, use_remove_original=False, use_sharp_edges=True)
    except Exception as e:  # noqa: BLE001
        warn("Cell Fracture failed (%s); using bisect cells" % e)
        return None
    made = [o for o in bpy.data.objects if o not in before and o.type == "MESH"]
    return made or None


def main(args):
    src_path = args["input"]
    out = args["output"]
    count = max(2, min(128, int(args.get("chunks", 16))))
    seed = int(args.get("seed", 1))
    method = args.get("method", "auto")
    margin = float(args.get("margin", 0.001))
    bias = float(args.get("centerBias", 0.0))
    interior_name = args.get("interiorMaterial", "Interior") or "Interior"
    objs = import_any(src_path)
    ms = meshes(objs)
    if not ms:
        raise ValueError("no meshes in " + src_path)
    stem = safe_name(os.path.splitext(os.path.basename(out))[0])
    used = "bisect"
    chunk_objs = []
    if method in ("auto", "cell_fracture") and len(ms) == 1:
        made = try_cell_fracture(ms[0], count, seed, margin)
        if made:
            used = "cell_fracture"
            chunk_objs = made
            for o in ms:
                bpy.data.objects.remove(o, do_unlink=True)
        elif method == "cell_fracture":
            warn("the Cell Fracture add-on is not available in this Blender (it is an extension since 4.2); used bisect cells")
    elif method == "cell_fracture":
        warn("Cell Fracture needs a single mesh object; used bisect cells")
    if not chunk_objs:
        bm, mats = joined_world_mesh(ms)
        interior = bpy.data.materials.get(interior_name) or bpy.data.materials.new(interior_name)
        mats = [m for m in mats] + [interior]
        interior_index = len(mats) - 1
        points, lo, hi = seed_points(bm, count, seed, bias)
        cells = bisect_cells(bm, points, margin, interior_index)
        bm.free()
        for o in list(bpy.data.objects):
            bpy.data.objects.remove(o, do_unlink=True)
        for i, cell in enumerate(cells):
            me = bpy.data.meshes.new("%s_Chunk_%03d" % (stem, i))
            cell.to_mesh(me)
            cell.free()
            for m in mats:
                me.materials.append(m)
            ob = bpy.data.objects.new("Chunk_%03d" % i, me)
            bpy.context.scene.collection.objects.link(ob)
            chunk_objs.append(ob)
    # origin at each chunk's centre so Unity gets sensible pivots; collect the sidecar data
    info = []
    for i, ob in enumerate(sorted(chunk_objs, key=lambda o: o.name)):
        ob.name = "Chunk_%03d" % i
        me = ob.data
        lo, hi = world_bbox([ob])
        center = (lo + hi) * 0.5
        local = ob.matrix_world.inverted() @ center
        for v in me.vertices:
            v.co -= local
        ob.location = center
        bm = bmesh.new()
        bm.from_mesh(me)
        bm.transform(ob.matrix_world.to_3x3().to_4x4())
        vol = abs(bm.calc_volume(signed=False))
        tris = sum(max(len(f.verts) - 2, 0) for f in bm.faces)
        bm.free()
        if vol <= 1e-9:
            size = hi - lo
            vol = max(size.x * size.y * size.z * 0.6, 0.0)
            warn("%s is not closed; its volume was estimated from its bounds" % ob.name)
        info.append({"name": ob.name, "volume": round(vol, 9), "center": [round(center.x, 4), round(center.z, 4), round(center.y, 4)], "triangles": tris})
    if len(info) < 2:
        raise ValueError("fracturing produced %d chunk(s) — try more chunks or a closed mesh" % len(info))
    export_any(out, chunk_objs)
    sidecar = args.get("sidecar")
    if sidecar:
        with open(sidecar, "w", encoding="utf-8") as f:
            json.dump({"source": os.path.basename(src_path), "method": used, "chunks": info}, f, indent=2)
    return {"output": out, "sidecar": sidecar, "method": used, "chunks": info, "chunkCount": len(info)}


run(main)
