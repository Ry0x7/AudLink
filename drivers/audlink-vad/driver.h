#pragma once
// AudLinkVAD -- shared declarations for the AudLink virtual-audio miniport.
// Format: fixed stereo 48 kHz 32-bit IEEE float. Render pins write into a
// per-endpoint lock-free ring; the matching loopback/capture pin reads the
// same ring, so apps that capture "AudLink Game (loopback)" hear exactly
// what was rendered to "AudLink Game".
#include <ntddk.h>
#include <portcls.h>
#include <ks.h>
#include <kcom.h>
#include "endpoints.h"

#define AUDLINK_CHANNELS        2
#define AUDLINK_SAMPLE_RATE     48000
#define AUDLINK_BITS            32
#define AUDLINK_FRAMES_PER_SEC  AUDLINK_SAMPLE_RATE
// Ring holds 200 ms of stereo float audio; power of two for mask indexing.
#define AUDLINK_RING_FRAMES     16384
#define AUDLINK_RING_MASK       (AUDLINK_RING_FRAMES - 1)

// Lock-free single-producer/single-consumer float ring (render -> capture).
struct FloatRing {
    volatile LONG writePos = 0; // frames written (monotonic)
    volatile LONG readPos = 0;  // frames read (monotonic)
    FLOAT samples[AUDLINK_RING_FRAMES * AUDLINK_CHANNELS] = {};

    // Render side: copy `frames` stereo frames in; drop oldest on overrun.
    void Push(const FLOAT* src, ULONG frames) {
        for (ULONG i = 0; i < frames; ++i) {
            const LONG idx = (writePos + static_cast<LONG>(i)) & AUDLINK_RING_MASK;
            samples[idx * AUDLINK_CHANNELS + 0] = src[i * AUDLINK_CHANNELS + 0];
            samples[idx * AUDLINK_CHANNELS + 1] = src[i * AUDLINK_CHANNELS + 1];
        }
        InterlockedExchangeAdd(&writePos, static_cast<LONG>(frames));
        if (writePos - readPos > AUDLINK_RING_FRAMES / 2) {
            InterlockedExchange(&readPos, writePos - AUDLINK_RING_FRAMES / 2);
        }
    }
    // Capture side: copy up to `frames` frames out; silence-fill the rest.
    ULONG Pop(FLOAT* dst, ULONG frames) {
        const LONG avail = writePos - readPos;
        const ULONG n = min(frames, static_cast<ULONG>(max(avail, 0L)));
        for (ULONG i = 0; i < n; ++i) {
            const LONG idx = (readPos + static_cast<LONG>(i)) & AUDLINK_RING_MASK;
            dst[i * AUDLINK_CHANNELS + 0] = samples[idx * AUDLINK_CHANNELS + 0];
            dst[i * AUDLINK_CHANNELS + 1] = samples[idx * AUDLINK_CHANNELS + 1];
        }
        for (ULONG i = n; i < frames; ++i) {
            dst[i * AUDLINK_CHANNELS + 0] = 0.0f;
            dst[i * AUDLINK_CHANNELS + 1] = 0.0f;
        }
        InterlockedExchangeAdd(&readPos, static_cast<LONG>(n));
        return n;
    }
};

struct EndpointState {
    FloatRing ring;          // render writes, loopback/capture reads
    volatile LONG capturedFrames = 0;
};
