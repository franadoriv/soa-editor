"""AKLZ decompressor (read-only, for research; nothing it produces is committed).

Format, as verified in phase 0 (docs/recon.md, section 6):
  0x00  12 bytes  magic "AKLZ" followed by 8 constant bytes
  0x0C  u32 BE    decompressed size
  0x10  LZSS stream: a flag byte, read LSB first, before every 8 items. Flag 1 = one literal byte.
        Flag 0 = 2-byte reference into a 4096-byte window: offset = b0 | (b1 & 0xF0) << 4,
        length = (b1 & 0x0F) + 3. The window starts zero-filled with the write position at 0xFEE.

usage: aklz.py <in> [out]
"""
import struct
import sys

MAGIC = b'AKLZ'


def decompress(src, max_size=256 * 1024 * 1024):
    """Return (decoded bytes, consumed input); reject truncated/oversized streams.

    The final reference may cross the advertised output length, as in the game.
    Callers doing corpus validation must also compare consumed input to file size.
    """
    if src[:4] != MAGIC:
        raise ValueError('not an AKLZ file')
    if len(src) < 16:
        raise ValueError('truncated AKLZ header')
    size, = struct.unpack('>I', src[12:16])
    if size > max_size:
        raise ValueError('AKLZ output exceeds size limit')
    window = bytearray(4096)
    wp = 0xFEE
    out = bytearray()
    i = 16
    flags = 0
    nbits = 0
    while len(out) < size:
        if nbits == 0:
            if i >= len(src):
                raise ValueError('truncated AKLZ flags')
            flags = src[i]
            i += 1
            nbits = 8
        if flags & 1:
            if i >= len(src):
                raise ValueError('truncated AKLZ literal')
            c = src[i]
            i += 1
            out.append(c)
            window[wp] = c
            wp = (wp + 1) & 0xFFF
        else:
            if i + 2 > len(src):
                raise ValueError('truncated AKLZ reference')
            b0, b1 = src[i], src[i + 1]
            i += 2
            off = b0 | ((b1 & 0xF0) << 4)
            for k in range((b1 & 0x0F) + 3):
                c = window[(off + k) & 0xFFF]
                out.append(c)
                window[wp] = c
                wp = (wp + 1) & 0xFFF
        flags >>= 1
        nbits -= 1
    return bytes(out[:size]), i


def main():
    src = open(sys.argv[1], 'rb').read()
    out, used = decompress(src)
    print('%s: %d -> %d bytes, input consumed %d/%d' % (sys.argv[1], len(src), len(out), used, len(src)))
    if len(sys.argv) > 2:
        open(sys.argv[2], 'wb').write(out)


if __name__ == '__main__':
    main()
