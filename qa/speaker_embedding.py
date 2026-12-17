#!/usr/bin/env python3
"""Prototype: WeSpeaker speaker embeddings + cosine clustering for local diarization.

Feature spec comes from the model's own preprocessor config:
16 kHz, 25 ms window, 10 ms shift, hamming, 80 mel bins, dither 0, snip_edges.
"""
import json
import math
import sys
import wave

import numpy as np

MEL_BINS = 80
FRAME_LEN = 400      # 25 ms at 16 kHz
FRAME_SHIFT = 160    # 10 ms at 16 kHz
FFT_SIZE = 512


def read_wav_mono16(path):
    with wave.open(path, "rb") as w:
        ch = w.getnchannels()
        sw = w.getsampwidth()
        sr = w.getframerate()
        raw = w.readframes(w.getnframes())
    if sw != 2:
        raise SystemExit(f"only 16-bit PCM supported, got {sw * 8}-bit")
    data = np.frombuffer(raw, dtype="<i2").astype(np.float32) / 32768.0
    if ch > 1:
        data = data.reshape(-1, ch).mean(axis=1)
    return data, sr


def mel_filterbank(sr, n_mels, n_fft, fmin=20.0, fmax=0.0):
    fmax = fmax or sr / 2.0

    def hz_to_mel(f):
        return 2595.0 * math.log10(1.0 + f / 700.0)

    def mel_to_hz(m):
        return 700.0 * (10.0 ** (m / 2595.0) - 1.0)

    mel_pts = np.linspace(hz_to_mel(fmin), hz_to_mel(fmax), n_mels + 2)
    hz_pts = mel_to_hz(mel_pts)
    bins = np.floor((n_fft + 1) * hz_pts / sr).astype(int)
    bins = np.clip(bins, 0, n_fft // 2)
    fb = np.zeros((n_mels, n_fft // 2 + 1), dtype=np.float32)
    for m in range(1, n_mels + 1):
        left, center, right = bins[m - 1], bins[m], bins[m + 1]
        if center == left:
            center = min(left + 1, n_fft // 2)
        if right == center:
            right = min(center + 1, n_fft // 2)
        for k in range(left, center):
            fb[m - 1, k] = (k - left) / float(center - left)
        for k in range(center, right):
            fb[m - 1, k] = (right - k) / float(right - center)
    return fb


def fbank(pcm, sr):
    n = len(pcm)
    if n < FRAME_LEN:
        pcm = np.pad(pcm, (0, FRAME_LEN - n))
        n = FRAME_LEN
    n_frames = 1 + (n - FRAME_LEN) // FRAME_SHIFT
    window = np.hamming(FRAME_LEN).astype(np.float32)
    frames = np.zeros((n_frames, FRAME_LEN), dtype=np.float32)
    for i in range(n_frames):
        s = i * FRAME_SHIFT
        frames[i] = pcm[s:s + FRAME_LEN] * window
    spec = np.abs(np.fft.rfft(frames, n=FFT_SIZE)) ** 2
    fb = mel_filterbank(sr, MEL_BINS, FFT_SIZE)
    energy = spec @ fb.T
    return np.log(np.maximum(energy, 1e-10)).astype(np.float32)


def embed(ort, sess, feat):
    if feat.shape[0] < 9:
        feat = np.pad(feat, ((0, 9 - feat.shape[0]), (0, 0)), mode="edge")
    x = feat[None, :, :].astype(np.float32)
    out = sess.run(["last_hidden_state"], {"input_features": x})[0]
    v = out[0].astype(np.float64)
    n = np.linalg.norm(v)
    return (v / n).tolist() if n else v.tolist()


def cosine(a, b):
    return float(np.dot(a, b))


def cluster(embeddings, threshold):
    labels = []
    centroids = []
    for e in embeddings:
        best_i, best_s = -1, -1.0
        for i, c in enumerate(centroids):
            s = cosine(e, c)
            if s > best_s:
                best_i, best_s = i, s
        if best_i >= 0 and best_s >= threshold:
            labels.append(best_i)
            c = centroids[best_i]
            centroids[best_i] = [(x + y) / 2 for x, y in zip(c, e)]
            n = np.linalg.norm(centroids[best_i])
            centroids[best_i] = [x / n for x in centroids[best_i]] if n else centroids[best_i]
        else:
            centroids.append(list(e))
            labels.append(len(centroids) - 1)
    return labels


def main():
    import onnxruntime as ort

    wav, segments_json, model_path, threshold = (
        sys.argv[1], sys.argv[2], sys.argv[3], float(sys.argv[4])
    )
    pcm, sr = read_wav_mono16(wav)
    if sr != 16000:
        raise SystemExit(f"expected 16 kHz, got {sr}")
    feats = fbank(pcm, sr)
    segments = json.load(open(segments_json))
    sess = ort.InferenceSession(model_path, providers=["CPUExecutionProvider"])
    embs, out = [], []
    for seg in segments:
        # 16 kHz: 1 centisecond = 160 samples = 1 frame (10 ms hop)
        start_cs = int(round(float(seg["start"]) * 100))
        end_cs = int(round(float(seg["end"]) * 100))
        f0 = max(0, start_cs)
        f1 = max(f0 + 9, end_cs)
        e = embed(ort, sess, feats[f0:f1])
        embs.append(e)
        out.append({"index": seg.get("index", len(out)), "text": seg.get("text", "")})
    labels = cluster(embs, threshold)
    sims = []
    for i in range(len(embs)):
        for j in range(i + 1, len(embs)):
            sims.append(round(cosine(embs[i], embs[j]), 3))
    print(json.dumps({
        "segments": [{**out[i], "speaker": labels[i]} for i in range(len(out))],
        "pairwise_cosine": sims,
        "n_speakers": len(set(labels)),
    }, indent=2))


if __name__ == "__main__":
    main()
