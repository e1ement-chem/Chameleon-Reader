"""Verify the offline OCR pack or reproduce it from the original RapidOCR models.

No network access. Verification needs only Python. Conversion was checked with
onnx 1.24.0, numpy 2.4.6, protobuf 7.37.1 on CPython 3.11.

    python tools/model_pack.py --check
    python tools/model_pack.py --build --source ../anytext/models --dest ../anytext/models69
"""

import argparse
import hashlib
import os
import tempfile
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
ORIGINAL = ROOT / "anytext/models"
PACK = ROOT / "anytext/models69"
EXPECTED = {
    "PP-OCRv6_det_medium.onnx": (
        "92078b7355007ccfffcd4c8cd441a3afd4538904d06881b29a155e1e679907c2",
        "3d5e68378c73a33912987831289b09f2960b07854ae9021d2ca57cfa71834611",
    ),
    "PP-OCRv6_rec_medium.onnx": (
        "eef444829dbbe18d7fea59a3f6eb75647518d2b3a9568d27c92e42940204894b",
        "fb4c2bafce6101bdec748e7aaa7426afb3f296156643ad28016754a45ad578b8",
    ),
    "ch_PP-OCRv5_rec_server.onnx": (
        "e09385400eaaaef34ceff54aeb7c4f0f1fe014c27fa8b9905d4709b65746562a",
        "43562a6fbc0cc3b8c28f549d9aaf0c0ab8a15b08ec5a543f1cc1832837f0af46",
    ),
}
LICENSES = ["LICENSE.txt", "MODEL_LICENSES.md"]


def verify(path, expected):
    with path.open("rb") as file:
        if hashlib.file_digest(file, "sha256").hexdigest() != expected:
            raise ValueError(f"Unexpected SHA-256 for {path}")


def branch(nodes, block, prefix, data):
    """Clone computation only. Weight names continue to refer to shared tensors."""
    from copy import deepcopy

    mapping = {block[0].input[0]: data}
    for node in block:
        copy = deepcopy(node)
        copy.name = prefix + node.name
        for i, key in enumerate(node.input):
            copy.input[i] = mapping.get(key, key)
        for i, key in enumerate(node.output):
            mapping[key] = copy.output[i] = prefix + key
        nodes.append(copy)
    return mapping[block[-1].output[0]]


def tile_stem(graph):
    """Cut only the first local block. The Rust detector pads to multiples of 32.

    The Conv.0 ... Relu.3 block has stride 4. Its output at j reads input rows
    4*j-3 through 4*j+7 inclusive. Keep eight rows on each side of the split
    and discard the two overlap rows from each output. All global reductions
    and detection postprocessing still see the entire image.
    """
    import numpy as np
    from onnx import helper, numpy_helper

    nodes = []
    names = {}

    def const(value):
        if value not in names:
            name = f"tile_const_{value}"
            graph.initializer.append(numpy_helper.from_array(np.array([value], dtype=np.int64), name))
            names[value] = name
        return names[value]

    def step(op, inputs, name, **kwargs):
        nodes.append(helper.make_node(op, inputs, [name], name=name, **kwargs))
        return name

    original = list(graph.node)
    end = next(i for i, n in enumerate(original) if n.name == "Relu.3") + 1
    src = original[0].input[0]
    dst = original[end - 1].output[0]
    axis = const(2)
    shape = step("Shape", [src], "tile_shape")
    height = step("Gather", [shape, axis], "tile_total", axis=0)
    middle = step("Div", [height, const(2)], "tile_size")
    parts = []
    for i in range(2):
        tag = f"tile_{i}_"
        if i == 0:
            lo = const(0)
            center = step("Mul", [middle, const(1)], tag + "end")
            hi = step("Add", [center, const(8)], tag + "right")
            start, stop = 0, -2
        else:
            center = step("Mul", [middle, const(1)], tag + "start")
            lo = step("Sub", [center, const(8)], tag + "left")
            hi = height
            start, stop = 2, 2147483647
        tile = step("Slice", [src, lo, hi, axis], tag + "image")
        result = branch(nodes, original[:end], tag, tile)
        crop = step("Slice", [result, const(start), const(stop), axis], tag + "cropped")
        parts.append(crop)
    step("Concat", parts, dst, axis=2)
    del graph.node[:]
    graph.node.extend(nodes + original[end:])


