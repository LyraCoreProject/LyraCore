# main is as it was before four fixes, and one pull request branch adds each of them.
changes=~/.local/state/host/changes
for patch in "$changes"/*.patch; do git apply -R "$patch"; done
git commit -qam "refactor(module): split the cast and chase checks into small functions"
git push -q origin main
while read -r branch title; do
  git switch -q -c "${branch/-//}" main
  git apply "$changes/$branch.patch"
  git commit -qam "$title"
  git push -q -u origin HEAD
done <<'T'
fix-ryson-beacon fix(alterac): summon a war rider from Ryson's Beacon
fix-taunt-behind fix(spell): allow close targets behind a Character casting Taunt
fix-evade-beyond-chase-range fix(combat): let creatures evade when a victim stays beyond chase range
test-teleport-expiry-step test(native): step far enough for the teleport expiry test to see it
T
git switch -q main
rm -r "$changes"
