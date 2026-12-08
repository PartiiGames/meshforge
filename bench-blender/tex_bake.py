# SPDX-License-Identifier: MIT OR Apache-2.0
#
# Procedural texture rows, Blender side: builds a meshforge texture recipe
# (crates/meshforge/src/texture, JSON) as a Cycles shader node tree on a
# unit plane and bakes each map to a float image (EMIT pass for colour and
# roughness, NORMAL pass for the normal map through a Bump node).
#
# Clean-room note: our own code, driving Blender only through its public
# Python API. Scale conversions for the wave texture were fitted from
# Blender's output (black box), see WAVE_* below.
#
# Coordinates: meshforge texel rows go down from v = 0 at the top; Blender
# images go up from UV v = 0 at the bottom. A Mapping node feeds every
# texture (u, 1 - v_blender) = meshforge's (u, v), and the baked pixels are
# flipped to top-down rows before they are written.

import json
import math
import os
import struct
import time

import bpy
import numpy as np

# Blender's wave texture: bands complete one sine period per 2*pi/20 units
# along X or Y and per 2*pi/10 along the diagonal (x + y); rings per
# 2*pi/20 of radius. meshforge counts waves per tile.
WAVE_BANDS = 2.0 * math.pi / 20.0
WAVE_DIAG = 2.0 * math.pi / 10.0
WAVE_RINGS = 2.0 * math.pi / 20.0

BLEND = {
    "mix": "MIX", "add": "ADD", "subtract": "SUBTRACT", "multiply": "MULTIPLY",
    "screen": "SCREEN", "overlay": "OVERLAY", "soft_light": "SOFT_LIGHT",
    "difference": "DIFFERENCE", "darken": "DARKEN", "lighten": "LIGHTEN",
}
FRACTAL = {"fbm": "FBM", "multifractal": "MULTIFRACTAL", "hybrid": "HYBRID_MULTIFRACTAL",
           "ridged": "RIDGED_MULTIFRACTAL", "hetero": "HETERO_TERRAIN"}
METRIC = {"euclidean": "EUCLIDEAN", "manhattan": "MANHATTAN", "chebyshev": "CHEBYCHEV",
          "minkowski": "MINKOWSKI"}


def srgb_to_linear(c):
    return c / 12.92 if c <= 0.04045 else ((c + 0.055) / 1.055) ** 2.4


def color_linear(c):
    if isinstance(c, str):
        t = c.lstrip("#")
        s = [int(t[i:i + 2], 16) / 255.0 for i in (0, 2, 4)]
    else:
        s = list(c)
    return [srgb_to_linear(x) for x in s]


def scale_xy(s, default):
    if s is None:
        s = default
    return (float(s), float(s)) if isinstance(s, (int, float)) else (float(s[0]), float(s[1]))


def load_recipe(p, repo):
    if "preset" in p:
        path = os.path.join(repo, "crates", "meshforge", "src", "texture", "presets", p["preset"] + ".json")
        with open(path) as f:
            r = json.load(f)
    else:
        r = json.loads(json.dumps(p["recipe"]))
    if "size" in p:
        r["size"] = p["size"]
        r.pop("height_px", None)
    if "seed" in p:
        r["seed"] = p["seed"]
    return r


