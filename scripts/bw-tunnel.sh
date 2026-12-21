# Source from launchers. The caller owns the SSH process and cleans it up on exit.
port=$(/usr/bin/python3 -c 'import socket;s=socket.socket();s.bind(("127.0.0.1",0));print(s.getsockname()[1])')
ssh -S none -N -oBatchMode=yes -oExitOnForwardFailure=yes -L "127.0.0.1:$port:127.0.0.1:8103" bw &
tunnel=$!
