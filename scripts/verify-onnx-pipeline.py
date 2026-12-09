"""Check a local MiniLM model through identityd promotion and search.

Requires numpy, onnxruntime, a feature-enabled identityd executable, and the
IDENTITY_EMBEDDING_MODEL_PATH, IDENTITY_TOKENIZER_VOCAB_PATH and ORT_DYLIB_PATH
environment variables. The model needs its identityd manifest next to it.
"""

import argparse
from contextlib import closing
from functools import partial
import json
import os
from pathlib import Path
import re
import sqlite3
import subprocess
from tempfile import TemporaryDirectory

import numpy as np
import onnxruntime as ort


DOCUMENTS = ("a puppy plays in the garden", "a train stops at the railway station")
QUERY = "dog chasing ball"  # No lexical hits in either document or its metadata.
POOLING = "attention-mask-mean-v1"


def require(condition, message):
    if not condition:
        raise RuntimeError(message)


def cli(executable, root, runtime, *args, stderr=None):
    return subprocess.check_output(
        [executable, "--root", root, *args],
        env={**os.environ, "IDENTITY_EMBEDDING_RUNTIME": runtime},
        encoding="utf-8",
        stderr=stderr,
    )


def promote(run, texts):
    for text in texts:
        run("ingest", "--source", "manual", "--content", text)
    run("process-once", "--limit", str(len(texts)))
    run("promote-once", "--limit", str(len(texts)))


def read_store(root):
    # Inspect both copies immediately. Opening the store again can repair its mirror.
    ledger = root / "identity.me"
    vectors = {}
    with closing(sqlite3.connect((ledger / "state.db").as_uri() + "?mode=ro", uri=True)) as db:
        metadata = dict(db.execute("SELECT key, value FROM store_metadata"))
        mirror_meta = (ledger / "vectors" / "store.meta").read_text(encoding="utf-8")
        mirror_model = dict(line.split("=", 1) for line in mirror_meta.splitlines())["model_id"]
        require(mirror_model == metadata["embedding_model_id"], "mirror model ID differs from SQLite")
        for row_id, uid, blob in db.execute("SELECT id, node_uid, vector_embedding FROM memory_nodes"):
            mirror = ledger / "vectors" / f"node-{row_id:020}.f32le"
            require(len(blob) == 384 * 4 and blob == mirror.read_bytes(), f"invalid mirror for {uid}")
            vectors[uid] = np.frombuffer(blob, dtype="<f4")
    return metadata, vectors


def document_ids(run, texts):
    nodes = json.loads(run("memory-export", "--limit", str(len(texts))))
    uids = {node["semantic_payload"]["raw_text"]: node["node_id"] for node in nodes}
    require(len(nodes) == len(texts) and set(uids) == set(texts), "wrong documents promoted")
    return uids


def documents(vectors, uids):
    require(set(vectors) == set(uids.values()), "unexpected persisted node IDs")
    return {text: vectors[uid] for text, uid in uids.items()}


def reference(session, tokenize, text):
    # Use the CLI's WordPiece inputs so this oracle tests inference and pooling.
    tokens = tokenize("embedding-tokenize", "--text", text)
    fields = dict(line.split("=", 1) for line in tokens.splitlines())
    inputs = {
        item.name: np.fromstring(fields["tokenizer_" + item.name], dtype=np.int64, sep=",")[None, :]
        for item in session.get_inputs()
    }
    output = session.run([session.get_outputs()[0].name], inputs)[0]
    mask = inputs["attention_mask"][0].astype(bool)
    require(mask.any() and not mask.all(), "expected a padded MiniLM input")
    require(output.shape == (1, len(mask), 384), f"expected MiniLM token output, got {output.shape}")
    masked = output[0, mask].mean(axis=0)
    legacy = output[0].mean(axis=0)
    return masked / np.linalg.norm(masked), legacy / np.linalg.norm(legacy)


def predicted_scores(query_vector, document_vectors):
    # With zero lexical matches, identityd keeps dot products >= 0.15 and
    # truncates 1000 times the dot product to an integer.
    scores = {}
    for text, vector in document_vectors.items():
        dot = float(query_vector @ vector)
        if dot >= 0.15:
            scores[text] = int(dot * 1000)
    return scores