def tile_pointwise(graph, first, last):
    """The two 1x1 Conv / GELU / 1x1 Conv residual blocks need no halo."""
    from onnx import helper

    original = list(graph.node)
    begin = next(i for i, n in enumerate(original) if n.name == first)
    end = next(i for i, n in enumerate(original) if n.name == last) + 1
    block = original[begin:end]
    chunks = [f"{first}_split_{i}" for i in range(2)]
    nodes = [helper.make_node("Split", [block[0].input[0]], chunks, axis=2)]
    results = [branch(nodes, block, key + "_", key) for key in chunks]
    nodes.append(helper.make_node("Concat", results, [block[-1].output[0]], axis=2))
    del graph.node[:]
    graph.node.extend(original[:begin] + nodes + original[end:])


def convert(source, dest):
    import numpy as np
    import onnx
    from onnx import TensorProto, helper, numpy_helper

    model = onnx.load(source)
    graph = model.graph
    if source.name == "PP-OCRv6_det_medium.onnx":
        tile_stem(graph)
        tile_pointwise(graph, "Conv.8", "Identity.28")
        tile_pointwise(graph, "Conv.11", "Identity.36")
    initializers, casts = [], []
    for weight in graph.initializer:
        # Leave biases, norm coefficients, integer shapes, tiny matrices
        # and the CTC dictionary unchanged. Activations and I/O stay FP32.
        if weight.data_type != TensorProto.FLOAT or len(weight.dims) < 2 or len(weight.raw_data) < 4096:
            initializers.append(weight)
            continue
        half = numpy_helper.to_array(weight).astype(np.float16)
        if not np.all(np.isfinite(half)):
            raise ValueError(f"FP16 overflow for {weight.name}")
        name = weight.name + "__storage"
        initializers.append(numpy_helper.from_array(half, name))
        casts.append(helper.make_node("Cast", [name], [weight.name], to=TensorProto.FLOAT))

    del graph.initializer[:]
    graph.initializer.extend(initializers)
    nodes = list(graph.node)
    del graph.node[:]
    graph.node.extend(casts + nodes)
    model.doc_string = (
        model.doc_string + "\nChameleon storage conversion half; FP32 inputs, activations and outputs."
    ).lstrip()
    onnx.checker.check_model(model)
    dest.write_bytes(model.SerializeToString(deterministic=True))


def notice(source):
    upstream = (source / "SOURCES.txt").read_text(encoding="utf-8-sig").splitlines()
    hashes = "\n".join(f"{k}  SHA256 {v[1]}" for k, v in EXPECTED.items())
    return (
        "Chameleon 6.9 modified all three upstream ONNX files for offline CPU inference.\n"
        "Modification: large floating weights are stored in FP16 with Cast to FP32.\n"
        "Detector: partitioned the stem with an 8-row halo and two pointwise blocks by height.\n"
        "FP32 input, output and activation types, small constants and CTC alphabets are retained.\n"
        "Original models and rights belong to their respective authors and licensors.\n"
        "See LICENSE.txt and MODEL_LICENSES.md for license and attribution.\n\n"
        "Modified files distributed with Chameleon\n" + hashes + "\n\n"
        "Upstream originals and checksums before conversion\n" + "\n".join(upstream[1:]) + "\n"
    )


def build(source, dest):
    if source.resolve() == dest.resolve():
        raise ValueError("Use a separate destination so the original models are untouched")
    for name, (before, _) in EXPECTED.items():
        verify(source / name, before)
    dest.parent.mkdir(exist_ok=True, parents=True)
    with tempfile.TemporaryDirectory(dir=dest.parent) as scratch:
        tmp = Path(scratch)
        for name, (_, after) in EXPECTED.items():
            convert(source / name, tmp / name)
            verify(tmp / name, after)
        for name in LICENSES:
            (tmp / name).write_bytes((source / name).read_bytes())
        (tmp / "SOURCES.txt").write_text(notice(source), encoding="utf8", newline="\n")
        dest.mkdir(exist_ok=True)
        for file in tmp.iterdir():
            os.replace(file, dest / file.name)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    action = parser.add_mutually_exclusive_group()
    action.add_argument("--build", action="store_true")
    action.add_argument("--check", action="store_true")
    parser.add_argument("--source", type=Path, default=ORIGINAL)
    parser.add_argument("--dest", type=Path, default=PACK)
    args = parser.parse_args()
    if args.build:
        build(args.source, args.dest)
    for name, (_, after) in EXPECTED.items():
        verify(args.dest / name, after)
    sources = (args.dest / "SOURCES.txt").read_text("utf8")
    if not all(v in sources for pair in EXPECTED.values() for v in pair):
        raise ValueError("Missing model provenance")
    if not all((args.dest / name).is_file() for name in LICENSES):
        raise ValueError("Missing attribution")
    size = sum((args.dest / name).stat().st_size for name in EXPECTED)
    print(f"Verified all three OCR models, {size:,} bytes.")


if __name__ == "__main__":
    main()
