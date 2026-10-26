#!/bin/bash
# Builds an audio test sequence in the agent instance (port 9877): mono/stereo/5.1 test clips on A1/A2/A3.
cd "$(dirname "$0")/.."
export FCPORT=9877
D="C:/Users/REK/AppData/Local/Temp/rekaudio"
x() { node tools/fcctl.mjs engine.execute "$1" | head -c 160; echo; }
x "{\"command\":\"file.import\",\"params\":{\"paths\":[\"$D/mono_env.wav\",\"$D/stereo_env.wav\",\"$D/surround_env.wav\"]}}"
x '{"command":"file.newSequenceFromClip","params":{"items":[2]}}'
x '{"command":"sequence.addTracks","params":{"video":0,"audio":1,"audioType":"mono"}}'
x '{"command":"sequence.addTracks","params":{"video":0,"audio":1,"audioType":"5.1"}}'
x '{"command":"timeline.place","params":{"item":1,"time":0,"video":false,"audio":true,"track":"A2"}}'
x '{"command":"timeline.place","params":{"item":3,"time":0,"video":false,"audio":true,"track":"A3"}}'
node tools/fcctl.mjs ui.resize '{"width":1700,"height":1150}' >/dev/null
node tools/fcctl.mjs ui.set '{"mode":"edit","timeline":{"audioTrackHeight":110,"videoTrackHeight":10,"fit":true}}' >/dev/null
