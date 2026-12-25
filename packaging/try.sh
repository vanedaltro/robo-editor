#!/bin/sh
# Tries an installed terminal app: makes a project, checks it and simulates it.
#
#   packaging/try.sh SOLDER_CLI FOLDER
set -eu
cli=$1 robot=$2/robot
"$cli" --version
"$cli" new "$robot" --template motor-speed
"$cli" check "$robot"
"$cli" simulate "$robot" --seconds 3 | tail -n 5
