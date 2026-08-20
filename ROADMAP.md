# discoteka — V1 roadmap

Mission: manage a library of music given music in different formats and
library entries from different sources.

Snapshot taken 2026-08-20 by reading the actual code and git state across
both `master` and the unmerged `worktree-m3u-playlists` branch — not from
memory of prior sessions. Re-verify against `git log` before trusting this
if it's been a while.

## 0. Do this first: reconcile the split branches

This is the most urgent item and blocks almost everything else below.

- `master` (HEAD `2a8a98e`) has **uncommitted, in-progress work** wiring the
  Library tab (Artists/Albums/Tracks browsing) to real SQL data: new
  `artist_summary`/`album_summary`/`track_summary` views in
  `src/db/schema.rs`, matching query functions in `src/db/mod.rs`, and
  click-driven selection state in `src/main.rs` + `ui/app-window.slint`.
  It is **not committed anywhere** — it only exists in the working tree of
  whichever checkout was open when this was written. `cargo test` passes
  (22 tests) against it as of this snapshot.
- The separate `worktree-m3u-playlists` branch (2 commits ahead of
  `master`: `7a55f98`, `1a81b4b`) independently implements **the same
  Library-tab wiring** *and* the full M3U playlist feature (`playlist`
  table, `src/playlist/mod.rs`, playlist UI tab, `rfd` file dialogs). It
  adds `rfd` to `Cargo.toml`, which `master` doesn't have yet.
- These two implementations of Library-tab wiring were built independently
  by different sessions and will very likely conflict on
  `src/db/schema.rs`, `src/db/mod.rs`, `src/main.rs`, and
  `ui/app-window.slint`.

**To-do:** pick one Library-tab implementation as canonical (the
`worktree-m3u-playlists` one is further along, since it also has playlists
working end-to-end), commit or discard master's uncommitted copy
accordingly, then merge `worktree-m3u-playlists` into `master`. Until this
happens, `master` alone has no playlist feature at all — the Playlists tab
on `master` is just a "coming soon" placeholder.

## 1. Feature checklist toward a usable V1

### Library ingestion — done
- [x] Recursive directory scan of local audio files (`mp3`, `flac`, `m4a`,
      `m4p`, `aac`, `ogg`, `wav`, `aiff`, `ape`, `wv`) via `jwalk`, tag
      extraction via `lofty` (`src/library/mod.rs`)
- [x] Apple Music CSV export parsing, tolerant of multiple export-vintage
      column headers (`src/import/mod.rs`)
- [x] Cross-source matching: exact MusicBrainz Recording ID / ISRC match,
      fuzzy artist+title+album fallback with a duration sanity gate
      (`src/dedup/mod.rs`)
- [x] Schema supports many `file_source` rows (formats) per canonical
      `track`, and multiple import sources per track

### Library ingestion — not done
- [ ] **Wire the Apple Music import into the UI.** `import::import_apple_music_csv`
      exists and is tested but nothing calls it outside tests — no file
      picker, no menu item, no button.
- [ ] **Surface pending fuzzy matches for review.** `match_candidate` rows
      with `status = 'pending'` are written by `dedup::run_matching` but
      never read by anything except tests. There's no UI to confirm/reject
      an ambiguous match, so fuzzy candidates currently sit inert forever.
      *Architecture decision:* is manual review in scope for V1, or should
      V1 just auto-link the top fuzzy candidate above some higher-confidence
      threshold and skip the review queue entirely?
- [ ] **Rescanning.** The library is only ever scanned once, at startup.
      No manual "rescan" trigger, no filesystem watcher, no way to pick up
      new/changed/deleted files without restarting the app.
- [ ] **Background scanning.** `library::scan` and `dedup::run_matching`
      run synchronously before `ui.run()` — the window doesn't appear until
      both finish. On the user's real ~5,800-file library this reportedly
      takes long enough to look like a hang. Needs a worker thread +
      `slint::invoke_from_event_loop`/`Weak` per Slint's threading
      convention.
- [ ] **Dedup performance.** `fuzzy_candidates` re-queries and
      re-deserializes the *entire* `track` table for every unmatched
      source — O(n²). Cache the track list once per `run_matching` pass.
- [ ] **`tokio` is an unused dependency.** It's declared in `Cargo.toml`
      with `rt-multi-thread`/`macros` features but nothing in `src/`
      references it. Either it's meant to back the background-scan work
      above and hasn't been wired up yet, or it should be removed —
      resolve one way or the other rather than leaving a dead dependency.
