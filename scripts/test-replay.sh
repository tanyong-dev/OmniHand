#!/bin/bash
# Optional local regression with one white frame at t=1.500 s.
set -euo pipefail
cd "$(dirname "$0")/.."
export COPYFILE_DISABLE=1
command -v ffmpeg >/dev/null || { echo '需要带 libx264 的 ffmpeg' >&2; exit 1; }
mkdir -p target/swift-cache
source scripts/console-swift.sh
stage=$(mktemp -d "$PWD/target/replay.XXXXXX")
trap 'rm -rf "$stage"' EXIT
ffmpeg -loglevel error -y -f lavfi -i color=c=black:size=1280x720:rate=30 -vf "drawbox=color=white:t=fill:enable='eq(n,45)'" -frames:v 120 -pix_fmt yuv420p -c:v libx264 -preset fast -tune zerolatency -x264-params aud=1:keyint=30:bframes=0:repeat-headers=1 -f h264 "$stage/scale.h264"
swiftc "${flags[@]}" -D CHECK_PLAYBACK -parse-as-library platform/macos/{Assist,Channel,Console,ConsoleBridge,Devices,Discovery,Extensions,Performance,PreviewInput,Runner,SSH,Video,Tools}.swift tests/VideoTest.swift -o "$stage/video-test"
"$stage/video-test" "$stage/scale.h264" --flash
