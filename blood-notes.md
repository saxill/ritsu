# What we learned from Blood

Read on 29 December 2026: the [video](https://www.youtube.com/watch?v=G6-JmMAQoec) (full transcript), and from the [repository](https://github.com/anomalyco/blood) the README, security policy, agent skill, compiler overview, benchmark docs and the guides on language, ownership, memory defaults, speed, effects, concurrency, bytes, testing and traps. The UI, packages, FFI and style guides were not read, and the compiler source was only listed. Nothing was run: Blood's Mac release needs Apple Silicon and this Mac is Intel.

## The video

Its point: Blood is a good language, but not "20x faster". Blood and Rust both turn code into machine code through LLVM, so the results run at about the same speed. The big gains come from AI rewriting old, badly designed projects, and the same rewrite in Rust would gain about as much. In the author's own test, a game rewritten in both, each won some cases and Rust won many.

## How Blood handles memory

- Every value has **one owner** and is freed right after its last use. No garbage collector, no hidden counting.
- Passing a value to a function lends it. Changing it needs `mut`, giving it away needs `move`, and a second copy needs `.clone()`.
- The compiler works out what each borrowed value points into, so nobody writes Rust's lifetimes.
- It still allocates memory. It makes that cheaper: text up to 23 bytes needs no allocation, and each thread reuses small freed blocks.

## What that costs

- Sixteen ownership rules to learn, and functions that capture values can't be stored.
- The checker is about 2.7 MB of source in 74 files, without tests.
- Blood's own security page says it still accepts some unsafe programs.

## Speed: what is actually published

- Blood publishes no run-time speed numbers against Rust. Its WebAssembly page says they are left out until measured again.
- Users have reported slow spots: adding non-ASCII letters to text 5.7x slower than Rust (issue 11293), and the normal integer sort 14x slower than Blood's own fast sort (issue 959, an older version). These are their measurements, not ours.

## Other ideas worth having

- Tests can swap the real file system, clock or network for a fake one.
- Results of unchanged checks and tests are reused, so a small edit is checked quickly.
- Its own quick code generator for development builds, and LLVM for release builds.
- A tool that reports how many allocations and copies a program makes.
- A "write this, not that" table in the agent skill file.
