# 4. The code moved here in one step, unchanged

2026-12-23

**Decision.** A script moved the shipped app from the old repository. It changes paths and nothing
else, and can run again on a newer version until the switch-over. Cleaning starts after that, one
folder at a time, each with its own review.

**Why.** The modules depend on each other, so half of them would not compile. Moving and cleaning in
one step would hide which of the two caused a bug.

**What we gave up.** The first version here still has long files and wrong-way links. They are
counted, and the counts go down.
