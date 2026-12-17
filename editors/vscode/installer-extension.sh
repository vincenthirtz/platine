#!/usr/bin/env bash
# Reconstruit l'extension VS Code de Platine à la version de package.json, l'installe dans
# VS Code et supprime les anciens .vsix.
#
# À la main :  bash editors/vscode/installer-extension.sh
# En hook Claude Code (PostToolUse) : reçoit l'appel d'outil en JSON sur l'entrée standard et
# ne fait rien si la commande n'était pas un `cargo install` de Platine.
set -euo pipefail

dir="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"

if [ "${1:-}" = "--hook" ]; then
    # L'appel d'outil brut (JSON) : il suffit d'y trouver la commande, sans le décoder.
    payload="$(cat)"
    case "$payload" in
        *"cargo install"*"--path"*) ;;
        *) exit 0 ;;
    esac
fi

cd "$dir"
version="$(node -p 'require("./package.json").version')"
out="platine-dj-$version.vsix"

node test-lib.js >/dev/null
npx --yes @vscode/vsce package --allow-missing-repository --skip-license -o "$out" >/dev/null
code --install-extension "$out" --force >/dev/null

removed=()
for f in platine-dj-*.vsix; do
    if [ "$f" != "$out" ]; then
        rm -f -- "$f"
        removed+=("$f")
    fi
done

msg="Extension VS Code $version reconstruite et installée ($out)"
if [ ${#removed[@]} -gt 0 ]; then
    msg="$msg ; supprimé : ${removed[*]}"
fi
if [ "${1:-}" = "--hook" ]; then
    node -e 'console.log(JSON.stringify({systemMessage: process.argv[1], hookSpecificOutput: {hookEventName: "PostToolUse", additionalContext: process.argv[1]}}))' "$msg"
else
    echo "$msg"
fi
