# Rust build caching · 2026-11-30

Desktop CI caches the shared Cargo target directory by runner and Rust build inputs. It saves compiled artifacts after the build and smoke checks succeed, before the macOS workspace suite runs. Changes to cache inputs on main seed caches for future PRs.

The three-platform matrix and all existing check steps match main. Workflow lint passed. The [cold macOS job](https://github.com/zchen654/kithscope/actions/runs/46379369860/job/141714500877) and [passing warm macOS job](https://github.com/zchen654/kithscope/actions/runs/46379369860/job/141735319759) built the same commit, `d4f688b`, and each ran 982 tests successfully. Ubuntu and Windows also passed.

| macOS step | Cold | Warm |
| --- | ---: | ---: |
| Entire job, excluding queue time | 23m32s | 16m56s |
| TSX bundle verification | 7m50s | 2m49s |
| Compile workspace test binaries | 2m39s | 1m58s |
| Run the workspace suite | 9m48s | 9m21s |

The warm job was 6m36s shorter (28%). The 1.50 GB cache took 40s to save and 25s to restore on the passing warm run. An [earlier warm attempt](https://github.com/zchen654/kithscope/actions/runs/46379369860/job/141725670885) also hit the cache and reached the suite 3m28s sooner, then failed an existing fixture-worker test that passed in isolation and on the next run. Main cache seeding and reuse by a different PR remain unverified.
