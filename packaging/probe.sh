#!/bin/bash
# Only for the build machines: renders pictures of the interface and starts the real window once.
set -uo pipefail
case "$1" in /*) exe="$1" ;; *) exe="$PWD/$1" ;; esac; mkdir -p pictures; out="$PWD/pictures"; bad=0
shot() { # name size language steps
  local d; d=$(mktemp -d)
  NEVERHUSH_SIZE=$2 NEVERHUSH_DATA="$d" NEVERHUSH_DEMO="1 lang:$3 0.2 ${*:4} $out/$1.png 0.1 quit" "$exe" 2>&1 | tail -3
  [ -s "$out/$1.png" ] || { echo "picture $1 is missing"; bad=1; }
}
if [ "${2:-}" != real ]; then
shot list 1440x900 en sample 0.6
shot settings 1440x2300 de sample 0.4 settings 0.8
shot recap 1000x640 fr sample 0.4 recap 1.3
shot assistant 1000x640 es wizard:1 0.6
shot mini 380x128 en sample 0.4 mini 0.7
fi
echo "== real window"
data=$(mktemp -d /tmp/nh.XXXX)
photo() { if [ "$(uname)" = Darwin ]; then screencapture -x "$out/$1.png"; else import -window root "$out/$1.png"; fi; }
real() {
  NEVERHUSH_REAL=1 NEVERHUSH_DATA="$data" NEVERHUSH_DEMO="2 sample 5 mini 5 big 5 settings 1 report 9 quit" "$exe" & pid=$!
  sleep 5; photo real-big; sleep 5; photo real-mini; sleep 5; photo real-back
  # A second start must not open a second window.
  NEVERHUSH_REAL=1 NEVERHUSH_DATA="$data" "$exe"; echo "second start exits with $?"
  for i in 1 2 3 4 5 6 7 8; do
    sleep 1
    if [ "$(uname)" = Darwin ]; then pbpaste > /tmp/report; else timeout 3 xclip -o -selection clipboard > /tmp/report; fi
    [ -s /tmp/report ] && break
  done
  echo "== report"; cat /tmp/report; grep -q Neverhush /tmp/report || { echo "report is missing"; bad=1; }
  wait $pid; code=$?; echo "real window exits with $code"; [ $code = 0 ] || bad=1
}
if [ "$(uname)" = Linux ] && [ "${2:-}" != real ]; then
  # Small like on old laptops: the window has to adapt.
  xvfb-run -a -s "-screen 0 1366x768x24" bash "$0" "$exe" real || bad=1
else
  if [ "$(uname)" = Linux ]; then openbox & sleep 1; fi
  real
fi
ls -la "$data"; exit $bad