def agrees(observed, expected):
    # Allow a one-point difference at an integer boundary across CPU kernels.
    return observed.keys() == expected.keys() and all(
        abs(observed[text] - expected[text]) <= 1 for text in expected
    )


def check_masked_store(metadata, model_id, run):
    require(metadata.get("embedding_runtime") == "onnx", "unexpected runtime for masked store")
    require(metadata.get("embedding_pooling") == POOLING, "incorrect or absent pooling metadata")
    require(metadata.get("embedding_model_id") == f"onnx:{POOLING}:{model_id}", "incorrect vector space ID")
    health = dict(line.split("=", 1) for line in run("embedding-runtime-health").splitlines())
    require(health["embedding_model_id"] == metadata["embedding_model_id"], "runtime health reports a different vector space")
    require(health["embedding_artifact_manifest_model_id"] == model_id, "runtime health reports a different model artifact")


def check_vectors(stored, reference_vectors, hash_vectors, label):
    for text, vector in stored.items():
        expected = reference_vectors[text]
        error = float(np.max(np.abs(vector - expected)))
        require(np.allclose(vector, expected, atol=1e-4, rtol=1e-4), f"{label} {text!r}: error {error}")
        distance = float(np.linalg.norm(vector - hash_vectors[text]))
        require(distance > 0.1, f"{label} {text!r} also matches hash")
        print(f"{label} {text!r}: 384 floats, max abs error {error:.2g}, hash L2 distance {distance:.3f}")


def check_search(run, stored, query, hash_query):
    output = run("memory-search", "--query", QUERY, "--limit", str(len(DOCUMENTS)))
    hits = re.findall(r"^#\d+ score=(\d+) [^\n]* manual: (.+)$", output, re.MULTILINE)
    observed = {text: int(score) for score, text in hits}
    expected = predicted_scores(query, stored)
    fallback = predicted_scores(hash_query, stored)
    require(agrees(observed, expected), f"search scores {observed} differ from ONNX {expected}")
    require(not agrees(observed, fallback), f"search also matches query hash fallback {fallback}")
    puppy, train = DOCUMENTS
    require(hits and hits[0][1] == puppy, f"expected puppy first: {hits}")
    require(puppy in expected and train not in expected, "train should fall below the retrieval threshold")
    print(f"Search {QUERY!r}: observed {observed}; ONNX {expected}; hash control {fallback}")
    print(f"Train's reference score before the 150-point threshold: {int(1000 * (query @ stored[train]))}")


def check_refused_open(run, root, metadata, vectors, reason):
    try:
        run("memory-stats", stderr=subprocess.PIPE)
    except subprocess.CalledProcessError as error:
        require(reason in error.stderr, f"unexpected open failure: {error.stderr}")
    else:
        raise RuntimeError(f"expected open to fail with {reason!r}")
    after, stored = read_store(root)
    require(after == metadata and stored.keys() == vectors.keys()
            and all(np.array_equal(vec, stored[uid]) for uid, vec in vectors.items()),
            "refused open changed workspace vectors or metadata")


