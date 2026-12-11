# Recipe: apply_transforms
# Freeze rotation/scale to (1,1,1), move the pivot to the bottom-center of the footprint and save
# (fbx / glb / blend chosen by the output extension). Reports bounds so the auditor's pivot/scale
# checks can be predicted.
# args: {"input", "output", "pivot": "bottom-center"|"keep", "copyTextures": true}


def main(args):
    objs = import_any(args["input"])
    if not meshes(objs):
        raise ValueError("no meshes in " + args["input"])
    before = summary(objs)
    apply_transforms(objs, args.get("pivot", "bottom-center"))
    textures = flatten_textures(args["output"]) if args.get("copyTextures", True) and args["output"].lower().endswith(".fbx") else []
    export_any(args["output"], None, anim=len(bpy.data.actions) > 0)
    after = summary(list(bpy.data.objects))
    scales = [list(o.scale) for o in bpy.data.objects if o.type == "MESH"]
    return {"output": args["output"], "before": before, "after": after, "meshScales": scales[:50], "textures": textures}


run(main)
