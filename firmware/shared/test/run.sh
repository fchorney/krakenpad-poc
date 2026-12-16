#!/bin/sh
# Build and run the host checks of firmware/shared/: panel_config.h as C (the
# panel's language) and as C++ (the master's), and the master's lights.h.
set -eu
here=$(cd "$(dirname "$0")" && pwd)
out=$(mktemp -d)
trap 'rm -rf "$out"' EXIT

cc  -std=c11   -Wall -Wextra -Werror -I"$here/.." "$here/test_panel_config.c" -o "$out/test_c"
c++ -std=c++17 -Wall -Wextra -Werror -I"$here/.." -x c++ "$here/test_panel_config.c" -o "$out/test_cpp"
c++ -std=c++17 -Wall -Wextra -Werror -I"$here/.." -x c++ "$here/test_lights.c" -o "$out/test_lights"

echo "C:";   "$out/test_c"
echo "C++:"; "$out/test_cpp"
"$out/test_lights"
