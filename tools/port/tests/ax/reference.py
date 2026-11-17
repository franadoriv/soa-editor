"""Independent whole-file DSP decoder and rational linear reference.

No calls to ax.c and no native console structs. The decoder walks complete
14-sample blocks rather than implementing a voice/address machine. The final
partial frame is zero-padded in memory only. Never copies the input file.
"""
from array import array
from pathlib import Path
import struct


def header(path):
    with Path(path).open("rb") as f:
        h = f.read(96)
    count, nibbles, rate, loop, fmt, start, end, current = struct.unpack_from(">IIIHHIII", h)
    return dict(samples=count, nibbles=nibbles, rate=rate, loop=loop, format=fmt,
                loop_start=start, loop_end=end, current=current,
                initial_ps=struct.unpack_from(">H", h, 62)[0],
                initial_histories=struct.unpack_from(">hh", h, 64),
                payload_bytes=Path(path).stat().st_size - 96)


def decode(path):
    """Decode count+1 samples, including the CPU 2.0.0 extra end sample."""
    with Path(path).open("rb") as f:
        h = f.read(96)
        encoded = f.read() + bytes(16)
    coefficients = struct.unpack_from(">16h", h, 28)
    count = struct.unpack_from(">I", h)[0]
    previous, older = struct.unpack_from(">hh", h, 64)
    result = array("h")
    for frame in range((count + 1 + 13) // 14):
        block = encoded[frame * 8: frame * 8 + 8]
        scale = 2 ** (block[0] & 15)
        predictor = block[0] // 16
        assert predictor < 8
        a, b = coefficients[predictor * 2:predictor * 2 + 2]
        residuals = (n for byte in block[1:] for n in (byte // 16, byte % 16))
        for nibble in residuals:
            error = (nibble if nibble < 8 else nibble - 16) * scale
            value = (error * 2048 + a * previous + b * older + 1024) // 2048
            value = min(32767, max(-32768, value))
            result.append(value)
            older, previous = previous, value
            if len(result) == count + 1:
                return result
    raise AssertionError("short DSP input")


def compare(path, pcm_path, ratio, mode):
    samples = decode(path)
    real_samples = len(samples) - 1
    frames = Path(pcm_path).stat().st_size // 4
    phase = 0
    differences = raw_differences = right_nonzero = 0
    max_error = raw_max_error = boundaries = 0
    compared = 0
    with Path(pcm_path).open("rb") as f:
        for index, (right, left) in enumerate(struct.iter_unpack(">hh", f.read())):
            source, fraction = divmod(phase, 65536)
            a = samples[source] if source < len(samples) else 0
            b = samples[source + 1] if source + 1 < len(samples) else 0
            value = a + (b - a) * fraction // 65536
            # Two Q15 multiplies: envelope, then main-left mix volume.
            expected = ((value * 32767) // 32768 * 32767) // 32768
            error = abs(left - expected)
            differences += error != 0
            max_error = max(max_error, error)
            right_nonzero += right != 0
            if source < real_samples:
                compared += 1
                raw_error = abs(left - value)
                raw_differences += raw_error != 0
                raw_max_error = max(raw_max_error, raw_error)
            if index and index % 160 == 0:
                boundaries += 1
                assert error == 0, ("frame seam", index, left, expected)
            phase += 65536 if mode == 2 else ratio
    assert differences == 0, (differences, max_error)
    assert right_nonzero == 0
    return dict(output_samples=frames, valid_signal_samples_compared=compared,
                source_samples=real_samples, differences=differences, max_error=max_error,
                right_nonzero=right_nonzero, frame_boundaries_checked=boundaries,
                differences_from_unscaled_signal=raw_differences,
                max_difference_from_unscaled_signal=raw_max_error)
