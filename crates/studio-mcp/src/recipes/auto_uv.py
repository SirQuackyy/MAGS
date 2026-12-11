# Recipe: auto_uv
# Smart-project UV0 on every mesh (optionally only meshes without UVs) and optionally add a
# lightmap UV1 channel, then export (fbx / glb / blend chosen by the output extension).
# args: {"input", "output", "angleLimitDeg": 66, "islandMargin": 0.02, "onlyMissing": false,
#        "lightmapUv": false, "copyTextures": true}


def unwrap(o, angle, margin):
    select_only([o])
    bpy.ops.object.mode_set(mode="EDIT")
    bpy.ops.mesh.select_all(action="SELECT")
    bpy.ops.uv.smart_project(angle_limit=math.radians(angle), island_margin=margin)
    bpy.ops.object.mode_set(mode="OBJECT")


def main(args):
    angle = float(args.get("angleLimitDeg", 66.0))
    margin = float(args.get("islandMargin", 0.02))
    objs = import_any(args["input"])
    ms = meshes(objs)
    if not ms:
        raise ValueError("no meshes in " + args["input"])
    done = []
    for o in ms:
        if args.get("onlyMissing") and len(o.data.uv_layers) > 0:
            continue
        if len(o.data.uv_layers) == 0:
            o.data.uv_layers.new(name="UVMap")
        o.data.uv_layers.active_index = 0
        unwrap(o, angle, margin)
        if args.get("lightmapUv"):
            if len(o.data.uv_layers) < 2:
                o.data.uv_layers.new(name="UVMap_Lightmap")
            o.data.uv_layers.active_index = 1
            select_only([o])
            bpy.ops.object.mode_set(mode="EDIT")
            bpy.ops.mesh.select_all(action="SELECT")
            try:
                bpy.ops.uv.lightmap_pack(PREF_CONTEXT="ALL_FACES", PREF_MARGIN_DIV=0.2)
            except Exception as e:  # noqa: BLE001 - older/newer operator signatures
                warn("lightmap_pack failed (%s); used smart_project for UV1" % e)
                bpy.ops.uv.smart_project(angle_limit=math.radians(angle), island_margin=margin * 2)
            bpy.ops.object.mode_set(mode="OBJECT")
            o.data.uv_layers.active_index = 0
        done.append({"name": o.name, "uvLayers": [l.name for l in o.data.uv_layers]})
    textures = flatten_textures(args["output"]) if args.get("copyTextures", True) and args["output"].lower().endswith(".fbx") else []
    export_any(args["output"], None, anim=len(bpy.data.actions) > 0)
    return {"output": args["output"], "unwrapped": done, "textures": textures}


run(main)
