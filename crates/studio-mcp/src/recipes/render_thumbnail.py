# Recipe: render_thumbnail
# Auto-framed 3/4 view PNG with a transparent background, rendered with Cycles on the CPU
# (works headless without a GPU / OpenGL context).
# args: {"input", "output", "size": 512, "samples": 16, "yawDeg": 35, "pitchDeg": 25}


def main(args):
    size = int(args.get("size", 512))
    size = max(64, min(size, 2048))
    objs = import_any(args["input"])
    ms = meshes(objs)
    if not ms:
        raise ValueError("no meshes in " + args["input"])
    scene = bpy.context.scene
    lo, hi = world_bbox(ms)
    center = (lo + hi) / 2.0
    radius = max((hi - lo).length / 2.0, 1e-3)

    cam_data = bpy.data.cameras.new("GDS_Camera")
    cam_data.lens = 50.0
    cam = bpy.data.objects.new("GDS_Camera", cam_data)
    scene.collection.objects.link(cam)
    scene.camera = cam
    fov = cam_data.angle
    dist = radius / math.sin(fov / 2.0) * 1.08
    yaw = math.radians(float(args.get("yawDeg", 35.0)))
    pitch = math.radians(float(args.get("pitchDeg", 25.0)))
    direction = Vector((math.cos(pitch) * math.sin(yaw), -math.cos(pitch) * math.cos(yaw), math.sin(pitch)))
    cam.location = center + direction * dist
    cam.rotation_euler = (center - cam.location).to_track_quat("-Z", "Y").to_euler()
    cam_data.clip_start = max(dist - radius * 2.0, 0.001)
    cam_data.clip_end = dist + radius * 4.0

    sun_data = bpy.data.lights.new("GDS_Sun", type="SUN")
    sun_data.energy = 3.0
    sun = bpy.data.objects.new("GDS_Sun", sun_data)
    sun.rotation_euler = (math.radians(50), math.radians(10), math.radians(30))
    scene.collection.objects.link(sun)
    if scene.world is None:
        scene.world = bpy.data.worlds.new("GDS_World")
    scene.world.use_nodes = True
    bg = scene.world.node_tree.nodes.get("Background")
    if bg is not None:
        bg.inputs[0].default_value = (0.8, 0.8, 0.85, 1.0)
        bg.inputs[1].default_value = 0.6

    scene.render.engine = "CYCLES"
    scene.cycles.device = "CPU"
    scene.cycles.samples = int(args.get("samples", 16))
    if hasattr(scene.cycles, "use_denoising"):
        scene.cycles.use_denoising = False
    scene.render.film_transparent = True
    scene.render.resolution_x = size
    scene.render.resolution_y = size
    scene.render.resolution_percentage = 100
    scene.render.image_settings.file_format = "PNG"
    scene.render.image_settings.color_mode = "RGBA"
    out = os.path.abspath(args["output"])
    d = os.path.dirname(out)
    if not os.path.isdir(d):
        os.makedirs(d)
    scene.render.filepath = out
    bpy.ops.render.render(write_still=True)
    if not os.path.isfile(out):
        raise RuntimeError("render produced no file")
    return {"output": out, "size": size, "triangles": sum(tri_count(m) for m in ms)}


run(main)
