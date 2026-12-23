#!/usr/bin/env python3
"""Convert the full SADIE II H14 48 kHz SOFA measurement to an hrtf sphere.

Run manually; normal builds consume the checked-in sphere and require no Python.
The output retains every source direction and both 256-sample responses.
See crates/hp2-audio/src/sadie_h14_provenance.txt for sources and license.
"""
import argparse
import hashlib
import io
import struct
import zipfile
from pathlib import Path

import h5py
import numpy as np
from scipy.spatial import ConvexHull

ARCHIVE_SHA256 = "a5f123e31ab2e42697b4a7e77c8ff9fc6f87e4c0c47ee0791af121f4bd72657a"
SOFA_SHA256 = "138534b11963beeffd6383eee936e64c876084c2d9eea75e3f891dd487a61958"
OUTPUT_SHA256 = "c6cba5d391195a7348f8f76f56fdc9b9719d66a807e902cfb25812e089491f4c"
MEMBER = "H14_HRIR_SOFA/H14_48K_24bit_256tap_FIR_SOFA.sofa"


def check_hash(data, expected, name):
    actual = hashlib.sha256(data).hexdigest()
    if actual != expected:
        raise ValueError(f"{name} SHA-256: expected {expected}, got {actual}")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("archive", type=Path, help="original H14_HRIR_SOFA.zip")
    parser.add_argument("output", type=Path, help="destination .hrir file")
    args = parser.parse_args()
    archive = args.archive.read_bytes()
    check_hash(archive, ARCHIVE_SHA256, "archive")
    with zipfile.ZipFile(io.BytesIO(archive)) as z:
        sofa = z.read(MEMBER)
    check_hash(sofa, SOFA_SHA256, "SOFA member")

    with h5py.File(io.BytesIO(sofa), "r") as source:
        positions = source["SourcePosition"][:]
        responses = source["Data.IR"][:]
        rate = source["Data.SamplingRate"][:]
        delay = source["Data.Delay"][:]
    if positions.shape != (2114, 3) or responses.shape != (2114, 2, 256):
        raise ValueError("unexpected source dimensions")
    if rate.tolist() != [48000.0] or np.any(delay != 0):
        raise ValueError("unexpected sample rate or receiver delay")

    azimuth = np.deg2rad(positions[:, 0])
    elevation = np.deg2rad(positions[:, 1])
    points = np.column_stack((
        np.cos(elevation) * np.cos(azimuth),
        np.cos(elevation) * np.sin(azimuth),
        np.sin(elevation),
    ))
    hull = ConvexHull(points)
    if len(hull.vertices) != len(points) or np.max(hull.equations[:, 3]) >= 0:
        raise ValueError("source directions do not form a complete convex sphere")
    # Winding does not affect hrtf's two-sided ray intersection. Sorting makes
    # the output independent of Qhull's order for an identical triangulation.
    faces = np.sort(hull.simplices, axis=1)
    faces = faces[np.lexsort((faces[:, 2], faces[:, 1], faces[:, 0]))]
    result = bytearray(b"HRIR" + struct.pack("<IIII", 48000, 256, len(points), 3 * len(faces)))
    for face in faces:
        result += struct.pack("<III", *face)
    for point, response in zip(points, responses):
        result += struct.pack("<fff", *point)
        result += np.asarray(response, dtype="<f4").tobytes()
    check_hash(result, OUTPUT_SHA256, "generated sphere")
    args.output.write_bytes(result)
    print(f"{hashlib.sha256(result).hexdigest()}  {args.output}")


if __name__ == "__main__":
    main()
