"""Import an FBX file from the editor into Blender and compare Blender's mesh with the game's.

    blender -b --factory-startup --python tools/soa-editor/tests/blender_fbx.py -- FILE.fbx FILE.reference.json

FILE.reference.json comes from `soa-editor --fbx ... --reference F,F,...`: the game walk's position of
every control point in the bind pose and at those frames of the file's first motion. The script prints
what Blender imported (objects, bones, vertices, materials, embedded images, actions), then the largest
distance between Blender's skinned mesh and the reference, in the bind pose and at each frame. It exits
with status 1 when a distance is over 1e-3 of the model's radius.
"""
import json
import sys

import bpy

argv = sys.argv[sys.argv.index("--") + 1:]
fbx_path, ref_path = argv[0], argv[1]
with open(ref_path, encoding="utf-8") as f:
    ref = json.load(f)

bpy.ops.wm.read_factory_settings(use_empty=True)
bpy.ops.import_scene.fbx(filepath=fbx_path)

arm = next(o for o in bpy.data.objects if o.type == "ARMATURE")
mesh = next(o for o in bpy.data.objects if o.type == "MESH")
print("objects:", len(bpy.data.objects), "armature:", arm.name, "mesh:", mesh.name)
print("bones:", len(arm.data.bones))
print("vertices:", len(mesh.data.vertices), "polygons:", len(mesh.data.polygons))
print("materials:", len(mesh.data.materials))
images = [i for i in bpy.data.images if i.source == "FILE"]
print("images:", len(images), "packed:", sum(1 for i in images if i.packed_file is not None),
      "sizes:", sorted({tuple(i.size) for i in images}))
print("image names:", sorted(i.name for i in images))
print("actions:", len(bpy.data.actions))
dims = mesh.dimensions
print("mesh dimensions in Blender (m):", tuple(round(d, 4) for d in dims))

radius = ref["radius"]
worst_all = 0.0


def compare(label, points, want):
    global worst_all
    if len(points) != len(want):
        print(f"{label}: {len(points)} vertices, reference has {len(want)}")
        worst_all = float("inf")
        return
    worst = max(sum((p[a] - w[a]) ** 2 for a in range(3)) ** 0.5 for p, w in zip(points, want))
    worst_all = max(worst_all, worst)
    print(f"{label}: largest distance {worst:.3e} ({worst / radius:.2e} of the radius)")


compare("bind pose (mesh data)", [v.co for v in mesh.data.vertices], ref["bind"])

# Blender names an action after the object, the stack and the layer: "obj|motion_01|BaseLayer"
action = next((a for a in bpy.data.actions if ref["stack"] in a.name.split("|")), None)
if action is None:
    print("no action for", ref["stack"], [a.name for a in bpy.data.actions][:10])
    sys.exit(1)
arm.animation_data_create()
arm.animation_data.action = action
if hasattr(arm.animation_data, "action_slot") and arm.animation_data.action_slot is None and len(action.slots):
    arm.animation_data.action_slot = action.slots[0]

# keyframe times: the stack starts at FBX time 0; find where Blender put it and its frame spacing
xs = []
if hasattr(action, "fcurves") and len(action.fcurves):
    curves = action.fcurves
else:  # layered actions (Blender 4.4 and later)
    curves = [fc for layer in action.layers for strip in layer.strips for bag in strip.channelbags for fc in bag.fcurves]
for fc in curves:
    xs.extend(k.co.x for k in fc.keyframe_points)
first, last = min(xs), max(xs)
n = ref["frames_in_stack"]
step = (last - first) / (n - 1) if n > 1 and last > first else 1.0
scene = bpy.context.scene
print(f"action {action.name}: keys from frame {first} to {last}; scene fps {scene.render.fps / scene.render.fps_base}")

for frame, want in ref["frames"].items():
    t = first + int(frame) * step
    scene.frame_set(int(t), subframe=t - int(t))
    dg = bpy.context.evaluated_depsgraph_get()
    ev = mesh.evaluated_get(dg)
    me = ev.to_mesh()
    compare(f"frame {frame} (Blender frame {t:g})", [v.co.copy() for v in me.vertices], want)
    ev.to_mesh_clear()

print("result:", "ok" if worst_all <= 1e-3 * radius else "too far")
sys.exit(0 if worst_all <= 1e-3 * radius else 1)
