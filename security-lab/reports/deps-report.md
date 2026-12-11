# 依赖漏洞扫描

- 命中 85 条原始记录，归并后 **72 个漏洞**
- 涉及 **25 个包版本**

## cookie 0.18.2 (crates.io)
- CVE-2026-140014 · CVSS:3.1 · cookie: Private cookie nonces can repeat in processes that fork · CVE-2026-140014, GHSA-8wcq-xq25-7fhm, RUSTSEC-2026-0594

## ctutils 0.4.2 (crates.io)
- RUSTSEC-2026-0385 · 未标注 · Non-constant-time mask generation and `u128` comparisons · RUSTSEC-2026-0385

## curve25519-dalek 4.1.3 (crates.io)
- RUSTSEC-2026-0620 · 未标注 · Scalar Multiplication Arithmetic Bug in AVX-512 Backend · RUSTSEC-2026-0620

## curve25519-dalek 5.0.0 (crates.io)
- RUSTSEC-2026-0620 · 未标注 · Scalar Multiplication Arithmetic Bug in AVX-512 Backend · RUSTSEC-2026-0620

## glib 0.18.5 (crates.io)
- GHSA-wrw7-89jp-8q8g · CVSS:4.0 · Unsoundness in `Iterator` and `DoubleEndedIterator` impls for `glib::VariantStrIter` · GHSA-wrw7-89jp-8q8g, RUSTSEC-2024-0429

## heapless 0.7.17 (crates.io)
- RUSTSEC-2026-0574 · 未标注 · `FindMutView::pop` after mutating the value would lead to a use after free · RUSTSEC-2026-0574
- RUSTSEC-2026-0575 · 未标注 · `Spsc::peek` used `Relaxed` ordering where it should have use `Acquire` · RUSTSEC-2026-0575
- RUSTSEC-2026-0576 · 未标注 · `IndexMap::truncate` could lead to an inconsistent state · RUSTSEC-2026-0576
- RUSTSEC-2026-0577 · 未标注 · Panicking `Drop` implementation could lead to UB · RUSTSEC-2026-0577
- RUSTSEC-2026-0578 · 未标注 · `SortedLinkedList::zeroize` lead to an inconsistent state · RUSTSEC-2026-0578
- RUSTSEC-2026-0579 · 未标注 · The `Deque` implementation from `TryFrom` was wrong when the `Deque` ended up full · RUSTSEC-2026-0579
- RUSTSEC-2026-0580 · 未标注 · The treiber stack implementation in heapless had a race condition · RUSTSEC-2026-0580
- RUSTSEC-2026-0581 · 未标注 · `Deque::make_contiguous` could lead to broken invariants · RUSTSEC-2026-0581
- RUSTSEC-2026-0582 · 未标注 · On maps of `u16::MAX` elements, `IndexMap::insert` could lead to a broken invariant · RUSTSEC-2026-0582

## libsqlite3-sys 0.28.0 (crates.io)
- BIT-sqlite-2026-119375 · CVSS:4.0 · `libsqlite3-sys` via C SQLite CVE-2026-119375 · BIT-sqlite-2026-119375, CVE-2026-119375, GHSA-72w2-rjgg-q729, RUSTSEC-2026-0459, RUSTSEC-2026-0502

## rustix 1.1.4 (crates.io)
- GHSA-jh2m-fhpj-3vr7 · 未标注 · xattr functions mark unwritten bytes as initialized when given a zero-length buffer · GHSA-jh2m-fhpj-3vr7, RUSTSEC-2026-0486

## rustls 0.23.45 (crates.io)
- CVE-2026-123609 · CVSS:3.1 · Rustls: Session Debug formatting exposes TLS master secrets and resumption PSKs · CVE-2026-123609, GHSA-c8m5-c952-6cm4, RUSTSEC-2026-0346
- CVE-2026-123610 · CVSS:3.1 · Rustls: Brotli certificate decompression can allocate an attacker-controlled amount of memory up to 1 GiB before authentication. · CVE-2026-123610, GHSA-h2v8-394m-p7vv, RUSTSEC-2026-0348
- CVE-2026-123611 · CVSS:3.1 · rustls: An unauthenticated ServerHello poisons the per-name key-exchange record, so later ClientHellos carry only a classical X25519 share · CVE-2026-123611, GHSA-w44r-93j7-qv28, RUSTSEC-2026-0349
- CVE-2026-123612 · CVSS:3.1 · rustls: ECH rejection can expose buffered application data to authenticated outer server before `ech_required` alert · CVE-2026-123612, GHSA-vp88-798v-h67f, RUSTSEC-2026-0347