- [ ] **Multiple / configurable library folders.** Today the scan root is
      `DISCOTEKA_MUSIC_DIR` or the OS-default Music folder, decided once at
      startup with no in-app settings surface. Decide: single
      user-configurable root, or multiple watched folders?

### Library browsing UI
- [ ] Land whichever Library-tab implementation wins the branch
      reconciliation in §0 as the one true version.
- [ ] **Genre browsing is not implemented.** `library-nav` in
      `app-window.slint` lists "Genres" as a nav option, but there's no
      `genre_summary` view or query function backing it — clicking it (if
      it's even clickable) would do nothing. `track.genre` is captured at
      scan time, so the data exists; only the browse query + wiring is
      missing.
- [ ] **Search is decorative.** The top-bar `LineEdit` has no callback and
      doesn't filter anything.
- [ ] Track/album/artist metadata editing (fix a mis-tagged title, merge
      two artist-name variants, etc.) doesn't exist anywhere — the app is
      currently read-only once files are scanned.

### Playback
- [ ] `src/playback/mod.rs` only has `play_file` (adds a decoded source to
      the rodio mixer). No pause, stop, seek, volume control, or
      next/prev — the mini-player's prev/next buttons and volume slider in
      `app-window.slint` are wired to nothing.
- [ ] No queue. Clicking a track/album/playlist doesn't start ordered
      playback of anything beyond the single hardcoded `DISCOTEKA_TEST_FILE`
      test hook still in `main.rs`.
- [ ] Mini-player transport bar is entirely cosmetic right now: the "Nova
      Kestrel — Circuit Bloom EP" subtitle, the "1:12"/"3:36" time labels,
      the progress slider (`value: 35`), the volume slider (`value: 65`),
      and the "FLAC" format badge are all hardcoded literals in
      `app-window.slint`, not bound to playback state.
- [ ] "Now playing" needs to reflect the actual current track (title,
      artist, album, format, elapsed/total time) once a queue exists.

### Playlists (once §0 is resolved and this lands on `master`)
- [ ] M3U/M3U8 import + export exists and is tested
      (`worktree-m3u-playlists`'s `src/playlist/mod.rs`) — parses both
      plain and Extended M3U, resolves relative paths against the M3U
      file's own directory, matches entries to `file_source` by
      canonicalized path, and preserves unresolved entries via `raw_path`
      rather than dropping them.
- [ ] **Playlist playback is not wired at all** — this is the natural next
      milestone once playlists land on `master`, since the ordered
      `playlist_track` data already exists. Needs the playback queue work
      above as a prerequisite.
- [ ] `db::delete_playlist` exists with no UI trigger (deliberately
      deferred per the branch's own notes, not a bug — but worth deciding
      when to add a delete button).
- [ ] No manual "create playlist" UI by design (M3U import/export is the
      only playlist-creation path) — confirm this is still the intended
      V1 scope, since it means users can't build a playlist from scratch
      inside the app itself.

### Device sync — iPod (iTunes replacement)

Mission-expanding feature area: not just cataloging a local library, but
pushing it out to a physical iPod and managing that device's own on-disk
library instead of iTunes/Music.app.

- [ ] **Device detection.** Click-wheel iPods (Classic, Nano 1–6, Shuffle,
      Mini) mount as plain USB mass-storage volumes with a hidden
      `iPod_Control` directory — detecting one is just noticing a mounted
      volume with that directory present. iPod touch (and any other
      iOS-based iPod) instead speaks the full iOS pairing/lockdown protocol
      over USB (AFC via `libimobiledevice`) — a much bigger, separate
      integration with a different trust/pairing model entirely.
      **Decide up front which generations are actually in scope** —
      click-wheel-only is a dramatically smaller project than also
      supporting iPod touch.
- [ ] **On-device library database.** Click-wheel iPods store their
      library, playlists, and play counts in a proprietary binary
      `iTunesDB` file inside `iPod_Control`; the device's own UI only ever
      reads that file, so it must be rewritten in exactly the format the
      iPod's firmware expects on every sync or the device won't see any
      changes. (`libgpod` — a reverse-engineered C library, unmaintained
      for years — is the only reference implementation of this format that
      comes to mind; no mature Rust crate for it is known to exist.)
      **This is likely the single biggest unknown-effort item on this
      whole roadmap** — worth an early spike to confirm feasibility
      (read-then-rewrite a real `iTunesDB` losslessly, at minimum) before
      committing to iPod support as a scoped V1/V1.5 feature rather than
      discovering the format work mid-effort.
- [ ] **Format transcoding for unsupported files.** Click-wheel iPods play
      MP3/AAC/AIFF/WAV/Audible — not FLAC, OGG, APE, or WavPack, all of
      which `library::scan` already indexes. Syncing a FLAC-sourced track
      to the device means transcoding a copy, never moving the original.
  - *Architecture decision:* shell out to `ffmpeg`/`lame` as an external
    tool dependency (simplest, most reliable, but requires the user to
    have it installed and on `PATH`) vs. find/bind a pure-Rust encoder — no
    mature MP3/AAC encoder is known to exist in the Rust ecosystem as of
    this writing; verify before assuming one does rather than discovering
    the gap mid-implementation.
  - Needs a transcode cache keyed on (source file, target codec/bitrate) so
    re-syncing doesn't re-encode every unchanged file on every sync.
  - Needs a target bitrate/codec setting somewhere — a fixed default is
    fine for a first pass, but it's a decision, not a given.
- [ ] **Sync model.** iTunes historically did one-way, library-is-
      authoritative sync (the device library gets overwritten to match).
      *Decide:* replicate that, or support two-way sync — e.g. pulling
      play counts/ratings logged on the device back into the local
      library? Two-way is a substantially bigger scope increase and
      depends on the `iTunesDB` spike above actually supporting reads, not
      just writes.
- [ ] **Storage-aware sync.** Devices have finite capacity, typically
      smaller than a real library; needs either manual playlist-based
      "what goes on the device" selection, or an automatic fit-to-capacity
      policy — undecided which, and it interacts with the sync model above.
- [ ] **Playlist sync** — push local playlists (including M3U-imported
      ones, once `worktree-m3u-playlists` lands) as on-device playlists in
      the `iTunesDB` playlist structure. Depends on the database work above.

### Scaffolded but unstarted
- [ ] **Queue tab** — currently a "Queue view coming soon" placeholder.
      Overlaps heavily with the playback-queue work above; likely the same
      underlying feature surfaced two ways (a dedicated tab + the
      mini-player).
- [ ] **Visualizer tab** — currently a placeholder. This isn't implied by
      the "manage a library" mission statement — worth an explicit
      decision on whether audio visualization is actually V1 scope or just
      aspirational UI scaffolding that should be deferred or removed.

## 2. Open architecture decisions (summary)

1. Which branch's Library-tab implementation is canonical (§0).
2. Manual review vs. auto-accept for ambiguous fuzzy matches.
3. Background scan/dedup threading model — and whether `tokio` is the
   intended vehicle for it or should be dropped.
4. Single vs. multiple configurable library folders; any in-app settings
   surface at all today is nonexistent.
5. Rescan strategy: manual button, filesystem watcher (e.g. `notify`
   crate), or periodic poll.
6. Whether genre browsing, the Queue tab, and the Visualizer tab are V1
   scope or post-V1.
7. Whether track/tag editing is in scope for V1, or V1 stays read-only
   once files are scanned.
8. Which iPod generations are in scope (click-wheel USB-mass-storage
   devices only, vs. also iOS-based iPod touch over `libimobiledevice`) —
   this alone roughly determines the size of the device-sync effort.
9. `iTunesDB` read/write strategy for on-device library sync, and whether
   sync is one-way (library overwrites device, iTunes-style) or two-way.
10. Transcoding approach for iPod-unsupported formats (FLAC/OGG/APE/WV →
    MP3/AAC): shell out to `ffmpeg`, or a pure-Rust encoder if one exists.

## 3. Suggested next-work order

1. Reconcile `master` vs. `worktree-m3u-playlists` (§0) — nothing else
   should be built on top of a fork that's about to be thrown away.
2. Background scan + dedup perf fix — the two things most likely to make
   the app feel broken on a real-sized library.
3. Playback queue (single ordered "now playing" list, next/prev, real
   transport bar bindings) — unlocks both the Queue tab and playlist
   playback in one pass.
4. Match-candidate review UI — closes the loop on the matching pipeline
   that's otherwise fully built and tested but produces output nobody ever
   sees.
5. Apple Music import UI trigger — the parser is done and tested; it just
   needs a button and a file dialog (the M3U branch's `rfd` usage is a
   ready-made pattern to copy).
6. Search, genre browsing, rescanning, settings/preferences — round out
   the browsing experience once the above are stable.
7. iPod device sync — treat as a separate, later-stage effort behind a
   feasibility spike on the `iTunesDB` format (see §1, "Device sync").
   Don't schedule the rest of it until that spike confirms the format work
   is tractable; it's the one item here whose actual cost is genuinely
   unknown rather than just unstarted.
