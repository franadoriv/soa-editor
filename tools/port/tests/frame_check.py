#!/usr/bin/env python3
"""Draw a frame again from the port's trace with a second, independent rasterizer, and compare.

    python3 tools/port/tests/frame_check.py FRAME.png TRACE.log TEXTURE_FOLDER [--diff OUT.png]

The port's trace (SOAL_TRACE=gx,draw,vertex,textures with SOAL_DUMP) lists, for every draw of a frame,
what the game's command stream asked for after the transform: the corners in clip space with their
colours and texture coordinates, the texture, the combiner stage, the alpha compare, the depth mode,
the blend mode and the viewport. This script draws the frame again from that list with code of its
own (clipping, triangle filling, perspective-correct interpolation, texture filtering and wrapping,
the combiner, the alpha compare, the depth buffer, blending) and compares the result with the frame
the port's C rasterizer wrote. The textures are the ones the port dumped, which texture_check.py
compares with the asset explorer's decoding of the disc.

What this checks: the rasterizer's arithmetic, on a whole frame, sky and clouds included; and the
transform, by recomputing every corner from the position, matrix and projection the trace gives. What
it does not: that the stream's vertex data and registers are read correctly (the sprites' rectangles
are checked against the game's tables by sprite_check.py), and that the two programs' common reading
of the hardware is right; only a capture from a console or an emulator can show that.

Pixels on the edge of a triangle can fall on the other side in the two rasterizers (the port snaps
corners to a sixteenth of a pixel); the check passes when less than half a percent of the pixels
differ by more than 3 of 255.
"""

import re
import sys
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
from sprite_check import read_png  # noqa: E402

WIDTH, HEIGHT, TOLERANCE, LIMIT = 640, 480, 3, 0.005
SHOWN = re.compile(r"GX: frame (\d+): display copy")
HEAD = re.compile(r"GX: draw (\d+): primitive (\d+), format \d+, (\d+) vertices")
STATE = re.compile(r"(\d+) stage\(s\); blend (\d) subtract (\d) factors (\d)/(\d); alpha compare (\d)\((\d+)\) (\S+) "
                   r"(\d)\((\d+)\); depth test (\d) function (\d) write (\d) early (\d); colour write (\d) "
                   r"alpha write (\d); cull (\d)")
LOGIC = re.compile(r"; logic (-?\d+)")  # the logic operation in blending's place, -1 without one
STAGE = re.compile(r"stage (\d+): colour (\d+) (\d+) (\d+) (\d+) bias (\d) op (\d) scale (\d) clamp (\d) to (\d); "
                   r"alpha (\d) (\d) (\d) (\d) bias (\d) op (\d) scale (\d) clamp (\d) to (\d); channel (\d); "
                   r"konstant (\d+)/(\d+); texture (on|off) map \d+ coordinate \d+ (\d+)x(\d+) format \w+ at (\w+) "
                   r"wrap (\d)/(\d) linear (\d)")
REGISTERS = re.compile(r"registers: previous (.*), c0 (.*), c1 (.*), c2 (.*); konstants (.*)")
VERTEX = re.compile(r"vertex \d+: matrix (\d+), position (\S+) (\S+) (\S+), clip (\S+) (\S+) (\S+) (\S+), "
                    r"colour (\S+) (\S+) (\S+) (\S+), tex (\S+) (\S+)")
MATRIX = re.compile(r"matrix (\d+): (.*); projection (\S+) (\S+) (\S+) (\S+) (\S+) (\S+) type (\d)")
VIEWPORT = re.compile(r"scissor (-?\d+),(-?\d+)-(-?\d+),(-?\d+); cull \d; viewport (\S+) (\S+) (\S+) (\S+) (\S+) (\S+)")
FRACTIONS = [255, 223, 191, 159, 128, 96, 64, 32]