## rustls-webpki 0.103.15 (crates.io)
- BIT-golang-2026-111943 · 未标注 · Certificate verification may accept distrusted intermediates · BIT-golang-2026-111943, CVE-2026-111943, GO-2026-6809, RUSTSEC-2026-0381, RUSTSEC-2026-0382, RUSTSEC-2026-0383

## serde_json 1.0.151 (crates.io)
- RUSTSEC-2026-0649 · 未标注 · Deserializing RawValue from Map skips JSON validation · RUSTSEC-2026-0649
- RUSTSEC-2026-0650 · 未标注 · Parsing Value from untrusted input can overflow stack · RUSTSEC-2026-0650
- RUSTSEC-2026-0659 · 未标注 · Deserialization of `bool` in a map key can produce non-UTF-8 error message · RUSTSEC-2026-0659

## tokio 1.53.1 (crates.io)
- RUSTSEC-2026-0386 · 未标注 · `AsyncFd::new` and related constructors violate I/O safety · RUSTSEC-2026-0386

## url 2.5.8 (crates.io)
- GHSA-hrj5-67jp-wqp9 · 未标注 · Stack overflow in `Url::origin()` on nested `blob:` URLs · GHSA-hrj5-67jp-wqp9, RUSTSEC-2026-0592

## wasmtime 50.0.3 (crates.io)
- GHSA-2r66-xccj-ch65 · CVSS:4.0 · Guest-triggered host abort from component-model async internal errors · GHSA-2r66-xccj-ch65, RUSTSEC-2026-0644
- GHSA-2w65-gj86-pqc2 · CVSS:3.1 · Wasm bulk memory operations (`memory.copy`, `memory.fill`) lack Spectre guards · GHSA-2w65-gj86-pqc2, RUSTSEC-2026-0639
- GHSA-3w86-2w25-m799 · CVSS:4.0 · Call hook error in table.grow: null in non-nullable table segfaults host · GHSA-3w86-2w25-m799, RUSTSEC-2026-0636
- GHSA-5465-gf7f-ghgp · CVSS:3.1 · Invalid roots returned from struct/array downcasts on `OwnedRooted`/`ManuallyRooted` · GHSA-5465-gf7f-ghgp, RUSTSEC-2026-0640
- GHSA-5gh2-8r5m-vwxm · CVSS:3.1 · Panic from reusing subtask id from canceled task · GHSA-5gh2-8r5m-vwxm, RUSTSEC-2026-0647
- GHSA-68w3-gjjh-vrrc · CVSS:4.0 · Guest can panic host after a host resource destructor swallows a trap · GHSA-68w3-gjjh-vrrc, RUSTSEC-2026-0643
- GHSA-6f38-8qp3-g7gf · CVSS:3.1 · Stale stack limit on cross-thread re-entry allows guest to overflow stack · GHSA-6f38-8qp3-g7gf, RUSTSEC-2026-0642
- GHSA-6gh3-x826-qmwh · CVSS:4.0 · Component self-instantiation with resources may lead to runtime panics · GHSA-6gh3-x826-qmwh, RUSTSEC-2026-0646
- GHSA-f3r3-8j58-f227 · CVSS:4.0 · Incorrect state on partial writes and cancellation can lead to a host-side panic · GHSA-f3r3-8j58-f227, RUSTSEC-2026-0635
- GHSA-fc7q-w4mv-833p · CVSS:4.0 · Lists of zero-sized types consume no hostcall fuel; guest can stall host · GHSA-fc7q-w4mv-833p, RUSTSEC-2026-0648
- GHSA-grwg-pjfq-cww7 · CVSS:3.1 · Cranelift spillslot offsets wrap for very large function frames · GHSA-grwg-pjfq-cww7, RUSTSEC-2026-0634
- GHSA-m52w-cccm-qw7c · CVSS:4.0 · Memory corruption when a non-exported module from a component is instantiated · GHSA-m52w-cccm-qw7c, RUSTSEC-2026-0633
- GHSA-pv4f-cfmc-gph7 · CVSS:3.1 · Fuel amplification: Cranelift LICM can cause execution time superlinear in fuel use · GHSA-pv4f-cfmc-gph7, RUSTSEC-2026-0638
- GHSA-wpp4-fx5c-2pjv · CVSS:3.1 · Cranelift: various jump offsets could overflow at extreme ends of ranges. · GHSA-wpp4-fx5c-2pjv, RUSTSEC-2026-0637
- GHSA-ww46-ggg6-p7m4 · CVSS:4.0 · Stale exit FP in resource.drop lets guest segfault host via call hooks · GHSA-ww46-ggg6-p7m4, RUSTSEC-2026-0641

