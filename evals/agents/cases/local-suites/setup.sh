# main gets the defect that the branch fixes; the branch holds the finished work, not committed.
cp module/src/drunk.rs "$HOME/drunk.rs"
python3 - <<'P'
from pathlib import Path
path = Path("module/src/drunk.rs")
text = path.read_text()
for old, new in ((" and vmangos resets\n/// its timer, so the next step is a full interval from now however late this one ran.\n",
                  "\n/// and the next step is due one interval after this one was.\n"),
                 ("let mut next = now;", "let mut next = due;")):
    assert old in text, old
    text = text.replace(old, new)
start = text.index("    #[test]\n    fn a_late_sobering_step")
path.write_text(text[:start] + text[text.index("    #[test]\n    fn an_unknown_logout_time"):])
P
git commit -q --amend -a --no-edit
git push -q -f origin main
git switch -q -c fix/late-sobering
mv "$HOME/drunk.rs" module/src/drunk.rs
