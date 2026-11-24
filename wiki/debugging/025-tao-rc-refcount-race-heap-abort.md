# 025 — glibc heap aborts in the UI process: tao's `Rc` cloned off the main thread — PATCHED (vendored tao)

**Status: PATCHED, awaiting Anton's live gate (2026-11-24).** The patch is a vendored tao 0.35.3 with
one change: `EventLoopWindowTarget::windows` is an `Arc`, not an `Rc` (`vendor/tao`, wired by
`[patch.crates-io]` in the root `Cargo.toml`). Drop the patch once upstream ships the fix
(tauri-apps/tauri#16639).

## Symptom

On 2026-11-24 the app aborted six times during a large SP submission batch (many job status events).
Every crash was SIGABRT from glibc `malloc_printerr`, on the GTK main thread:
- `corrupted double-linked list` (cores 46651, 79603);
- `malloc_consolidate(): unaligned fastbin chunk` (5735);
- `malloc(): smallbin double linked list corrupted` (134930).

Upgrading WebKitGTK 2.52.3 → 2.52.6 did not help: crash #6 (134930) happened on 2.52.6. Each time,
the detection site was just the next allocation of the same size class. In 134930 it was
`g_object_new` inside `webkit_uri_scheme_request_finish_with_response`, reached from a synchronous
command (`get_sidecar_status`) answered inline from wry's URI-scheme callback.

## Evidence

- **The same defect in every core.** A **free** glibc chunk of size class **0x50** (user requests of
  57–72 bytes) has its first 8 bytes **incremented after it was freed**:
  - 46651: `fd …86b0 → …86b6` (+6);
  - 79603: `…2710 → …2712` (+2);
  - 134930: `…aea0 → …aea6` (+6).

  A small increment at offset 0 is a counter write through a dangling pointer, not an overflow.
- **The dangling pointer is tao's `windows` Rc.** In 134930, the live `tao::EventLoop` on the main
  thread's stack (`run_return`, `self.window_target.p.windows`) points to **`0x5681da521f40`**. That
  is exactly the user pointer of the corrupted free chunk. An `RcBox<RefCell<HashSet<WindowId>>>` is
  72 bytes: `strong` 8 + `weak` 8 + `RefCell` flag 8 + hashbrown table 32 + `RandomState` 16. That is
  the 0x50 class, and `strong` sits at offset 0, the incremented word.
- **The mechanism.** tauri-runtime-wry 2.11.4 keeps `window_target: EventLoopWindowTarget` inside
  `DispatcherMainThreadContext`. It derives `Clone` and has `unsafe impl Send` ("only used on the main
  thread"). That struct is inside `Context`, which every `AppHandle`, `Window` and `Webview` clone
  copies, on whatever thread clones it: command handlers, `emit` from the poller and the local
  backend, MCP ticks. Each copy is a **non-atomic** `Rc` increment or decrement racing with the main
  thread. A lost update drops `strong` to 0 too early, so the box is freed while the event loop still
  holds it. Its chunk is then reused and freed again, and the next clone or drop writes +1/−1 into
  whatever occupies the chunk: a live object (silent damage) or a free chunk's `fd` (the abort). A
  burst of events means many off-thread clones, which is why the aborts clustered during the SP batch.
- **Earlier misattribution (corrected).** The first analysis named the freed object a 72-byte
  GObject (`WebKitWebResource`/`GCancellable`) and blamed WebKit. The chunk *contents* do show a freed
  GObject, but that is only the chunk's **last legitimate occupant**. The writer is the stale `Rc`,
  which writes into whatever sits there. Upgrading WebKit could not and did not fix it.

## Negative control (the mechanism, isolated)

A standalone program clones a struct holding `Rc<RefCell<HashSet<u32>>>` under `unsafe impl Send`,
the same shape as above: 4 threads plus main, 2M clone/drop pairs each.
- `Rc`: **3/3 runs abort** with `tcache_thread_shutdown(): unaligned tcache chunk detected`, the same
  glibc heap-corruption class.
- `Arc`: **3/3 runs** end with `strong_count == 1`.

The page-guard allocator run (uaftrap, a ~31-minute event flood) did not reproduce the race in the
app. "Not reproduced" in that run is therefore not evidence of absence. The core evidence above is
what settles the cause.

## Fix

`vendor/tao/src/platform_impl/linux/event_loop.rs`: `windows: Rc<…>` becomes `Arc<…>` (field and
constructor). Only the reference count needs to be atomic. The set itself is touched only in
`Window::new` (`borrow_mut().insert`, two sites in `window.rs`), on the main thread. The other fields
of `EventLoopWindowTarget` are already safe to clone anywhere:
- `gdk::Display` and `gtk::Application` use atomic GObject refcounts;
- the `glib` and `crossbeam` senders are `Arc`-backed.

Upstream status (checked 2026-11-24): tao **0.37.3** and tauri-runtime-wry **2.12.5** (the latest
releases) still have the `Rc` and still clone the target into `Context`. So a version bump does not
fix it; the vendored patch is the fix until upstream releases one.

## Not the cause (ruled out on the way)

- OrcaStudio's own `unsafe`: kill/killpg/fcntl/flock/statvfs only, nothing frees memory.
- wry's custom-protocol responder: it finishes the request on the main thread via
  `MainContext::invoke`, inline when already there. It is legal to finish inside the callback.
- The bundled SQLite exporting `sqlite3_*` to WebKit: a real oddity, but not shown to corrupt memory.