class Graph:
    """Builds recipe nodes into one material's node tree."""

    def __init__(self, nt, recipe):
        self.nt = nt
        self.r = recipe
        self.tile = recipe.get("tileable", True)
        self.x = 0
        n = nt.nodes
        tc = n.new("ShaderNodeTexCoord")
        mp = n.new("ShaderNodeMapping")
        mp.vector_type = "POINT"
        mp.inputs["Location"].default_value = (0.0, 1.0, 0.0)
        mp.inputs["Scale"].default_value = (1.0, -1.0, 1.0)
        nt.links.new(tc.outputs["UV"], mp.inputs["Vector"])
        self.uv = mp.outputs["Vector"]
        self.fields = {}

    def node(self, kind):
        nd = self.nt.nodes.new(kind)
        self.x += 1
        nd.location = (self.x * 40, 0)
        return nd

    def link(self, a, b):
        self.nt.links.new(a, b)

    def value(self, v):
        nd = self.node("ShaderNodeValue")
        nd.outputs[0].default_value = v
        return nd.outputs[0]

    def vec(self, sx, sy, ox=0.0, oy=0.0):
        """(u * sx + ox, v * sy + oy, 0)."""
        nd = self.node("ShaderNodeMapping")
        nd.vector_type = "POINT"
        nd.inputs["Scale"].default_value = (sx, sy, 1.0)
        nd.inputs["Location"].default_value = (ox, oy, 0.0)
        self.link(self.uv, nd.inputs["Vector"])
        return nd.outputs["Vector"]

    def rounded(self, sx, sy):
        if self.tile:
            return max(1.0, round(sx)), max(1.0, round(sy))
        return sx, sy

    def math(self, op, a, b=None, clamp=False):
        nd = self.node("ShaderNodeMath")
        nd.operation = op
        nd.use_clamp = clamp
        for i, x in enumerate((a, b)):
            if x is None:
                continue
            if isinstance(x, (int, float)):
                nd.inputs[i].default_value = x
            else:
                self.link(x, nd.inputs[i])
        return nd.outputs[0]

    def pattern(self, p):
        t = p["type"]
        if t == "checker":
            sx, sy = self.rounded(*scale_xy(p.get("scale"), 8.0))
            nd = self.node("ShaderNodeTexChecker")
            nd.inputs["Scale"].default_value = 1.0
            # Blender's Color1 squares are meshforge's 0 squares (fitted).
            nd.inputs["Color1"].default_value = (0, 0, 0, 1)
            nd.inputs["Color2"].default_value = (1, 1, 1, 1)
            self.link(self.vec(sx, sy), nd.inputs["Vector"])
            sep = self.node("ShaderNodeSeparateColor")
            self.link(nd.outputs["Color"], sep.inputs["Color"])
            return sep.outputs[0]
        if t == "gradient":
            kind = p.get("kind", "linear")
            d = p.get("direction", "x")
            nd = self.node("ShaderNodeTexGradient")
            if kind in ("spherical", "quadratic_sphere"):
                nd.gradient_type = kind.upper()
                self.link(self.vec(2.0, 2.0, -1.0, -1.0), nd.inputs["Vector"])
            elif kind == "radial":
                nd.gradient_type = "RADIAL"
                self.link(self.vec(1.0, 1.0, -0.5, -0.5), nd.inputs["Vector"])
            else:
                nd.gradient_type = {"linear": "LINEAR", "quadratic": "QUADRATIC", "easing": "EASING",
                                    "diagonal": "DIAGONAL"}[kind]
                if d == "y" and kind != "diagonal":
                    # Swap axes: Blender's linear gradient reads X.
                    sw = self.node("ShaderNodeMapping")
                    sw.vector_type = "POINT"
                    sw.inputs["Rotation"].default_value = (0.0, 0.0, -math.pi / 2)
                    sw.inputs["Scale"].default_value = (1.0, 1.0, 1.0)
                    self.link(self.uv, sw.inputs["Vector"])
                    neg = self.node("ShaderNodeMapping")
                    neg.inputs["Scale"].default_value = (-1.0, 1.0, 1.0)
                    self.link(sw.outputs["Vector"], neg.inputs["Vector"])
                    self.link(neg.outputs["Vector"], nd.inputs["Vector"])
                elif d == "diagonal" and kind != "diagonal":
                    nd.gradient_type = "DIAGONAL"
                    self.link(self.uv, nd.inputs["Vector"])
                else:
                    self.link(self.uv, nd.inputs["Vector"])
            return nd.outputs["Fac"]
        if t == "wave":
            sx, sy = self.rounded(*scale_xy(p.get("scale"), 5.0))
            nd = self.node("ShaderNodeTexWave")
            kind = p.get("kind", "bands")
            nd.wave_type = kind.upper()
            nd.wave_profile = {"sine": "SIN", "saw": "SAW", "triangle": "TRI"}[p.get("profile", "sine")]
            nd.inputs["Scale"].default_value = 1.0
            nd.inputs["Phase Offset"].default_value = 2.0 * math.pi * p.get("phase", 0.0)
            dist = p.get("distortion", 0.0)
            nd.inputs["Distortion"].default_value = dist * 2.0 * math.pi
            nd.inputs["Detail"].default_value = max(0.0, p.get("detail", 2.0) - 1.0)
            nd.inputs["Detail Scale"].default_value = p.get("detail_scale", 1.0)
            nd.inputs["Detail Roughness"].default_value = p.get("detail_roughness", 0.5)
            if kind == "bands":
                d = p.get("direction", "x")
                nd.bands_direction = d.upper()
                k = WAVE_DIAG if d == "diagonal" else WAVE_BANDS
                self.link(self.vec(sx * k, sy * k), nd.inputs["Vector"])
            else:
                nd.rings_direction = "SPHERICAL"
                self.link(self.vec(sx * WAVE_RINGS, sy * WAVE_RINGS, -0.5 * sx * WAVE_RINGS,
                                   -0.5 * sy * WAVE_RINGS), nd.inputs["Vector"])
            return nd.outputs["Fac"]
        if t == "noise":
            sx, sy = scale_xy(p.get("scale"), 4.0)
            nd = self.node("ShaderNodeTexNoise")
            nd.noise_dimensions = "2D"
            nd.noise_type = FRACTAL[p.get("fractal", "fbm")]
            if hasattr(nd, "normalize"):
                nd.normalize = True
            nd.inputs["Scale"].default_value = 1.0
            nd.inputs["Detail"].default_value = max(0.0, p.get("detail", 4.0) - 1.0)
            nd.inputs["Roughness"].default_value = p.get("roughness", 0.5)
            nd.inputs["Lacunarity"].default_value = p.get("lacunarity", 2.0)
            nd.inputs["Distortion"].default_value = p.get("distortion", 0.0)
            if "Offset" in nd.inputs:
                nd.inputs["Offset"].default_value = p.get("offset", 1.0)
            if "Gain" in nd.inputs:
                nd.inputs["Gain"].default_value = p.get("gain", 2.0)
            # A different seed is a different region of Blender's noise.
            seed = (self.r.get("seed", 0) + p.get("seed", 0)) % 1000
            self.link(self.vec(sx, sy, 37.0 * seed, 11.0 * seed), nd.inputs["Vector"])
            return nd.outputs["Fac"]
        if t == "voronoi":
            sx, sy = self.rounded(*scale_xy(p.get("scale"), 5.0))
            feat = p.get("feature", "f1")

            def vor(feature, out):
                nd = self.node("ShaderNodeTexVoronoi")
                nd.voronoi_dimensions = "2D"
                nd.feature = feature
                nd.distance = METRIC[p.get("metric", "euclidean")]
                nd.inputs["Scale"].default_value = 1.0
                nd.inputs["Randomness"].default_value = p.get("randomness", 1.0)
                if "Exponent" in nd.inputs:
                    nd.inputs["Exponent"].default_value = p.get("exponent", 0.5)
                self.link(self.vec(sx, sy), nd.inputs["Vector"])
                return nd.outputs[out]

            if feat == "f1":
                return vor("F1", "Distance")
            if feat == "f2":
                return vor("F2", "Distance")
            if feat == "f2_f1":
                return self.math("SUBTRACT", vor("F2", "Distance"), vor("F1", "Distance"))
            if feat == "edge":
                return vor("DISTANCE_TO_EDGE", "Distance")
            sep = self.node("ShaderNodeSeparateColor")
            self.link(vor("F1", "Color"), sep.inputs["Color"])
            return sep.outputs[0]
        if t == "brick":
            cols = float(p.get("columns", 4))
            rows = int(p.get("rows", 8))
            freq = int(p.get("offset_frequency", 2))
            if self.tile and rows % freq:
                rows += freq - rows % freq
            nd = self.node("ShaderNodeTexBrick")
            nd.offset = p.get("offset", 0.5)
            nd.offset_frequency = freq
            nd.squash = 1.0
            nd.squash_frequency = 2
            nd.inputs["Scale"].default_value = 1.0
            nd.inputs["Brick Width"].default_value = 1.0 / cols
            nd.inputs["Row Height"].default_value = 1.0 / rows
            nd.inputs["Mortar Size"].default_value = p.get("mortar", 0.06) / rows * 0.5
            nd.inputs["Mortar Smooth"].default_value = p.get("mortar_smooth", 0.0)
            nd.inputs["Bias"].default_value = 0.0
            out = p.get("output", "mask")
            if out == "value":
                nd.inputs["Color1"].default_value = (0, 0, 0, 1)
                nd.inputs["Color2"].default_value = (1, 1, 1, 1)
                nd.inputs["Mortar"].default_value = (0, 0, 0, 1)
            # meshforge starts half a row and half a brick in.
            self.link(self.vec(1.0, 1.0, 0.5 / cols, 0.5 / rows), nd.inputs["Vector"])
            if out == "mortar":
                return nd.outputs["Fac"]
            if out == "mask":
                return self.math("SUBTRACT", 1.0, nd.outputs["Fac"])
            sep = self.node("ShaderNodeSeparateColor")
            self.link(nd.outputs["Color"], sep.inputs["Color"])
            return sep.outputs[0]
        if t == "field":
            return self.fields[p["name"]]
        if t == "constant":
            return self.value(p["value"])
        raise ValueError("pattern type %r has no Blender equivalent" % t)

    def ramp(self, src, stops, color=False):
        nd = self.node("ShaderNodeValToRGB")
        nd.color_ramp.interpolation = "LINEAR"
        cr = nd.color_ramp
        els = cr.elements
        for i, s in enumerate(stops):
            pos, val = (s["pos"], color_linear(s["color"])) if color else (s[0], [s[1]] * 3)
            pos = min(1.0, max(0.0, pos))
            if i < len(els):
                els[i].position = pos
            else:
                els.new(pos)
            els[i].color = (val[0], val[1], val[2], 1.0)
        while len(els) > len(stops):
            els.remove(els[-1])
        self.link(src, nd.inputs["Fac"])
        return nd.outputs["Color"]

    def remap(self, x, l):
        if "levels" in l:
            lo, hi = l["levels"]
            nd = self.node("ShaderNodeMapRange")
            nd.clamp = True
            nd.inputs["From Min"].default_value = lo
            nd.inputs["From Max"].default_value = hi
            self.link(x, nd.inputs["Value"])
            x = nd.outputs["Result"]
        if "power" in l:
            x = self.math("POWER", self.math("ADD", x, 0.0, clamp=True), l["power"])
        if "ramp" in l:
            x = self.ramp(x, sorted(l["ramp"], key=lambda s: s[0]))
        if l.get("invert"):
            x = self.math("SUBTRACT", 1.0, x)
        return x

    def mix(self, a, b, blend, fac, rgb=False):
        nd = self.node("ShaderNodeMix")
        nd.data_type = "RGBA"
        nd.blend_type = BLEND[blend]
        nd.clamp_result = False
        nd.clamp_factor = True
        ins = [s for s in nd.inputs if s.type == "RGBA"]
        if isinstance(fac, (int, float)):
            nd.inputs["Factor"].default_value = fac
        else:
            self.link(fac, nd.inputs["Factor"])
        for sock, x in zip(ins, (a, b)):
            if isinstance(x, (int, float)):
                sock.default_value = (x, x, x, 1.0)
            elif isinstance(x, (list, tuple)):
                sock.default_value = (x[0], x[1], x[2], 1.0)
            else:
                self.link(x, sock)
        out = [s for s in nd.outputs if s.type == "RGBA"][0]
        return out

    def factor(self, opacity, mask):
        if mask is None:
            return opacity
        m = self.math("ADD", self.fields[mask], 0.0, clamp=True)
        return self.math("MULTIPLY", m, opacity) if opacity != 1.0 else m

    def build_fields(self):
        for f in self.r.get("fields", []):
            acc = 0.0
            for l in f["layers"]:
                x = self.remap(self.pattern(l["pattern"]), l)
                acc = self.mix(acc, x, l.get("blend", "mix"), self.factor(l.get("opacity", 1.0), l.get("mask")))
            self.fields[f["name"]] = acc

    def base_color(self):
        acc = [0.18, 0.18, 0.18]
        for c in self.r.get("base_color", []):
            if "color" in c:
                x = color_linear(c["color"])
            else:
                stops = c.get("ramp") or [{"pos": 0, "color": [0, 0, 0]}, {"pos": 1, "color": [1, 1, 1]}]
                x = self.ramp(self.fields[c["field"]], sorted(stops, key=lambda s: s["pos"]), color=True)
            acc = self.mix(acc, x, c.get("blend", "mix"), self.factor(c.get("opacity", 1.0), c.get("mask")), rgb=True)
        return acc

    def scalar(self, key, default):
        s = self.r.get(key)
        if s is None:
            return self.value(default)
        if "value" in s:
            return self.value(s["value"])
        f = self.fields[s["field"]]
        if "ramp" in s:
            return self.ramp(f, sorted(s["ramp"], key=lambda q: q[0]))
        return f


