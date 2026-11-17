"""Bounded structural parsers. Unknown semantics stay explicit in the result.

All offsets exposed by this module refer to the decompressed input buffer.
See docs/formats.md for evidence and the limits of each consistency check.
"""
import re
import struct

from .pixels import FORMATS, image_size, rgb565, rgb5a3


def span(data, offset, size):
    if offset < 0 or size < 0 or offset + size > len(data):
        raise ValueError('out-of-range span at 0x%x + 0x%x (buffer 0x%x)' % (offset, size, len(data)))
    return data[offset:offset + size]


def u32(data, offset):
    return struct.unpack('>I', span(data, offset, 4))[0]


def u16(data, offset):
    return struct.unpack('>H', span(data, offset, 2))[0]


def entry(data, index, offset, size, **fields):
    span(data, offset, size)
    return dict(index=index, offset=offset, size=size, **fields)


def gvr(data, offset):
    """GVRT header and every mip level; chunk length is little endian."""
    span(data, offset, 16)
    if data[offset:offset + 4] != b'GVRT':
        raise ValueError('expected GVRT')
    size = struct.unpack_from('<I', data, offset + 4)[0]
    span(data, offset, size + 8)
    flags, fmt = data[offset + 10:offset + 12]
    width, height = struct.unpack_from('>HH', data, offset + 12)
    levels = []
    w, h = width, height
    pos = offset + 16
    palette = None
    if flags & 8:
        if fmt not in (8, 9):
            raise ValueError('embedded GVR palette on a non-indexed texture')
        count = 16 if fmt == 8 else 256
        pf = flags >> 4
        if pf not in (0, 1, 2):
            raise ValueError('unknown GVR palette encoding')
        palette = dict(offset=pos, count=count, format=pf)
        pos += count * 2
    while True:
        count = image_size(w, h, fmt)
        levels.append(dict(width=w, height=h, offset=pos, size=count))
        pos += count
        if not flags & 1 or (w == 1 and h == 1):
            break
        w, h = max(1, w // 2), max(1, h // 2)
    if pos != offset + 8 + size:
        raise ValueError('GVRT payload size disagrees with tiled dimensions/mipmaps: %d versus %d' %
                         (size - 8, pos - offset - 16))
    return dict(offset=offset, size=size + 8, width=width, height=height,
                format=fmt, format_name=FORMATS[fmt][0], flags=flags, levels=levels, palette=palette)


def scan_resources(data):
    """Find framed resources, reporting malformed tags separately.

    This is a diagnostic signature scan, not a claim about container ownership.
    Some embedded resources are not aligned. Never interpret NMLD as a
    size-prefixed Ninja chunk: it is a marker in an MLD header.
    """
    chunks, textures, issues = [], [], []
    for match in re.finditer(b'NJTL|NJCM|NJBM|NMDM|NCAM|NSSM|POF0|GVRT|GCIX|GRND|GOBJ', data):
        off = match.start()
        tag = match.group().decode('ascii')
        try:
            if tag == 'GVRT':
                textures.append(gvr(data, off))
                continue
            size = struct.unpack('<I' if tag == 'GCIX' else '>I', span(data, off + 4, 4))[0]
            span(data, off, size + 8)
            item = dict(tag=tag, offset=off, size=size + 8, end=off + size + 8)
            chunks.append(item)
        except ValueError as exc:
            issues.append(dict(offset=off, tag=tag, error=str(exc)))
    return chunks, textures, issues


def pointer_offsets(payload):
    """Decode POF0's delta-coded relocation locations, without changing data."""
    pos, location = 0, 0
    result = []
    while pos < len(payload):
        first = payload[pos]
        pos += 1
        kind = first >> 6
        if kind == 0:
            # The game skips all class-zero bytes, including after fixups have
            # been cleared in-place. This reader never clears the input.
            continue
        width = {1: 1, 2: 2, 3: 4}[kind]
        delta = first & 63
        for value in span(payload, pos, width - 1):
            delta = delta * 256 + value
        pos += width - 1
        location += delta * 4
        result.append(location)
    return result


def chunk_details(data, chunks):
    """Link consecutive chunks and validate POF0 locations and pointer targets.

    Semantics are attached only to bounded NJTL/NJCM records; animation channel
    and polygon opcode meanings are deliberately left unknown.
    """
    by_end = {c['end']: c for c in chunks}
    by_start = {c['offset']: c for c in chunks}
    issues = []
    for item in chunks:
        off, tag = item['offset'], item['tag']
        if item['end'] in by_start:
            item['next_offset'] = item['end']
        try:
            body = span(data, off + 8, item['size'] - 8)
            if tag in ('NJTL', 'NJCM', 'NJBM', 'NMDM', 'NCAM', 'NSSM'):
                following = by_start.get(item['end'])
                if following is None or following['tag'] != 'POF0':
                    raise ValueError('resource does not end at an adjacent POF0')
            if tag == 'POF0':
                previous = by_end.get(off)
                if previous is None or previous['tag'] not in ('NJTL', 'NJCM', 'NJBM', 'NMDM', 'NCAM', 'NSSM', 'GRND', 'GOBJ'):
                    raise ValueError('POF0 has no adjacent resource')
                resource = span(data, previous['offset'] + 8, previous['size'] - 8)
                locations = pointer_offsets(body)
                for location in locations:
                    target = u32(resource, location)
                    span(resource, target, 0)
                item['relocations'] = len(locations)
                item['resource_offset'] = previous['offset']
            elif tag == 'NJTL':
                table, count = u32(body, 0), u32(body, 4)
                span(body, table, count * 12)
                for i in range(count):
                    string = u32(body, table + i * 12)
                    span(body, string, 1)
                    if body.find(b'\0', string) < 0:
                        raise ValueError('unterminated NJTL name')
                item.update(texture_count=count, record_offset=off + 8 + table)
            elif tag == 'NJCM':
                todo, seen, nodes = [0], set(), []
                while todo:
                    loc = todo.pop()
                    if loc in seen:
                        continue
                    seen.add(loc)
                    span(body, loc, 52)
                    model, child, sibling = u32(body, loc + 4), u32(body, loc + 44), u32(body, loc + 48)
                    if model:
                        span(body, model, 24)
                        for pointer in (u32(body, model), u32(body, model + 4)):
                            if pointer:
                                span(body, pointer, 2)
                    nodes.append(dict(offset=off + 8 + loc, model_offset=off + 8 + model if model else None,
                                      child_offset=off + 8 + child if child else None,
                                      sibling_offset=off + 8 + sibling if sibling else None))
                    todo.extend(p for p in (child, sibling) if p)
                item['nodes'] = nodes
            elif tag in ('NMDM', 'NCAM', 'NSSM'):
                span(body, 0, 12)
                item.update(data_offset=u32(body, 0), frame_count=u32(body, 4),
                            motion_type=u16(body, 8), interpolation=u16(body, 10))
                span(body, item['data_offset'], 0)
        except ValueError as exc:
            issues.append(dict(offset=off, tag=tag, error=str(exc)))
    return issues


def parse(data, suffix=''):
    suffix = suffix.lower()
    result = dict(type=suffix.lstrip('.') or 'opaque', size=len(data),
                  coverage='opaque', fields={}, entries=[], issues=[])
    fields, entries = result['fields'], result['entries']
    # A named archive is also used for the exceptional ENP/ECT collections.
    if suffix in ('.enp', '.ect') and data[:4] == b'\0\0\xff\xff':
        archive = parse(data, '.mll')
        for e in archive['entries']:
            e['structure'] = parse(span(data, e['offset'], e['size']), suffix)
        archive['type'] = suffix[1:] + ' named archive'
        return archive
    if suffix in ('.mll', '.mlk', '.sml', '.sst'):
        count = u16(data, 4)
        stride = 32 if suffix == '.mll' else 16
        span(data, 8, count * stride)
        fields.update(id=u16(data, 0), secondary=u16(data, 2), count=count, stride=stride)
        end = 8 + count * stride
        previous = end
        for i in range(count):
            off = 8 + i * stride
            pointer = off + (20 if stride == 32 else 4)
            start, size = u32(data, pointer), u32(data, pointer + 4)
            if start < end or start < previous:
                raise ValueError('container entry overlaps directory or preceding entry')
            entries.append(entry(data, i, start, size, attribute=u32(data, pointer + 8)))
            previous = start + size
        fields['trailing_bytes'] = len(data) - previous
        result['coverage'] = 'directory'
        if suffix in ('.mlk', '.sml'):
            for e in entries:
                try:
                    child = parse_mld(span(data, e['offset'], e['size']))
                    e['structure'] = child
                except ValueError as exc:
                    e['structure'] = dict(type='opaque', reason=str(exc))
    elif suffix == '.mld':
        result.update(parse_mld(data))
    elif suffix == '.std':
        count, kind = u16(data, 0), u16(data, 2)
        fields.update(count=count, kind=kind)
        if kind == 4:
            span(data, 16, count * 16)
            for i in range(count):
                o = 16 + i * 16
                if u16(data, o) >= 32768:
                    if i != count - 1:
                        raise ValueError('early STD directory terminator')
                    fields['terminator_offset'] = o
                    break
                entries.append(entry(data, i, 16 + u32(data, o + 12), u32(data, o + 8),
                                     id=u16(data, o), kind=u16(data, o + 2)))
            if 'terminator_offset' not in fields:
                raise ValueError('missing STD directory terminator')
            fields['payload_bytes_header'] = u32(data, 12)
            result['coverage'] = 'directory'
        elif kind == 1:
            count = u32(data, 8)
            off = 16  # +0x0c is a stale/runtime pointer, overwritten by the loader.
            span(data, off, count * 24)
            if off + count * 24 != len(data):
                raise ValueError('STD fixed-record count disagrees with file length')
            entries.extend(entry(data, i, off + i * 24, 24) for i in range(count))
            result['coverage'] = 'fixed records'
    elif suffix in ('.enp', '.evp'):
        # ID/offset directory, terminated by all-ones. Formation data can follow
        # the sentinel before the first parameter record; it is not more offsets.
        first = u32(data, 4)
        if first < 8 or first > len(data):
            raise ValueError('unexpected parameter directory boundary')
        span(data, 0, first)
        records = []
        for i in range(first // 8):
            key, off = u32(data, i * 8), u32(data, i * 8 + 4)
            if key == off == 0xffffffff:
                break
            if off < first:
                raise ValueError('parameter record overlaps directory')
            records.append((key, off))
        for i, (key, off) in enumerate(records):
            end = records[i + 1][1] if i + 1 < len(records) else len(data)
            size = end - off
            if size not in ((524, 620) if suffix == '.enp' else (524,)):
                raise ValueError('unexpected parameter record stride')
            entries.append(entry(data, i, off, size, id=key))
        fields.update(active=len(entries), first_record=first, directory_end=len(entries) * 8,
                      unparsed_gap=first - len(entries) * 8)
        result['coverage'] = 'directory'
    elif suffix == '.sct':
        count = u32(data, 8)
        span(data, 12, count * 20)
        base = 12 + 20 * count
        for i in range(count):
            off = base + u32(data, 12 + 20 * i)
            entries.append(entry(data, i, off, 0))
        fields.update(version=[u16(data, o) for o in (0, 2, 4, 6)], count=count, code_base=base)
        result['coverage'] = 'entry offsets'
    elif suffix == '.ect':
        if len(data) != 1056:
            raise ValueError('unexpected ECT length')
        entries.extend(entry(data, i, 4 + i * 4, 4, id=u16(data, 4 + i * 4), value=u16(data, 6 + i * 4))
                       for i in range(256))
        fields.update(header_halfwords=[u16(data, 0), u16(data, 2)], tail_size=28)
        result['coverage'] = 'fixed records'
    elif suffix == '.tec':
        if len(data) < 4 or (len(data) - 4) % 20 or data[-4:] != b'\xff\xfe\xff\xfe':
            raise ValueError('unexpected TEC stride or terminator')
        entries.extend(entry(data, i, i * 20, 20) for i in range((len(data) - 4) // 20))
        result['coverage'] = 'fixed records'
    elif suffix == '.lmt':
        if len(data) % 4:
            raise ValueError('unaligned LMT')
        fields['words'] = len(data) // 4
        result['coverage'] = 'word array only'
    elif suffix == '.dat':
        fields['record_size'] = len(data)
        result['coverage'] = 'opaque parameter record'
    elif suffix == '.info':
        span(data, 0, 64)
        offsets = [u16(data, i) for i in range(0, 64, 2) if u16(data, i)]
        for i, off in enumerate(offsets):
            entries.append(entry(data, i, off, 0))
        fields['section_offsets'] = offsets
        result['coverage'] = 'section offsets only'
    elif suffix == '.samp':
        fields['aligned_8'] = len(data) % 8 == 0
        result['coverage'] = 'opaque sound bank'
    elif suffix == '.dsp':
        result.update(dsp_header(data))
    elif data[:4] == b'AFNT':
        result.update(font_header(data))
    elif data[:4] == b'\0\x20\xaf\x30':
        result.update(tpl(data))
    elif data[:4] == b'BNR1':
        if len(data) != 0x1960:
            raise ValueError('unexpected BNR1 size')
        result.update(type='BNR1', coverage='image and comment block bounds',
                      fields=dict(width=96, height=32, image_offset=32, image_size=6144,
                                  comment_offset=0x1820, comment_size=0x140))
    elif suffix == '.bin' and len(data) >= 4:
        count = u32(data, 0)
        if count <= (len(data) - 4) // 4:
            offsets = [u32(data, 4 + 4 * i) for i in range(count)]
            if offsets and all(4 + 4 * count <= o < len(data) for o in offsets):
                entries.extend(entry(data, i, o, 0) for i, o in enumerate(offsets))
                fields['count'] = count
                result['coverage'] = 'candidate offset table'
    if suffix in ('.mld', '.mll', '.mlk', '.sml', '.gvr'):
        chunks, textures, issues = scan_resources(data)
        issues.extend(chunk_details(data, chunks))
        result.update(chunks=chunks, textures=textures)
        result['issues'].extend(issues)
        if suffix == '.gvr':
            result['coverage'] = 'texture chunk bounds and dimensions'
    return result


def parse_mld(data):
    count, table = u32(data, 0), u32(data, 4)
    if table not in (20, 24) or count > 65535:
        raise ValueError('not a supported MLD directory')
    span(data, table, count * 104)
    for o in (8, 12, 16):
        span(data, u32(data, o), 0)
    entries = []
    model_blocks = {}
    for i in range(count):
        off = table + i * 104
        pointers = [u32(data, off + j) for j in range(8, 36, 4)]
        for pointer in pointers:
            if pointer:
                span(data, pointer, 4)
        lists = {}
        for name, listoff in [('models', pointers[3]), ('motions', pointers[5])]:
            if not listoff:
                lists[name] = []
                continue
            n = u32(data, listoff)
            span(data, listoff + 4, n * 4)
            offsets = [u32(data, listoff + 4 + 4 * j) for j in range(n)]
            for target in offsets:
                if target:
                    span(data, target, 12)
            lists[name] = offsets
        entries.append(entry(data, i, off, 104, pointers=pointers, **lists))
        for target in lists['models']:
            if not target or target in model_blocks:
                continue
            model, size, tex = (u32(data, target + j) for j in (0, 4, 8))
            span(data, target, size)
            if size < 24 or not 16 <= model <= size - 8 or (tex and not 16 <= tex <= size - 8):
                raise ValueError('invalid MLD model-block span')
            span(data, target + model, 8)
            if data[target + model:target + model + 4] not in (b'NJCM', b'NJBM'):
                raise ValueError('unexpected MLD model-block chunk')
            model_blocks[target] = dict(offset=target, size=size, model_offset=target + model,
                                        texture_list_offset=target + tex if tex else None)
    # Embedded texture directory is a count followed by 44-byte records.
    texoff = u32(data, 16)
    ntex = u32(data, texoff)
    span(data, texoff + 4, ntex * 44)
    texture_entries = []
    payload = texoff + 4 + ntex * 44
    while payload < len(data) and data[payload] == 0:
        payload += 1
    for i in range(ntex):
        size = u32(data, texoff + 4 + i * 44 + 40)
        texture_entries.append(entry(data, i, payload, size))
        payload += size
    return dict(type='mld', size=len(data), coverage='directory and texture spans', entries=entries, issues=[],
                fields=dict(count=count, record_offset=table, auxiliary_offset=u32(data, 8),
                            resource_offset=u32(data, 12), texture_offset=texoff,
                            nmld_marker=data[20:24] == b'NMLD', texture_entries=texture_entries,
                            model_blocks=list(model_blocks.values())))


def dsp_header(data):
    span(data, 0, 96)
    samples, nibbles, rate = struct.unpack_from('>III', data)
    loop, codec = struct.unpack_from('>HH', data, 12)
    expected = samples // 14 * 16 + (samples % 14 + 2 if samples % 14 else 0)
    if codec != 0 or nibbles != expected or not 0 < rate <= 192000:
        raise ValueError('invalid DSP-ADPCM header')
    needed = (nibbles + 1) // 2
    span(data, 96, needed)
    if len(data) - 96 - needed not in range(8):
        raise ValueError('unexpected DSP trailing length')
    for o in range(96, len(data), 8):
        if data[o] >> 4 > 7:
            raise ValueError('DSP predictor outside coefficient table')
    return dict(type='DSP-ADPCM', coverage='header, sample/nibble relation and predictors',
                fields=dict(samples=samples, nibbles=nibbles, rate=rate, loop=bool(loop),
                            loop_start=u32(data, 16), loop_end=u32(data, 20),
                            coefficients=list(struct.unpack_from('>16h', data, 28)),
                            history=list(struct.unpack_from('>2h', data, 64)), data_offset=96),
                entries=[], issues=[])


def font_header(data):
    span(data, 0, 32)
    table, count = u32(data, 8), u32(data, 12)
    span(data, table, count * 8)
    groups = []
    for i in range(count):
        off, n = u32(data, table + 8 * i), u32(data, table + 8 * i + 4)
        span(data, off, n * 8)
        glyphs = []
        for j in range(n):
            record = off + j * 8
            glyphs.append(entry(data, j, u32(data, record + 4), u16(data, record + 2),
                                flag=u16(data, record)))
        groups.append(dict(index=i, offset=off, count=n, entries=glyphs))
    return dict(type='AFNT', coverage='group and glyph spans (code confirmed)', entries=groups, issues=[],
                fields=dict(version=u32(data, 4), group_offset=table, group_count=count))


def tpl(data):
    count, table = u32(data, 4), u32(data, 8)
    span(data, table, count * 8)
    images = []
    for i in range(count):
        image, palette = u32(data, table + i * 8), u32(data, table + i * 8 + 4)
        span(data, image, 36)
        h, w = u16(data, image), u16(data, image + 2)
        fmt, off = u32(data, image + 4), u32(data, image + 8)
        size = image_size(w, h, fmt)
        span(data, off, size)
        item = dict(index=i, width=w, height=h, format=fmt, format_name=FORMATS[fmt][0],
                    offset=off, size=size, palette_offset=palette)
        if palette:
            span(data, palette, 12)
            n, pf, po = u16(data, palette), u32(data, palette + 4), u32(data, palette + 8)
            span(data, po, n * 2)
            if pf not in (0, 1, 2):
                raise ValueError('unknown TPL palette format')
            item['palette'] = dict(count=n, format=pf, offset=po)
        images.append(item)
    return dict(type='TPL', coverage='image/palette bounds and tiled sizes', fields=dict(count=count),
                entries=images, issues=[])


def tpl_palette(data, description):
    result = []
    for i in range(description['count']):
        v = u16(data, description['offset'] + 2 * i)
        pf = description['format']
        result.append((v & 255,) * 3 + (v >> 8,) if pf == 0 else rgb565(v) if pf == 1 else rgb5a3(v))
    return result