def traced_frame(path, retrace):
    """The draws of the frame that was shown at `retrace` (the trace's "gx" line ends a frame)."""
    draws, current = [], None
    for line in Path(path).read_text(encoding="utf-8", errors="replace").split("\n"):
        match = SHOWN.search(line)
        if match:
            if int(match[1]) == retrace:
                return draws
            draws, current = [], None
            continue
        match = HEAD.search(line)
        if match:
            current = dict(primitive=int(match[2]), vertices=[], stages=[], state=None, view=None, registers=None,
                           raw=[], matrix=None)
            draws.append(current)
            continue
        if current is None:
            continue
        match = VERTEX.search(line)
        if match:
            current["vertices"].append([float(v) for v in match.groups()[4:]])
            current["raw"].append((int(match[1]), [float(match[i]) for i in (2, 3, 4)]))
            continue
        match = MATRIX.search(line)
        if match:
            current["matrix"] = (int(match[1]), [float(v) for v in match[2].replace("/", " ").split()],
                                 [float(match[i]) for i in range(3, 9)], int(match[9]))
            continue
        match = STATE.search(line)
        if match:
            current["state"] = match.groups()
            logic = LOGIC.search(line)
            current["logic"] = int(logic[1]) if logic else -1
            continue
        match = STAGE.search(line)
        if match:
            current["stages"].append(match.groups())
            continue
        match = REGISTERS.search(line)
        if match:
            current["registers"] = [[int(v) for v in match[i].split()] for i in range(1, 5)]
            current["konstants"] = [int(v) for v in match[5].replace(",", " ").split()]
            continue
        match = VIEWPORT.search(line)
        if match and current["view"] is None:
            current["view"] = [float(v) for v in match.groups()]
    sys.exit("the trace has no frame shown at retrace %d (run with SOAL_TRACE=gx,draw,vertex,textures)" % retrace)


def check_transform(draws):
    """Recompute every traced corner from its position, matrix and projection; return (count, worst error)."""
    count, worst = 0, 0.0
    for draw in draws:
        if not draw["matrix"]:
            continue
        index, m, p, orthographic = draw["matrix"]
        for (used, position), vertex in zip(draw["raw"], draw["vertices"]):
            if used != index:
                continue  # a vertex with its own matrix index: its matrix is not in the trace
            view = [m[4 * k] * position[0] + m[4 * k + 1] * position[1] + m[4 * k + 2] * position[2] + m[4 * k + 3]
                    for k in range(3)]
            if orthographic:
                clip = [p[0] * view[0] + p[1], p[2] * view[1] + p[3], p[4] * view[2] + p[5], 1.0]
            else:
                clip = [p[0] * view[0] + p[1] * view[2], p[2] * view[1] + p[3] * view[2], p[4] * view[2] + p[5], -view[2]]
            scale = max(1.0, max(abs(c) for c in clip))
            worst = max(worst, max(abs(clip[k] - vertex[k]) for k in range(4)) / scale)
            count += 1
    return count, worst


def load_textures(folder):
    textures = {}
    for path in Path(folder).glob("texture-*.rgba"):
        match = re.search(r"-([0-9A-F]{8})-(\d+)x(\d+)-f", path.name)
        textures[int(match[1], 16)] = (int(match[2]), int(match[3]), path.read_bytes())
    return textures


def wrap(i, n, mode):
    if mode == 1:
        return i % n
    if mode == 2:
        i %= 2 * n
        return i if i < n else 2 * n - 1 - i
    return 0 if i < 0 else n - 1 if i >= n else i


