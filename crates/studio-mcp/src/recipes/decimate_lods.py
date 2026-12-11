# Recipe: decimate_lods
# For every mesh create `<name>_LOD0.._LODn` copies decimated by `ratios` (Unity builds an LODGroup
# automatically from that naming on import) and export them together.
# args: {"input", "output", "ratios": [1.0, 0.5, 0.25], "pivot": "bottom-center"|"keep", "copyTextures": true}


def strip_lod(name):
    low = name.lower()
    i = low.rfind("_lod")
    if i > 0 and low[i + 4:].isdigit():
        return name[:i]
    return name


def main(args):
    ratios = [float(r) for r in args.get("ratios", [1.0, 0.5, 0.25])]
    if not ratios or len(ratios) > 6 or any(r <= 0.0 or r > 1.0 for r in ratios):
        raise ValueError("ratios must be 1-6 values in (0, 1]")
    objs = import_any(args["input"])
    ms = meshes(objs)
    if not ms:
        raise ValueError("no meshes in " + args["input"])
    apply_transforms(objs, args.get("pivot", "bottom-center"))
    coll = bpy.context.scene.collection
    lods = {}
    dg = None
    for o in ms:
        base = strip_lod(o.name)
        lods[base] = []
        variants = []
        for i, r in enumerate(ratios):
            if i == 0:
                target = o
                target.name = base + "_LOD0"
            else:
                target = o.copy()
                target.data = o.data.copy()
                target.name = base + "_LOD" + str(i)
                (o.users_collection[0] if o.users_collection else coll).objects.link(target)
            variants.append((target, r))
        for target, r in variants:
            if r < 0.999:
                mod = target.modifiers.new("GDS_Decimate", "DECIMATE")
                mod.ratio = r
                mod.use_collapse_triangulate = True
                dg = bpy.context.evaluated_depsgraph_get()
                ev = target.evaluated_get(dg)
                baked = bpy.data.meshes.new_from_object(ev)
                target.modifiers.remove(mod)
                target.data = baked
            lods[base].append({"name": target.name, "ratio": r, "triangles": tri_count(target)})
    textures = flatten_textures(args["output"]) if args.get("copyTextures", True) else []
    export_any(args["output"], None, anim=len(bpy.data.actions) > 0)
    return {"output": args["output"], "lods": lods, "textures": textures, "objects": [o.name for o in bpy.data.objects][:200]}


run(main)
