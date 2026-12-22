#!/bin/sh
# In place of logind: one user at the screen of a guest that has no desktop. The service of the package has to find him.
set -eu
for word; do
    case "$word" in
        list-sessions) echo '1 4001 rdseat seat0' ;;
        --property=User) echo User=4001 ;;
        --property=Name) echo Name=rdseat ;;
        --property=Seat) echo Seat=seat0 ;;
        --property=State) echo State=active ;;
        --property=Type) echo Type=x11 ;;
        --property=Display) echo Display=:0 ;;
        --property=Scope) echo Scope=session-1.scope ;;
        --property=VTNr) echo VTNr=7 ;;
        --no-pager|--no-legend|show-session|--|1) ;;
        *) echo "loginctl of the test: unexpected: $*" >&2; exit 64 ;;
    esac
done
