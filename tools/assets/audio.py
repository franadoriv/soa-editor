"""Mono Nintendo DSP-ADPCM decoding; no bank-layout guesses."""
import struct
import wave

from .formats import dsp_header


def pcm16(data):
    header = dsp_header(data)['fields']
    coefficients = header['coefficients']
    h1, h2 = header['history']
    samples = header['samples']
    out = bytearray()
    for off in range(96, len(data), 8):
        frame = data[off:off + 8]
        pred, scale = frame[0] >> 4, 1 << (frame[0] & 15)
        a, b = coefficients[pred * 2:pred * 2 + 2]
        for packed in frame[1:]:
            for nibble in (packed >> 4, packed & 15):
                if len(out) // 2 == samples:
                    return header['rate'], bytes(out)
                signed = nibble if nibble < 8 else nibble - 16
                sample = ((signed * scale << 11) + 1024 + a * h1 + b * h2) >> 11
                sample = min(32767, max(-32768, sample))
                out.extend(struct.pack('<h', sample))
                h2, h1 = h1, sample
    if len(out) != samples * 2:
        raise ValueError('truncated DSP frames')
    return header['rate'], bytes(out)


def write_wav(path, data):
    rate, pcm = pcm16(data)
    with wave.open(str(path), 'wb') as output:
        output.setnchannels(1)
        output.setsampwidth(2)
        output.setframerate(rate)
        output.writeframes(pcm)
