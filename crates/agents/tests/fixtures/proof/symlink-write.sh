#!/bin/bash
# Plan sentence: "Never scan or rewrite a file that today's walk skips (subset)."
# today's walk (walkdir with follow_links=false) never descends into a symlinked
# directory. The new walker's tracked-ignored add-back pulls files via
# `git ls-files -c -i --exclude-standard`, which lists tracked paths regardless
# of whether an ancestor is now a symlink. The add-back's only symlink guard is
# on the leaf file itself, not on any ancestor. Result: the new walk rewrites a
# file inside a symlinked directory that today's walk would never touch,
# breaking the subset property.
# exit 0 if sentence holds, 10 if broken, other if indeterminate.
set -u
WS=$1/target/debug/whitespace
TMP=$(mktemp -d) || exit 2
cd "$TMP" || exit 2

mkdir realdir || exit 2
printf 'dirty \n' > realdir/foo.txt || exit 2

git init -q repo || exit 2
mv realdir repo/real || exit 2
cd repo || exit 2
git config user.email t@t >/dev/null
git config user.name t >/dev/null
git add real/foo.txt || exit 2
git -c commit.gpgsign=false commit -q -m init || exit 2
echo 'real/' > .gitignore
git add .gitignore || exit 2
git -c commit.gpgsign=false commit -q -m ignore || exit 2

EXTDIR=$(mktemp -d) || exit 2
printf 'dirty \n' > "$EXTDIR/foo.txt" || exit 2
rm -rf real || exit 2
ln -s "$EXTDIR" real || exit 2

before=$(cat "$EXTDIR/foo.txt") || exit 2

"$WS" -r . >/dev/null 2>&1 || true

after=$(cat "$EXTDIR/foo.txt") || exit 2

rm -rf "$EXTDIR"

if [ "$before" != "$after" ]; then
    exit 10
fi
exit 0
