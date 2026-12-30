#!/bin/sh
# Which iOS the simulator is to have: the newest that is here. Macs with Intel take more than 20 minutes to
# start one of 26 for the first time, and 3 for one of 18.
[ "$(uname -m)" = x86_64 ] && most=18 || most=99
xcrun simctl list -j runtimes | python3 -c "
import json, sys
all = [r for r in json.load(sys.stdin)['runtimes'] if r['isAvailable'] and r['platform'] == 'iOS']
print([r['identifier'] for r in all if int(r['version'].split('.')[0]) <= $most][-1])"