def sample(texture, u, v, wrap_s, wrap_t, linear):
    width, height, data = texture
    if not linear:
        at = (wrap(int(v // 1), height, wrap_t) * width + wrap(int(u // 1), width, wrap_s)) * 4
        return data[at], data[at + 1], data[at + 2], data[at + 3]
    u, v = u - 0.5, v - 0.5
    x, y = int(u // 1), int(v // 1)
    fx, fy = u - x, v - y
    xa, xb, ya, yb = wrap(x, width, wrap_s), wrap(x + 1, width, wrap_s), wrap(y, height, wrap_t), wrap(y + 1, height, wrap_t)
    a, b, c, d = (ya * width + xa) * 4, (ya * width + xb) * 4, (yb * width + xa) * 4, (yb * width + xb) * 4
    w00, w10, w01, w11 = (1 - fx) * (1 - fy), fx * (1 - fy), (1 - fx) * fy, fx * fy
    return tuple(data[a + k] * w00 + data[b + k] * w10 + data[c + k] * w01 + data[d + k] * w11 for k in range(4))


def compare(function, a, b):
    return (False, a < b, a == b, a <= b, a > b, a != b, a >= b, True)[function]


def clip_near(polygon):
    """Keep the part in front of the eye (w > 0 and z >= -w); vertices are lists of ten numbers."""
    for distance in (lambda v: v[3] - 1e-5, lambda v: v[2] + v[3]):
        out = []
        for i, a in enumerate(polygon):
            b = polygon[(i + 1) % len(polygon)]
            da, db = distance(a), distance(b)
            if da >= 0:
                out.append(a)
            if (da >= 0) != (db >= 0):
                t = da / (da - db)
                out.append([a[k] + (b[k] - a[k]) * t for k in range(10)])
        polygon = out
        if len(polygon) < 3:
            return []
    return polygon


class Canvas:
    def __init__(self):
        self.color = [[0.0, 0.0, 0.0, 255.0] for _ in range(WIDTH * HEIGHT)]
        self.depth = [16777215.0] * (WIDTH * HEIGHT)

    def draw(self, draw, textures):
        state, vertices = draw["state"], draw["vertices"]
        if not state or not draw["view"] or len(vertices) < 3:
            return
        if int(state[0]) != 1:
            sys.exit("a draw with %s combiner stages: this check knows one" % state[0])
        self.stage = draw["stages"][0]
        self.registers, self.konstants = draw["registers"], draw["konstants"]
        self.state = [int(v) if v.isdigit() else v for v in state]
        self.logic_operation = draw.get("logic", -1)
        self.view = draw["view"]
        address = int(self.stage[25], 16)
        self.texture = textures.get(address) if self.stage[22] == "on" else None
        self.missing = address if self.stage[22] == "on" and self.texture is None else None
        primitive = draw["primitive"]
        if primitive in (0, 1):
            triangles = [(i, i + 1, i + 2) for i in range(0, len(vertices) - 3, 4)] + \
                        [(i, i + 2, i + 3) for i in range(0, len(vertices) - 3, 4)]
        elif primitive == 2:
            triangles = [(i, i + 1, i + 2) for i in range(0, len(vertices) - 2, 3)]
        elif primitive == 3:
            triangles = [(i, i + 1, i + 2) if i % 2 == 0 else (i + 1, i, i + 2) for i in range(len(vertices) - 2)]
        elif primitive == 4:
            triangles = [(0, i, i + 1) for i in range(1, len(vertices) - 1)]
        else:
            return  # lines and points: none in the frames checked so far
        for a, b, c in triangles:
            polygon = clip_near([vertices[a], vertices[b], vertices[c]])
            for i in range(1, len(polygon) - 1):
                self.triangle(polygon[0], polygon[i], polygon[i + 1])

    def triangle(self, a, b, c):
        left, top, right, bottom, sx, sy, sz, ox, oy, oz = self.view
        cull = self.state[16]
        corners = []
        for v in (a, b, c):
            iw = 1.0 / v[3]
            corners.append((ox + sx * v[0] * iw - 342, oy + sy * v[1] * iw - 342, oz + sz * v[2] * iw, iw, v))
        (x0, y0, z0, i0, v0), (x1, y1, z1, i1, v1), (x2, y2, z2, i2, v2) = corners
        area = (x1 - x0) * (y2 - y0) - (x2 - x0) * (y1 - y0)
        if area == 0 or cull == 3 or (cull == 1 and area < 0) or (cull == 2 and area > 0):
            return
        if area < 0:  # clockwise on the screen from here on
            (x1, y1, z1, i1, v1), (x2, y2, z2, i2, v2) = (x2, y2, z2, i2, v2), (x1, y1, z1, i1, v1)
            area = -area
        edges = []  # (ax, ay, dx, dy, owns its own pixels): opposite corner 0, 1, 2
        for (ax, ay), (bx, by) in (((x1, y1), (x2, y2)), ((x2, y2), (x0, y0)), ((x0, y0), (x1, y1))):
            dx, dy = bx - ax, by - ay
            edges.append((ax, ay, dx, dy, dy < 0 or (dy == 0 and dx > 0)))
        stage, texture = self.stage, self.texture
        color_in, alpha_in = [int(v) for v in stage[1:5]], [int(v) for v in stage[10:14]]
        wrap_s, wrap_t, linear = int(stage[26]), int(stage[27]), stage[28] == "1"
        channel = int(stage[19])
        konst_c, konst_a = int(stage[20]), int(stage[21])
        if konst_c < 8:
            konst = [FRACTIONS[konst_c]] * 3
        elif konst_c < 16:
            konst = self.konstants[(konst_c - 12) * 4:(konst_c - 12) * 4 + 3] if konst_c >= 12 else [0, 0, 0]
        else:
            konst = [self.konstants[(konst_c & 3) * 4 + ((konst_c - 16) >> 2)]] * 3
        konst_alpha = FRACTIONS[konst_a] if konst_a < 8 else 0 if konst_a < 16 else \
            self.konstants[(konst_a & 3) * 4 + ((konst_a - 16) >> 2)]
        (_, blend, subtract, source_factor, dest_factor, compare0, reference0, logic, compare1, reference1,
         depth_test, depth_function, depth_write, depth_early, color_write, alpha_write, _) = self.state
        for y in range(max(int(top), int(min(y0, y1, y2))), min(int(bottom), int(max(y0, y1, y2)) + 1)):
            py = y + 0.5
            for x in range(max(int(left), int(min(x0, x1, x2))), min(int(right), int(max(x0, x1, x2)) + 1)):
                px = x + 0.5
                weights, inside = [], True
                for ax, ay, dx, dy, owner in edges:
                    e = dx * (py - ay) - dy * (px - ax)
                    if e < 0 or (e == 0 and not owner):
                        inside = False
                        break
                    weights.append(e / area)
                if not inside:
                    continue
                b0, b1, b2 = weights
                at = y * WIDTH + x
                depth = b0 * z0 + b1 * z1 + b2 * z2
                depth = float(int(min(max(depth, 0.0), 16777215.0)))
                passes = not depth_test or compare(depth_function, depth, self.depth[at])
                if depth_early:
                    if not passes:
                        continue
                    if depth_test and depth_write:
                        self.depth[at] = depth
                w = 1.0 / (b0 * i0 + b1 * i1 + b2 * i2)
                p0, p1, p2 = b0 * i0 * w, b1 * i1 * w, b2 * i2 * w
                ras = [0.0] * 4
                if channel < 2:
                    ras = [min(255.0, max(0.0, p0 * v0[4 + k] + p1 * v1[4 + k] + p2 * v2[4 + k])) for k in range(4)]
                tex = (255.0, 255.0, 255.0, 255.0)
                if self.missing is not None:  # fine for a draw that covers no pixel, as the game makes
                    sys.exit("texture %08X of the trace is not in the dump" % self.missing)
                if texture:
                    u = (p0 * v0[8] + p1 * v1[8] + p2 * v2[8]) * texture[0]
                    v = (p0 * v0[9] + p1 * v1[9] + p2 * v2[9]) * texture[1]
                    tex = sample(texture, u, v, wrap_s, wrap_t, linear)
                registers = self.registers

                def color_input(code):
                    if code < 8:
                        return registers[code >> 1][:3] if code % 2 == 0 else [registers[code >> 1][3]] * 3
                    return (tex[:3], [tex[3]] * 3, ras[:3], [ras[3]] * 3, [255] * 3, [128] * 3, konst, [0] * 3)[code - 8]

                def alpha_input(code):
                    return registers[code][3] if code < 4 else (tex[3], ras[3], konst_alpha, 0)[code - 4]

                def combine(a, b, c, d, bias, op, scale, clamp):
                    c = (c % 256) / 255.0
                    mix = (a % 256) * (1 - c) + (b % 256) * c
                    value = (d + (0, 128, -128)[bias] + (-mix if op else mix)) * (1, 2, 4, 0.5)[scale]
                    return min(255.0, max(0.0, value)) if clamp else min(1023.0, max(-1024.0, value))

                if stage[5] == "3" or stage[14] == "3":
                    sys.exit("a compare-mode combiner: this check does not know it")
                inputs = [color_input(code) for code in color_in]
                out = [combine(inputs[0][k], inputs[1][k], inputs[2][k], inputs[3][k], int(stage[5]), int(stage[6]),
                               int(stage[7]), int(stage[8])) for k in range(3)]
                alphas = [alpha_input(code) for code in alpha_in]
                alpha = combine(alphas[0], alphas[1], alphas[2], alphas[3], int(stage[14]), int(stage[15]),
                                int(stage[16]), int(stage[17]))
                # The alpha compare sees the 8-bit value.
                shown = int(alpha + 0.5)
                first, second = compare(compare0, shown, reference0), compare(compare1, shown, reference1)
                if not {"and": first and second, "or": first or second}.get(logic, first != second):
                    continue
                if not depth_early:
                    if not passes:
                        continue
                    if depth_test and depth_write:
                        self.depth[at] = depth
                old = self.color[at]
                source = out + [alpha]
                if subtract:
                    new = [max(0.0, old[k] - source[k]) for k in range(4)]
                elif blend:
                    def factor(which, k, source_side):
                        other = old[k] if source_side else source[k]
                        return (0.0, 255.0, other, 255.0 - other, source[3], 255.0 - source[3], old[3],
                                255.0 - old[3])[which] / 255.0
                    new = [min(255.0, source[k] * factor(source_factor, k, True) + old[k] * factor(dest_factor, k, False))
                           for k in range(4)]
                elif self.logic_operation >= 0:  # GXLogicOp on the 8-bit channels
                    def mixed(s, d):
                        return (0, s & d, s & ~d, s, ~s & d, d, s ^ d, s | d, ~(s | d), ~(s ^ d), ~d, s | ~d, ~s,
                                ~s | d, ~(s & d), 255)[self.logic_operation] & 255
                    new = [float(mixed(int(source[k] + 0.5), int(old[k] + 0.5))) for k in range(4)]
                else:
                    new = source
                if color_write:
                    old[0:3] = new[0:3]
                # The frame buffer of the frames checked has no alpha channel: it reads as 255.


def main():
    arguments, diff = sys.argv[1:], None
    if "--diff" in arguments:
        at = arguments.index("--diff")
        diff = arguments[at + 1]
        del arguments[at:at + 2]
    if len(arguments) != 3:
        sys.exit(__doc__)
    width, height, rows = read_png(arguments[0])
    number = re.search(r"(\d+)\.png$", arguments[0])
    if not number:
        sys.exit("the frame's file name must end in its retrace number, as the port writes it")
    draws = traced_frame(arguments[1], int(number[1]))
    textures = load_textures(arguments[2])
    corners, error = check_transform(draws)
    transform_ok = corners > 0 and error < 1e-4  # the trace prints six digits
    print("%d corners recomputed from position, matrix and projection: largest relative error %.1e: %s"
          % (corners, error, "ok" if transform_ok else "FAIL"))
    canvas = Canvas()
    for draw in draws:
        canvas.draw(draw, textures)
    beyond, total, worst = 0, 0.0, 0.0
    difference = bytearray(WIDTH * HEIGHT * 4)
    for y in range(min(height, HEIGHT)):
        row = rows[y]
        for x in range(WIDTH):
            mine = canvas.color[y * WIDTH + x]
            error = max(abs(row[x * 3 + k] - mine[k]) for k in range(3))
            total += error
            worst = max(worst, error)
            beyond += error > TOLERANCE
            shade = min(255, int(error * 8))
            difference[(y * WIDTH + x) * 4:(y * WIDTH + x) * 4 + 4] = bytes((shade, shade, shade, 255))
    pixels = WIDTH * min(height, HEIGHT)
    if diff:  # the differences as an image, eight times brighter
        sys.path.insert(0, str(Path(__file__).resolve().parents[3]))
        from tools.assets import pixels as png
        Path(diff).write_bytes(png.png_bytes(WIDTH, HEIGHT, bytes(difference)))
    ok = beyond <= pixels * LIMIT
    print("%d draws drawn again; %d pixels compared: mean difference %.3f of 255, largest %.0f, %d (%.3f%%) beyond %d: %s"
          % (len(draws), pixels, total / pixels, worst, beyond, 100.0 * beyond / pixels, TOLERANCE, "ok" if ok else "FAIL"))
    return 0 if ok and transform_ok else 1


if __name__ == "__main__":
    sys.exit(main())
