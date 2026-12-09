# Builds blind council sheets from a hair-look run (run with Blender's Python
# for PNG I/O and numpy):
#
#   blender -b --factory-startup --python bench-hair-look/sheets.py -- \
#       <run_dir> <sheet_dir> <key_file> [--seed-file F]
#
# For every groom folder with mf_v*.png and bl_v*.png: one sheet
# <sheet_dir>/<groom>.png, left column "A", right column "B", one row per
# view. Which tool is A is drawn at random per groom (os.urandom) and written
# only to <key_file>, which must live outside the sheet folder (judges never
# see it).
import bpy, glob, json, os, sys
import numpy as np

argv = sys.argv[sys.argv.index("--") + 1:]
run_dir, sheet_dir, key_file = argv[0], argv[1], argv[2]
assert os.path.abspath(os.path.dirname(key_file)) != os.path.abspath(sheet_dir), "key must not sit with the sheets"
os.makedirs(sheet_dir, exist_ok=True)

def load(p):
    im = bpy.data.images.load(p)
    im.colorspace_settings.name = "Non-Color"
    w, h = im.size
    a = np.array(im.pixels[:], dtype=np.float32).reshape(h, w, 4)[:, :, :3]
    bpy.data.images.remove(im)
    return a  # bottom-up rows

key = {}
gap = 8
for gdir in sorted(glob.glob(os.path.join(run_dir, "*"))):
    g = os.path.basename(gdir)
    mf = sorted(glob.glob(os.path.join(gdir, "mf_v*.png")))
    bl = sorted(glob.glob(os.path.join(gdir, "bl_v*.png")))
    if not mf or len(mf) != len(bl):
        continue
    a_is_mf = os.urandom(1)[0] & 1 == 1
    key[g] = {"A": "meshforge" if a_is_mf else "blender", "B": "blender" if a_is_mf else "meshforge"}
    rows = []
    for m, b in zip(mf, bl):
        im_m, im_b = load(m), load(b)
        left, right = (im_m, im_b) if a_is_mf else (im_b, im_m)
        h = left.shape[0]
        sep = np.full((h, gap, 3), 0.02, dtype=np.float32)
        rows.append(np.concatenate([left, sep, right], axis=1))
    wdt = rows[0].shape[1]
    parts = []
    for r in reversed(rows):  # bottom-up storage: first view on top
        parts.append(r)
        parts.append(np.full((gap, wdt, 3), 0.02, dtype=np.float32))
    sheet = np.concatenate(parts[:-1], axis=0)
    H, W = sheet.shape[:2]
    out = bpy.data.images.new(g, W, H, alpha=False)
    out.colorspace_settings.name = "Non-Color"
    px = np.ones((H, W, 4), dtype=np.float32)
    px[:, :, :3] = sheet
    out.pixels[:] = px.ravel()
    out.filepath_raw = os.path.join(sheet_dir, g + ".png")
    out.file_format = "PNG"
    out.save()
    print("SHEET", g, W, H)
os.makedirs(os.path.dirname(os.path.abspath(key_file)), exist_ok=True)
json.dump(key, open(key_file, "w"), indent=1)
os.chmod(key_file, 0o600)
print("KEY written", len(key))
