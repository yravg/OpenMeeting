#!/usr/bin/env python3
"""
Local speaker diarization helper using WeSpeaker ResNet34 LM ONNX.
Features: 16 kHz mono, 25 ms window (400 samples), 10 ms shift (160 samples),
Hamming window, 80 mel bins (20 Hz..8000 Hz), power spectrum, log energies, no DCT, min 9 frames.
"""

import argparse
import json
import math
import os
import sys
import wave


def fail(code: str, message: str) -> None:
    print(json.dumps({"ok": False, "error_code": code, "error": message}))
    sys.exit(1)


try:
    import numpy as np
except Exception as exc:
    fail("missing_numpy", f"NumPy is not available in this Python environment: {exc}")

try:
    import onnxruntime as ort
except Exception as exc:
    fail(
        "missing_onnxruntime",
        f"ONNX Runtime is not installed in this Python environment ({sys.executable}): {exc}",
    )


def hz_to_mel(hz: float) -> float:
    return 1127.0 * math.log(1.0 + hz / 700.0)


def mel_to_hz(mel: float) -> float:
    return 700.0 * (math.exp(mel / 1127.0) - 1.0)


def build_mel_filterbank(
    sample_rate: int = 16000,
    n_fft: int = 512,
    n_mels: int = 80,
    f_min: float = 20.0,
    f_max: float = 8000.0,
) -> "np.ndarray":
    n_bins = n_fft // 2 + 1
    mel_min = hz_to_mel(f_min)
    mel_max = hz_to_mel(f_max)
    mel_points = np.linspace(mel_min, mel_max, n_mels + 2)
    hz_points = np.array([mel_to_hz(m) for m in mel_points], dtype=np.float64)
    fft_freqs = np.linspace(0.0, sample_rate / 2.0, n_bins, dtype=np.float64)

    fb = np.zeros((n_mels, n_bins), dtype=np.float32)
    for m in range(n_mels):
        f_left = hz_points[m]
        f_center = hz_points[m + 1]
        f_right = hz_points[m + 2]
        if f_center <= f_left or f_right <= f_center:
            continue
        up = (fft_freqs - f_left) / (f_center - f_left)
        down = (f_right - fft_freqs) / (f_right - f_center)
        fb[m] = np.maximum(0.0, np.minimum(up, down)).astype(np.float32)
    return fb


def compute_fbank(
    samples: "np.ndarray",
    mel_fb: "np.ndarray",
    sample_rate: int = 16000,
    win_len: int = 400,
    hop_len: int = 160,
    n_fft: int = 512,
    min_frames: int = 9,
) -> "np.ndarray":
    min_samples = win_len + (min_frames - 1) * hop_len
    if samples.shape[0] < min_samples:
        padded = np.zeros(min_samples, dtype=np.float32)
        padded[: samples.shape[0]] = samples
        samples = padded

    # snip_edges = True
    num_frames = 1 + (samples.shape[0] - win_len) // hop_len
    if num_frames < min_frames:
        num_frames = min_frames

    idx = np.arange(win_len)[None, :] + np.arange(num_frames)[:, None] * hop_len
    frames = samples[idx].astype(np.float32)
    # Remove DC per frame and apply Hamming window
    frames = frames - np.mean(frames, axis=1, keepdims=True)
    window = np.hamming(win_len).astype(np.float32)
    frames = frames * window[None, :]

    spec = np.fft.rfft(frames, n=n_fft, axis=1)
    power = (spec.real ** 2 + spec.imag ** 2).astype(np.float32)
    mel_energies = np.matmul(power, mel_fb.T)
    log_mel = np.log(np.maximum(mel_energies, 1e-10)).astype(np.float32)
    # Per-segment mean normalization
    log_mel = log_mel - np.mean(log_mel, axis=0, keepdims=True)
    return log_mel


def read_wav_16k_mono(path: str) -> "np.ndarray":
    with wave.open(path, "rb") as wf:
        ch = wf.getnchannels()
        sw = wf.getsampwidth()
        sr = wf.getframerate()
        n = wf.getnframes()
        raw = wf.readframes(n)
    if sw != 2:
        fail("invalid_audio", f"Expected 16-bit PCM WAV, got {sw * 8}-bit")
    if sr != 16000:
        fail("invalid_audio", f"Expected 16000 Hz WAV, got {sr} Hz")
    data = np.frombuffer(raw, dtype=np.int16).astype(np.float32) / 32768.0
    if ch > 1:
        data = data.reshape(-1, ch).mean(axis=1)
    return data


def l2_norm(vec: "np.ndarray") -> "np.ndarray":
    n = float(np.linalg.norm(vec))
    if n < 1e-12:
        return vec.astype(np.float32)
    return (vec / n).astype(np.float32)


