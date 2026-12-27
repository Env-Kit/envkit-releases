# 2. One engine crate with ordered folders

2026-12-23

**Decision.** `envkit-core` stays one crate. Its modules live in 13 folders with a fixed order, and a
folder may only use lower ones. `scripts/check-layers.mjs` enforces it, with a list of the old
exceptions that may only shrink.

**Why.** Most modules used each other in one large circle, so splitting them into crates was not
possible without rewriting them first. Folders and a check give the order now, and a crate can be cut
out later where that pays off.

**What we gave up.** The compiler does not enforce the order; the script does. It reads paths such as
`crate::sites::git`, so a link hidden behind a re-export can escape it.
