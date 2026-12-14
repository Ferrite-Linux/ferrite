#!/bin/sh
# publish.sh: push Ferrite to GitHub. The OS repo gets `main`; the compositor
# and toolkit mirrors get their folders' history (git subtree split).
set -e
cd "$(dirname "$0")"
git push origin main
for m in comp:ferrite-comp ui:ferrite-ui; do
    remote=${m%%:*}; crate=${m#*:}
    git subtree split -q --prefix="crates/$crate" -b "mirror/$crate"
    git push "$remote" "mirror/$crate:main"
done