def check_upgrade(root, executable, legacy_executable, model_id, masked, legacy, hashes):
    old_cli = partial(cli, legacy_executable, root, "onnx")
    new_cli = partial(cli, executable, root, "onnx")
    promote(old_cli, DOCUMENTS)
    metadata, old_vectors = read_store(root)
    require(metadata.get("embedding_runtime") == "onnx" and metadata.get("embedding_model_id") == model_id
            and "embedding_pooling" not in metadata,
            "expected an unversioned legacy ONNX workspace")
    uids = document_ids(old_cli, DOCUMENTS)
    check_vectors(documents(old_vectors, uids), legacy, hashes, "Before upgrade")
    check_refused_open(partial(cli, executable, root, "hash"), root, metadata, old_vectors, model_id)

    # Fail after the first vector is rebuilt, then retry with the original text.
    # Only the temporary legacy fixture is modified.
    with closing(sqlite3.connect(root / "identity.me" / "state.db", isolation_level=None)) as db:
        row_id, text = db.execute("SELECT id, raw_text FROM memory_nodes ORDER BY id DESC LIMIT 1").fetchone()
        db.execute("UPDATE memory_nodes SET raw_text = ? WHERE id = ?", ("identity-protected:v1:x", row_id))
        try:
            check_refused_open(new_cli, root, metadata, old_vectors, "protected content decode failed")
        finally:
            db.execute("UPDATE memory_nodes SET raw_text = ? WHERE id = ?", (text, row_id))
    print("Interrupted two-row upgrade rolled back both vectors, mirrors and metadata.")

    new_cli("memory-stats")
    metadata, new_vectors = read_store(root)
    check_masked_store(metadata, model_id, new_cli)
    require(document_ids(new_cli, DOCUMENTS) == uids, "upgrade changed document IDs")
    stored = documents(new_vectors, uids)
    check_vectors(stored, masked, hashes, "After upgrade")
    check_search(new_cli, stored, masked[QUERY], hashes[QUERY])

    promote(new_cli, (QUERY,))
    final_metadata, final_vectors = read_store(root)
    require(final_metadata == metadata, "post-upgrade promotion changed the embedding space")
    final_uids = document_ids(new_cli, (*DOCUMENTS, QUERY))
    require(all(final_uids[text] == uid and np.array_equal(final_vectors[uid], new_vectors[uid])
                for text, uid in uids.items()), "post-upgrade promotion changed an existing node")
    final_documents = documents(final_vectors, final_uids)
    check_vectors({QUERY: final_documents[QUERY]}, masked, hashes, "Post-upgrade promotion")

    check_refused_open(old_cli, root, final_metadata, final_vectors, metadata["embedding_model_id"])
    print("Hash refused the old ONNX workspace. The legacy binary refused the upgraded workspace.")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("identityd", type=Path, help="identityd built with --features onnx-runtime")
    parser.add_argument("--legacy-identityd", type=Path,
                        help="also test upgrading an ONNX workspace created by this pre-mask binary")
    args = parser.parse_args()
    executable = args.identityd.resolve(strict=True)
    for name in ("IDENTITY_EMBEDDING_MODEL_PATH", "IDENTITY_TOKENIZER_VOCAB_PATH", "ORT_DYLIB_PATH"):
        if not os.environ.get(name) or not Path(os.environ[name]).is_file():
            parser.error(f"{name} must point to an existing file")
    model = Path(os.environ["IDENTITY_EMBEDDING_MODEL_PATH"])
    model_id = json.loads(Path(str(model) + ".identity.json").read_text(encoding="utf-8"))["model_id"]
    options = ort.SessionOptions()
    options.intra_op_num_threads = options.inter_op_num_threads = 1
    session = ort.InferenceSession(str(model), options, providers=["CPUExecutionProvider"])

    with TemporaryDirectory(prefix="identity-onnx-check-") as tmp:
        root = Path(tmp).resolve()
        onnx_root, hash_root = root / "onnx", root / "hash"
        onnx_cli = partial(cli, executable, onnx_root, "onnx")
        hash_cli = partial(cli, executable, hash_root, "hash")
        texts = (*DOCUMENTS, QUERY)
        masked, legacy = {}, {}
        for text in texts:
            masked[text], legacy[text] = reference(session, onnx_cli, text)
        print(f"Model: {model_id}; reference: ONNX Runtime {ort.__version__} (CPU); pooling: {POOLING}")

        promote(hash_cli, texts)
        metadata, vectors = read_store(hash_root)
        require(metadata["embedding_runtime"] == "hash"
                and metadata["embedding_model_id"] == "identity-hash-embedding-v1", "wrong hash control")
        hashes = documents(vectors, document_ids(hash_cli, texts))

        promote(onnx_cli, DOCUMENTS)
        metadata, vectors = read_store(onnx_root)
        check_masked_store(metadata, model_id, onnx_cli)
        stored = documents(vectors, document_ids(onnx_cli, DOCUMENTS))
        check_vectors(stored, masked, hashes, "Promotion")
        check_search(onnx_cli, stored, masked[QUERY], hashes[QUERY])

        if args.legacy_identityd:
            check_upgrade(root / "upgrade", executable, args.legacy_identityd.resolve(strict=True),
                          model_id, masked, legacy, hashes)


if __name__ == "__main__":
    main()
