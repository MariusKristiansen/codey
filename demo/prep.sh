#!/bin/sh
# Resets the demo folders before a take of the demo video (see script.md).
# ~/demo/breeze: the example weather app (demo/breeze/before) committed on main,
# on a fresh branch readable-card, with its rendered pictures in the ignored
# shots/ and mockups/; ~/demo/api, ~/demo/docs: small repos.
set -e
here=$(cd "$(dirname "$0")" && pwd)
demo=$HOME/demo

repo() {
    [ -d "$demo/$1/.git" ] || { mkdir -p "$demo/$1"; git -C "$demo/$1" init -q -b main; }
}
commit() {
    git -C "$demo/$1" add -A
    git -C "$demo/$1" -c user.name=demo -c user.email=demo@example.invalid commit -qm "$2" >/dev/null 2>&1 || true
    git -C "$demo/$1" reset -q --hard
    git -C "$demo/$1" clean -fdq
}

repo breeze
git -C "$demo/breeze" checkout -q -f main 2>/dev/null || true
git -C "$demo/breeze" branch -q -D readable-card 2>/dev/null || true
find "$demo/breeze" -mindepth 1 -maxdepth 1 ! -name .git -exec rm -rf {} +
cp -r "$here/breeze/before/." "$demo/breeze/"
commit breeze "Forecast card"
git -C "$demo/breeze" checkout -q -b readable-card
mkdir -p "$demo/breeze/shots" "$demo/breeze/mockups"
cp "$here"/breeze/shots/*.png "$demo/breeze/shots/"
cp "$here"/breeze/mockups/*.png "$demo/breeze/mockups/"

repo docs
mkdir -p "$demo/docs/guide"
printf '# Docs\n\nThe user guide, in Markdown.\n' > "$demo/docs/README.md"
printf '# Getting started\n\nInstall the tools, clone the repository and run the setup script.\nThen open the dashboard.\n\nSee [configuration](configuration.md) and [deploying](deploy.md).\n' > "$demo/docs/guide/getting-started.md"
printf '# Configuration\n\nSettings live in `config.toml`.\n' > "$demo/docs/guide/configuration.md"
commit docs "User guide"

repo api
mkdir -p "$demo/api/src"
printf '# api\n\nA tiny orders service. `python3 src/server.py`, then `curl localhost:8080/orders/1001`.\n' > "$demo/api/README.md"
[ -f "$demo/api/src/server.py" ] || printf 'print("orders service")\n' > "$demo/api/src/server.py"
commit api "Orders service"
echo "demo folders ready"
