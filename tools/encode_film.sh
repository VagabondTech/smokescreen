#!/usr/bin/env bash
# Turns a film into the README's first clip: an animated AVIF, 1280 pixels
# wide, 30 frames a second.
#
#   tools/encode_film.sh film.mp4 docs/media/film.avif
#
# Why it isn't made as the other clips are (tools/encode_clips.sh):
# - A minute of film takes about 22 MB as WebP, and a sixth of that as AVIF.
#   Both play by themselves in a README; an .mp4 in the repository doesn't.
# - Safari works each frame out again from the last keyframe. With one every
#   150 frames it played at a third of the speed; with one every 15 it keeps up.
# - There's a keyframe wherever the picture changes at once, too: at the cuts
#   and where a blast goes off. Without it the first frames after are smeared.
# - The colours are labelled BT.709, in the limited range. macOS shows the full
#   range too dark in the shadows and too bright in the lights.
# - The encoder's other settings spend more on soft walls, sky and smoke, which
#   otherwise break up into patches of slightly different colour.
#
# QUALITY sets the quality (default 41; lower is better, and larger). Needs
# ffmpeg with SVT-AV1 (made with ffmpeg 9.0 and SVT-AV1 4.2). ffmpeg only warns
# about an encoder setting it doesn't know, and leaves it out: look out for that.
set -euo pipefail
export LC_ALL=C

film=${1:?usage: encode_film.sh <film> <out.avif>}
out=${2:?usage: encode_film.sh <film> <out.avif>}
quality=${QUALITY:-41}

changes=$(ffmpeg -v error -i "$film" -an \
    -vf "fps=30,scale=480:-2,select='gt(scene,0.12)',metadata=print:file=-" -f null - |
    sed -n 's/.*pts_time:\([0-9.]*\).*/\1/p' | paste -sd, -)

SVT_LOG=2 ffmpeg -y -v warning -i "$film" -an \
    -vf "fps=30,scale=1280:-2:flags=lanczos+accurate_rnd+full_chroma_int:out_color_matrix=bt709:out_range=tv,format=yuv420p10le,setparams=color_primaries=bt709:color_trc=bt709:colorspace=bt709:range=tv" \
    -c:v libsvtav1 -preset 4 -crf "$quality" -g 15 -force_key_frames "0${changes:+,$changes}" \
    -svtav1-params "tune=1:enable-tf=0:enable-qm=1:qm-min=8:chroma-qm-min=12:enable-variance-boost=1:variance-boost-strength=1:variance-octile=6" \
    -color_primaries bt709 -color_trc bt709 -colorspace bt709 -color_range tv \
    -loop 0 -f avif "$out"
echo "$out: $(($(wc -c < "$out") / 1024)) KB"