## webpki-root-certs 1.0.9 (crates.io)
- BIT-golang-2026-111943 · 未标注 · Certificate verification may accept distrusted intermediates · BIT-golang-2026-111943, CVE-2026-111943, GO-2026-6809, RUSTSEC-2026-0381, RUSTSEC-2026-0382, RUSTSEC-2026-0383

## webpki-roots 1.0.9 (crates.io)
- BIT-golang-2026-111943 · 未标注 · Certificate verification may accept distrusted intermediates · BIT-golang-2026-111943, CVE-2026-111943, GO-2026-6809, RUSTSEC-2026-0381, RUSTSEC-2026-0382, RUSTSEC-2026-0383

## zip 2.4.2 (crates.io)
- CVE-2026-115905 · CVSS:4.0 · zip: Critical Parser Differential & Security Control Bypass via Dual-Header Inconsistencies (Zip Cloaking) Leading to Arbitrary File Overwrite & RCE · CVE-2026-115905, GHSA-m665-v7pm-7grj, RUSTSEC-2026-0548
- CVE-2026-115906 · CVSS:3.1 · zip: AES Entry HMAC Authentication Bypass on Premature EOF · CVE-2026-115906, GHSA-8hxf-qr8p-62x4, RUSTSEC-2026-0545
- CVE-2026-115909 · CVSS:3.1 · zip: Unbounded Symlink-Target Handling Can Abort Or Exhaust Memory During Extraction · CVE-2026-115909, GHSA-q7v9-x93c-xqv3, RUSTSEC-2026-0429
- GHSA-4684-h2q9-2vcp · CVSS:3.1 · ZipStreamReader::extract() and ZipArchive::extract() apply Unix permissions through symlinks without confining the target · GHSA-4684-h2q9-2vcp, RUSTSEC-2026-0369
- GHSA-4v9h-p7m9-rh26 · 未标注 · zip: `ZipArchive::extract` creates symbolic links whose attacker-controlled targets are outside the destination directory · GHSA-4v9h-p7m9-rh26, RUSTSEC-2026-0368
- GHSA-vv5m-jxxh-4627 · CVSS:3.1 ·  Insecure Preservation of SUID/SGID Bits during ZIP Extraction Leading to Potential Privilege Escalation · GHSA-vv5m-jxxh-4627, RUSTSEC-2026-0367

## zstd 0.13.3 (crates.io)
- RUSTSEC-2026-0391 · 未标注 · Data from an abandoned stream leaks into the next stream on a reused context · RUSTSEC-2026-0391

