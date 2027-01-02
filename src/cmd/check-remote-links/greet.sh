#!/bin/sh
# What sh_binary's wrapper gives a script: its resources, and the basic tools
sed "s/NAME/${NAME:-nobody}/" "$BUCK_DEFAULT_RUNTIME_RESOURCES/greet.txt"