class TexBake:
    """Cycles bake of the recipe's maps: EMIT for base colour and roughness,
    NORMAL (tangent space, through a Bump node of the height field) when
    the recipe has a normal map. Ambient occlusion and wear have no
    node-tree equivalent on a flat plane and are not baked (meshforge's
    timed call still computes them)."""
    impl = "bpy.ops.object.bake (Cycles CPU, EMIT/NORMAL, 1 sample)"

    def __init__(self, base, case):
        repo = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
        p = case["op_params"]
        self.recipe = load_recipe(p, repo)
        self.size = int(self.recipe.get("size", 512))
        self.height = int(self.recipe.get("height_px", self.size))
        self.maps = p.get("blender_maps", ["base_color"])
        sc = bpy.context.scene
        sc.render.engine = "CYCLES"
        sc.cycles.device = "CPU"
        sc.cycles.samples = 1
        sc.cycles.use_adaptive_sampling = False
        sc.cycles.use_denoising = False
        sc.cycles.seed = 0
        sc.render.bake.margin = 0
        sc.render.bake.use_clear = True
        me = bpy.data.meshes.new("texplane")
        me.from_pydata([(0, 0, 0), (1, 0, 0), (1, 1, 0), (0, 1, 0)], [], [(0, 1, 2, 3)])
        uv = me.uv_layers.new(name="UVMap")
        for i, co in enumerate([(0, 0), (1, 0), (1, 1), (0, 1)]):
            uv.data[i].uv = co
        self.obj = bpy.data.objects.new("texplane", me)
        sc.collection.objects.link(self.obj)
        bpy.context.view_layer.objects.active = self.obj
        self.obj.select_set(True)
        mat = bpy.data.materials.new("texmat")
        mat.use_nodes = True
        nt = mat.node_tree
        nt.nodes.clear()
        me.materials.append(mat)
        g = Graph(nt, self.recipe)
        g.build_fields()
        self.emit = nt.nodes.new("ShaderNodeEmission")
        self.out = nt.nodes.new("ShaderNodeOutputMaterial")
        self.bsdf = nt.nodes.new("ShaderNodeBsdfDiffuse")
        self.sources = {"base_color": g.base_color(), "roughness": g.scalar("roughness", 0.5)}
        if "normal" in self.maps:
            h = self.recipe["height"]
            bump = nt.nodes.new("ShaderNodeBump")
            bump.inputs["Strength"].default_value = 1.0
            bump.inputs["Distance"].default_value = h.get("depth", 0.02) * (self.recipe.get("normal") or {}).get("strength", 1.0)
            nt.links.new(g.fields[h["field"]], bump.inputs["Height"])
            nt.links.new(bump.outputs["Normal"], self.bsdf.inputs["Normal"])
        self.nt = nt
        self.images = {}
        for m in self.maps:
            img = bpy.data.images.new("tex_" + m, self.size, self.height, alpha=False, float_buffer=True)
            img.colorspace_settings.name = "Non-Color"
            self.images[m] = img
        self.img_node = nt.nodes.new("ShaderNodeTexImage")
        nt.nodes.active = self.img_node
        self.first_ms = None
        self.bake_ms = {}

    def prepare(self, i):
        pass

    def run(self):
        t0 = time.perf_counter()
        for m in self.maps:
            self.img_node.image = self.images[m]
            t = time.perf_counter()
            if m == "normal":
                self.nt.links.new(self.bsdf.outputs[0], self.out.inputs["Surface"])
                bpy.ops.object.bake(type="NORMAL", normal_space="TANGENT", margin=0, use_clear=True)
            else:
                self.nt.links.new(self.sources[m], self.emit.inputs["Color"])
                self.nt.links.new(self.emit.outputs[0], self.out.inputs["Surface"])
                bpy.ops.object.bake(type="EMIT", margin=0, use_clear=True)
            self.bake_ms[m] = (time.perf_counter() - t) * 1000.0
        if self.first_ms is None:
            self.first_ms = (time.perf_counter() - t0) * 1000.0

    def pixels(self, m):
        img = self.images[m]
        a = np.empty(self.size * self.height * 4, dtype=np.float32)
        img.pixels.foreach_get(a)
        a = a.reshape(self.height, self.size, 4)[::-1, :, :3]
        if m == "roughness":
            a = a[:, :, :1]
        elif m == "normal":
            a = a * 2.0 - 1.0
        return np.ascontiguousarray(a)

    def dump(self, path):
        base = path[:-len(".mfbq")]
        for m in self.maps:
            a = self.pixels(m)
            with open(base + "." + m + ".texf", "wb") as f:
                f.write(b"MFTX" + struct.pack("<III", a.shape[1], a.shape[0], a.shape[2]))
                f.write(a.astype("<f4").tobytes())

    def finish(self):
        extra = {"width": self.size, "height": self.height, "cold_ms": self.first_ms,
                 "bake_ms": dict(self.bake_ms), "maps": self.maps}
        return {"verts": 0, "edges": 0, "faces": 0}, extra

    def close(self):
        for img in self.images.values():
            bpy.data.images.remove(img)
        bpy.data.objects.remove(self.obj, do_unlink=True)
