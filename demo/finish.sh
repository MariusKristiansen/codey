#!/bin/sh
# Builds the finished video from the recording: the title card (title/title.png)
# for a few seconds, a fade into the approved take (demo/final-take.mp4, or TAKE), a fade out at the end, and
# optionally background music under all of it, at a fixed volume (MUSIC_VOLUME,
# default 0.15), fading in and out.
# usage: demo/finish.sh [music-file] [output]   (default output demo/codey.mp4)
set -e
here=$(cd "$(dirname "$0")" && pwd)
music=$1
out=${2:-$here/codey.mp4}
video=${TAKE:-$here/final-take.mp4}
title=$here/title/title.png
hold=4 fade=1 tail=1.5
volume=${MUSIC_VOLUME:-0.15}
len=$(ffprobe -v error -show_entries format=duration -of csv=p=0 "$video")
size=$(ffprobe -v error -select_streams v -show_entries stream=width,height -of csv=s=x:p=0 "$video")
total=$(echo "$hold + $len" | bc)
fadeout=$(echo "$total - $tail" | bc)

pic="[0:v]scale=$size,format=yuv420p,setsar=1,fps=30[t];[1:v]format=yuv420p,setsar=1,fps=30[r];[t][r]xfade=transition=fade:duration=$fade:offset=$(echo "$hold - $fade" | bc),fade=t=out:st=$fadeout:d=$tail[v]"
voice="[1:a]adelay=${hold}s:all=1,apad,atrim=0:$total,afade=t=out:st=$fadeout:d=$tail[voice]"
if [ -n "$music" ]; then
    ffmpeg -loglevel error -y -loop 1 -t "$hold" -i "$title" -i "$video" -stream_loop -1 -i "$music" -filter_complex "$pic;$voice;
        [2:a]atrim=0:$total,volume=$volume,afade=t=in:d=2,afade=t=out:st=$(echo "$total - 3" | bc):d=3[m];
        [voice][m]amix=inputs=2:normalize=0[a]" \
        -map "[v]" -map "[a]" -c:v libx264 -preset veryfast -crf 18 -c:a aac -b:a 192k -movflags +faststart "$out"
else
    ffmpeg -loglevel error -y -loop 1 -t "$hold" -i "$title" -i "$video" -filter_complex "$pic;$voice" \
        -map "[v]" -map "[voice]" -c:v libx264 -preset veryfast -crf 18 -c:a aac -b:a 192k -movflags +faststart "$out"
fi
echo "wrote $out ($(printf '%.0f' "$total") s)"
