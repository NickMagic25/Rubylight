# Decoding benchmark

In Settings → App, turn on **Show debug settings**. Open **Debug → Decoding benchmark** while disconnected. Pick a size, refresh rate and bitrate, then choose **Start test**. Use **Custom** for other sizes and refresh rates. Enter even dimensions. Select a number with the remote or controller to open the keypad. The last choices stay until the app closes and do not change stream settings.

The test generates one short video at a time on the device. No PC, network or disk cache is involved. If memory is tight, try a smaller picture or a lower bitrate. HDR tests HEVC and AV1 in 10-bit BT.2020 PQ. This test only makes 8-bit H.264.

The decoders are tried in the order a stream uses, then software; the first that returns pictures of the clip is measured. After a one-second pause it runs at the requested rate for ten seconds, then as fast as possible for two seconds. Stop or leave the page to cancel. Each row gives the delivered and target rates, late and total pictures, maximum sustained rate, decode times, decoder and measured clip bitrate. The rate at the top is the requested bitrate. Hardware status can be unknown if the system does not report it.

- p50, p95 and p99 are the times within which 50%, 95% and 99% of pictures became available after submission. On Apple the endpoint is the VideoToolbox callback. Other systems can hand off a GPU picture before the chip finishes. These timings exclude presentation and network delay.
- Up to four pictures can overlap. A picture counts as late once if submission misses its scheduled time by over half a refresh or output takes longer than the usual median delay plus that allowance from the scheduled time.
- Smooth requires at least 99% of target fps and at most 1% late. Borderline requires at least 95% and at most 5% late. Below that, the decoder cannot keep up. These small allowances distinguish occasional scheduling jitter from repeated misses. A stable multi-frame pipeline can still be smooth. A picture that overtakes an earlier one counts from when both are ready.
- A recommendation requires a smooth result with at least 5% spare throughput. Among eligible codecs the best p95 must beat the next by at least 0.25 ms to avoid choosing on a near tie. Nothing is recommended when an eligible codec's clip missed the requested bitrate by over 10%, because the codecs then decoded different loads. Compare repeated runs under similar temperature and load.

**Copy results** exports just this run as JSON, without PC or account details. A session without clipboard support saves decoding-results.json in the config directory. The separate Latency benchmark keeps its existing device-results format.

On Android and Android TV the test uses the stream’s MediaCodec selection and low-latency options. It times output availability before rendering. Leaving the page, putting the app in the background or starting a stream cancels the run. When results appear, the remote focuses **Copy results** above the settings.

The screen stays awake during a run. Decoding runs at the thread priority a stream uses; clips are generated at normal priority. Finished results appear above the settings.
