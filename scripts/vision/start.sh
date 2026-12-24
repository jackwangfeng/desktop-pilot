#!/bin/bash
set -eu
cd "$HOME/desktop-pilot-live"
export CUDA_VISIBLE_DEVICES=0 HF_HUB_OFFLINE=1 OMP_NUM_THREADS=4
for m in "$@";do
 case "$m" in joy|mini|joyact|miniact);; *)exit 1;;esac
 if [ ! -S "$m.sock" ];then
 nohup "${m%act}-venv/bin/python" -u worker.py "$m" </dev/null >"$m.log" 2>&1 &
 echo $! >"$m.pid"
 fi
done
