#!/usr/bin/env bash
# Pass the release measure executable. FFMPEG may name a standalone decoder.
set -euo pipefail
measure=${1:?usage: check-loop.sh path/to/measure}
for codec in h264 hevc av1; do
  format=$codec
  if [[ $codec == av1 ]]; then format=obu; fi
  for mode in sdr hdr; do
    if [[ $codec$mode == h264hdr ]]; then continue; fi
    # Independently generate each half so this also catches process-dependent output.
    for _ in 1 2; do
      "$measure" "$codec" 642 362 59940 5000 "$mode"
    done | "${FFMPEG:-ffmpeg}" -v error -xerror -f "$format" -i - -fps_mode passthrough -f framemd5 - |
      awk '!/^#/ {n++; if (n<=16) first[n]=$NF; else if ($NF!=first[n-16]) bad=1}
           END {exit (bad || n!=32)}'
  done
done