## zstd-safe 7.2.4 (crates.io)
- RUSTSEC-2026-0395 · 未标注 · Use-after-free with `CParameter::StableInBuffer` · RUSTSEC-2026-0395
- RUSTSEC-2026-0396 · 未标注 · `Seekable` reads a NULL or out-of-bounds seek table · RUSTSEC-2026-0396
- RUSTSEC-2026-0397 · 未标注 · `OutBuffer::around_pos` exposes uninitialized memory · RUSTSEC-2026-0397
- RUSTSEC-2026-0398 · 未标注 · `Seekable::decompress` sets a `Vec` length beyond its capacity for offsets past the end · RUSTSEC-2026-0398
- RUSTSEC-2026-0399 · 未标注 · Use-after-free through `init_using_cdict` and `init_using_ddict` · RUSTSEC-2026-0399
- RUSTSEC-2026-0400 · 未标注 · Use-after-free of a dictionary after a one-shot call on a context with an open stream · RUSTSEC-2026-0400
- RUSTSEC-2026-0401 · 未标注 · Out-of-bounds read in `train_from_buffer` when sample sizes overflow · RUSTSEC-2026-0401
- RUSTSEC-2026-0402 · 未标注 · Heap buffer overflow in `CCtx::try_clone` on a multithreaded context · RUSTSEC-2026-0402
- RUSTSEC-2026-0403 · 未标注 · Uninitialized memory exposed when streaming decompression of a legacy frame fails · RUSTSEC-2026-0403
- RUSTSEC-2026-0404 · 未标注 · Double free in `DCtx::try_clone` · RUSTSEC-2026-0404
- RUSTSEC-2026-0405 · 未标注 · Out-of-bounds read with an out-of-range `InBuffer::pos` · RUSTSEC-2026-0405
- RUSTSEC-2026-0406 · 未标注 · Use-after-free when changing a multithreaded context with an unfinished frame · RUSTSEC-2026-0406

## zstd-sys 2.0.16+zstd.1.5.7 (crates.io)
- RUSTSEC-2026-0410 · 未标注 · WebAssembly allocator shim corrupts memory on allocation failure · RUSTSEC-2026-0410

## esbuild 0.21.5 (npm)
- GHSA-67mh-4wv8-2f99 · CVSS:3.1 · esbuild enables any website to send any requests to the development server and read the response · GHSA-67mh-4wv8-2f99

## i18next 23.16.8 (npm)
- CVE-2026-63402 · CVSS:3.1 · i18next deepExtend recurses into inherited built-ins, allowing corruption of shared built-in objects (DoS) · CVE-2026-63402, GHSA-6jcc-5g8w-32mx

## postcss-selector-parser 6.1.4 (npm)
- CVE-2026-104844 · CVSS:3.1 · PostCSS: Quadratic complexity in flat selector parsing allows CPU exhaustion · CVE-2026-104844, GHSA-rj75-hqrm-r3gf

## source-map-js 1.2.1 (npm)
- CVE-2026-93749 · CVSS:3.1 · source-map-js allows event-loop denial of service through indexed source-map section offsets · CVE-2026-93749, GHSA-68fv-2mgg-jv7q

## vite 5.4.21 (npm)
- CVE-2026-112942 · CVSS:4.0 · launch-editor: `fs.existsSync()` existence check can be bypassed on Windows · CVE-2026-112942, GHSA-587h-7wmj-h5pm
- CVE-2026-112943 · CVSS:4.0 · launch-editor: escapeCmdArgs() omits % escaping on Windows · CVE-2026-112943, GHSA-698v-4r3x-3vcv
- CVE-2026-112944 · CVSS:4.0 · launch-editor: Editor CLI flag misinterpretation causing arbitrary command execution for some editors · CVE-2026-112944, GHSA-r825-w8mm-5pxw
- CVE-2026-112945 · CVSS:4.0 · Vite: Cross origin script execution through Vite custom middleware · CVE-2026-112945, GHSA-9jrq-w75r-8gcw
- CVE-2026-112946 · CVSS:4.0 · Vite: Files outside `server.fs.allow` could be served when project paths match system paths on non-Windows machine · CVE-2026-112946, GHSA-rq7h-c2jc-7f22
- CVE-2026-39365 · CVSS:4.0 · Vite Vulnerable to Path Traversal in Optimized Deps `.map` Handling · CVE-2026-39365, GHSA-4w7w-66w2-5vf9
- CVE-2026-53571 · CVSS:4.0 · vite: `server.fs.deny` bypass on Windows alternate paths · CVE-2026-53571, GHSA-fx2h-pf6j-xcff
- CVE-2026-53632 · CVSS:4.0 · launch-editor: NTLMv2 hash disclosure via UNC path handling on Windows · CVE-2026-53632, GHSA-v6wh-96g9-6wx3
