#!/bin/sh
# Stands in for ffmpeg on a server whose graphics card fails on a video: adds what decodes and
# what encodes (`card` or `processor`) to `runs` in the conversion folder (it is started in
# session-<id>/<rendition>/). It fails at once when the card is to encode; otherwise it writes
# no media and runs until it is killed.
decodes=processor
encodes=processor
for arg; do
    case "$arg" in
        -hwaccel) decodes=card ;;
        h264_vaapi) encodes=card ;;
    esac
done
echo "$decodes $encodes" >> ../../runs
[ "$encodes" = processor ] && exec sleep 86400
echo "Failed to create a VAAPI device" >&2
exit 1
