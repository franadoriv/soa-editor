"""GameCube tiled texture decoding and a small standard-library PNG writer."""
import struct
import zlib

FORMATS = {0: ('I4', 8, 8, 32), 1: ('I8', 8, 4, 32),
           2: ('IA4', 8, 4, 32), 3: ('IA8', 4, 4, 32),
           4: ('RGB565', 4, 4, 32), 5: ('RGB5A3', 4, 4, 32),
           6: ('RGBA8', 4, 4, 64), 8: ('C4', 8, 8, 32),
           9: ('C8', 8, 4, 32), 10: ('C14X2', 4, 4, 32),
           14: ('CMPR', 8, 8, 32)}


def image_size(width, height, fmt):
    if fmt not in FORMATS or not (0 < width <= 16384 and 0 < height <= 16384):
        raise ValueError('invalid texture format or dimensions')
    _, bw, bh, bs = FORMATS[fmt]
    return ((width + bw - 1) // bw) * ((height + bh - 1) // bh) * bs


def rgb565(v):
    r, g, b = v >> 11, (v >> 5) & 63, v & 31
    return (r << 3 | r >> 2, g << 2 | g >> 4, b << 3 | b >> 2, 255)


def rgb5a3(v):
    if v & 0x8000:
        r, g, b = (v >> 10) & 31, (v >> 5) & 31, v & 31
        return (r << 3 | r >> 2, g << 3 | g >> 2, b << 3 | b >> 2, 255)
    a = v >> 12
    return ((v >> 8 & 15) * 17, (v >> 4 & 15) * 17,
            (v & 15) * 17, a << 5 | a << 2 | a >> 1)


def decode(data, width, height, fmt, palette=None):
    expected = image_size(width, height, fmt)
    if len(data) < expected or width * height > 16777216:
        raise ValueError('truncated or excessive texture')
    out = bytearray(width * height * 4)
    _, bw, bh, bs = FORMATS[fmt]

    def put(x, y, color):
        if x < width and y < height:
            off = (y * width + x) * 4
            out[off:off + 4] = bytes(color)

    off = 0
    for by in range(0, height, bh):
        for bx in range(0, width, bw):
            block = data[off:off + bs]
            off += bs
            if fmt == 14:
                for sy, sx, sub in [(0, 0, 0), (0, 4, 8), (4, 0, 16), (4, 4, 24)]:
                    a, b = struct.unpack_from('>HH', block, sub)
                    ca, cb = rgb565(a), rgb565(b)
                    if a > b:
                        colors = [ca, cb, tuple((5 * ca[c] + 3 * cb[c]) >> 3 for c in range(3)) + (255,),
                                  tuple((3 * ca[c] + 5 * cb[c]) >> 3 for c in range(3)) + (255,)]
                    else:
                        mid = tuple((ca[c] + cb[c]) // 2 for c in range(3))
                        colors = [ca, cb, mid + (255,), mid + (0,)]
                    for y in range(4):
                        bits = block[sub + 4 + y]
                        for x in range(4):
                            put(bx + sx + x, by + sy + y, colors[(bits >> (6 - 2 * x)) & 3])
                continue
            for y in range(bh):
                for x in range(bw):
                    i = y * bw + x
                    if fmt in (0, 8):
                        v = (block[i // 2] >> (4 if i % 2 == 0 else 0)) & 15
                        col = (v * 17,) * 4
                    elif fmt in (1, 2, 9):
                        v = block[i]
                        col = (v,) * 4 if fmt != 2 else ((v & 15) * 17,) * 3 + ((v >> 4) * 17,)
                    elif fmt == 6:
                        col = (block[2 * i + 1], block[32 + 2 * i], block[33 + 2 * i], block[2 * i])
                    else:
                        v = struct.unpack_from('>H', block, 2 * i)[0]
                        if fmt == 3:
                            col = (v & 255,) * 3 + (v >> 8,)
                        elif fmt == 4:
                            col = rgb565(v)
                        elif fmt == 5:
                            col = rgb5a3(v)
                        elif fmt == 10:
                            v &= 0x3fff
                    if fmt in (8, 9, 10):
                        if palette is None or v >= len(palette):
                            raise ValueError('missing or short texture palette')
                        col = palette[v]
                    put(bx + x, by + y, col)
    return bytes(out)


def png_bytes(width, height, rgba):
    if len(rgba) != width * height * 4:
        raise ValueError('incorrect RGBA buffer size')
    def chunk(tag, payload):
        return struct.pack('>I', len(payload)) + tag + payload + struct.pack('>I', zlib.crc32(tag + payload))
    rows = b''.join(b'\0' + rgba[y * width * 4:(y + 1) * width * 4] for y in range(height))
    return (b'\x89PNG\r\n\x1a\n' + chunk(b'IHDR', struct.pack('>IIBBBBB', width, height, 8, 6, 0, 0, 0))
            + chunk(b'IDAT', zlib.compress(rows)) + chunk(b'IEND', b''))