def cluster_embeddings(
    embeddings: list, threshold: float
) -> tuple[list[int], list["np.ndarray"]]:
    """Agglomerative centroid-updating clustering by cosine similarity."""
    cluster_members: list[list["np.ndarray"]] = []
    centroids: list["np.ndarray"] = []
    assignments: list[int] = []

    for emb in embeddings:
        best_cid = -1
        best_sim = -2.0
        for cid, centroid in enumerate(centroids):
            sim = float(np.dot(emb, centroid))
            if sim > best_sim:
                best_sim = sim
                best_cid = cid
        if best_cid >= 0 and best_sim >= threshold:
            cluster_members[best_cid].append(emb)
            centroids[best_cid] = l2_norm(np.mean(cluster_members[best_cid], axis=0))
            assignments.append(best_cid)
        else:
            new_cid = len(centroids)
            cluster_members.append([emb])
            centroids.append(emb)
            assignments.append(new_cid)
    return assignments, centroids


def group_speakers(embeddings, count):
    """Deterministic spherical k-means with farthest-first seeding."""
    if count < 1 or count > len(embeddings):
        fail("speaker_count", "Choose up to one speaker per speech segment.")
    matrix = np.stack(embeddings)
    centers = [matrix[0]]
    while len(centers) < count:
        similarity = (matrix @ np.stack(centers).T).max(axis=1)
        centers.append(matrix[similarity.argmin()])
    previous = None
    for _ in range(32):
        ids = (matrix @ np.stack(centers).T).argmax(axis=1)
        if np.array_equal(ids, previous):
            break
        previous = ids
        for index in range(count):
            group = matrix[ids == index]
            if len(group):
                centers[index] = l2_norm(group.mean(axis=0))
    if len(set(ids.tolist())) != count:
        fail("speaker_count", "Not enough distinct voices. Try fewer speakers.")
    return ids.tolist(), centers


def main() -> None:
    parser = argparse.ArgumentParser(description="WeSpeaker ONNX speaker diarizer")
    parser.add_argument("--audio", required=True, help="16 kHz mono PCM WAV path")
    parser.add_argument("--model", required=True, help="WeSpeaker ONNX model path")
    parser.add_argument("--segments", required=True, help="JSON file of segments [{start, end, text}]")
    parser.add_argument("--speakers", type=int, default=0)
    parser.add_argument("--threshold", type=float, default=0.75, help="Cosine similarity threshold")
    args = parser.parse_args()

    if not os.path.isfile(args.model):
        fail("missing_model", f"Diarization ONNX model not found at {args.model}")
    if not os.path.isfile(args.audio):
        fail("missing_audio", f"Audio file not found at {args.audio}")
    if not os.path.isfile(args.segments):
        fail("missing_segments", f"Segments JSON not found at {args.segments}")

    try:
        with open(args.segments, "r", encoding="utf-8") as f:
            segments = json.load(f)
    except Exception as exc:
        fail("invalid_segments", f"Cannot parse segments JSON: {exc}")

    try:
        sess = ort.InferenceSession(args.model, providers=["CPUExecutionProvider"])
    except Exception as exc:
        fail("unreadable_model", f"Failed to load ONNX model at {args.model}: {exc}")

    input_name = sess.get_inputs()[0].name
    output_name = sess.get_outputs()[0].name

    samples = read_wav_16k_mono(args.audio)
    sr = 16000
    mel_fb = build_mel_filterbank(sample_rate=sr, n_fft=512, n_mels=80, f_min=20.0, f_max=8000.0)

    embeddings: list["np.ndarray"] = []
    for seg in segments:
        start_s = max(0.0, float(seg.get("start", 0.0)))
        end_s = max(start_s + 0.1, float(seg.get("end", start_s + 0.5)))
        i0 = int(start_s * sr)
        i1 = min(samples.shape[0], int(end_s * sr))
        chunk = samples[i0:i1] if i1 > i0 else samples[0:min(samples.shape[0], 1680)]
        feats = compute_fbank(chunk, mel_fb)
        inp = feats[None, :, :].astype(np.float32)
        out = sess.run([output_name], {input_name: inp})[0]
        emb = l2_norm(out[0].astype(np.float32))
        embeddings.append(emb)

    assignments, centroids = (group_speakers(embeddings, args.speakers) if args.speakers
                              else cluster_embeddings(embeddings, args.threshold))

    results = []
    for idx, (cid, emb) in enumerate(zip(assignments, embeddings)):
        results.append(
            {
                "index": idx,
                "cluster_id": cid,
                "speaker_label": f"Speaker {cid + 1}",
                "embedding": [round(float(x), 6) for x in emb.tolist()],
            }
        )

    print(
        json.dumps(
            {
                "ok": True,
                "speaker_count": len(centroids),
                "threshold": args.threshold,
                "segments": results,
            }
        )
    )


if __name__ == "__main__":
    main()
