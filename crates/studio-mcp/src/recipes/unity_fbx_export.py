# Recipe: unity_fbx_export / glb_to_fbx
# Import any model, apply rotation/scale (+ bottom-center pivot), copy textures next to the output as
# `<stem>_*.png|jpg` sidecars and export a Unity-ready FBX: -Z forward, Y up, FBX Units Scale,
# scale 1.0, no leaf bones, textures referenced by file name (not embedded).
# args: {"input", "output", "pivot": "bottom-center"|"keep", "copyTextures": true, "bakeAnimation": auto,
#        "requireGltf": false}


def main(args):
    src = args["input"]
    out = args["output"]
    if args.get("requireGltf") and os.path.splitext(src)[1].lower() not in (".glb", ".gltf"):
        raise ValueError("glb_to_fbx needs a .glb/.gltf input")
    objs = import_any(src)
    if not meshes(objs):
        raise ValueError("no meshes in " + src)
    apply_transforms(objs, args.get("pivot", "bottom-center"))
    textures = flatten_textures(out) if args.get("copyTextures", True) else []
    anim = args.get("bakeAnimation")
    if anim is None:
        anim = len(bpy.data.actions) > 0
    export_any(out, None, anim=bool(anim))
    info = summary(list(bpy.data.objects))
    info.update({"output": out, "textures": textures, "bakedAnimation": bool(anim)})
    return info


run(main)
