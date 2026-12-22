//! The shared AI engine boundary: the parts of gev's AI
//! functionality that must stay independent of the viewer
//! — no dependencies on the viewer's `Model`, Ratatui,
//! Crossterm, the `rrg` library, Tree-sitter or Syntect.
//!
//! Extraction is incremental (A0 audit sequence): modules
//! join this boundary one reviewed step at a time. A1
//! brings only the research logger, the dependency
//! graph's one true leaf (std + serde_json, data-in API).
//! A2 adds the provider-configuration and API-transport
//! core (`client`): it resolves no paths of its own —
//! the host hands in the `ai.toml` location — so its
//! surface stays std + serde + serde_json + toml + ureq,
//! plus the logger beside it. A3 adds context
//! preparation (`context`): the three policies'
//! builders over plain data — the host hands in the
//! outline or view text and the target, and the
//! builders never see the host's document model.
//! A4 adds retrieval execution (`retrieval`): the
//! NEED fetch resolves against the host's current
//! document through a narrow plain-data interface
//! (`HostDocument`) — the host supplies its live
//! lines, a flat section snapshot and find; the
//! traversal and document knowledge stay with the
//! host, the resolution lives here.
//! A5b adds the conversation session (`session`):
//! the engine-owned lifecycle state — the resolved
//! config snapshot, the history, the in-flight
//! request, the NEED loop counters, the soft-cap
//! gate and the logging state group — plus the
//! send/dispatch path. The host hands in its
//! resolved config and its host-created logger, and
//! assembles each send's messages. A5c moves the
//! event drain in with it: `Session::poll` owns the
//! stream accumulation, the finish logic and the
//! NEED fetch/cap machinery, and returns ordered
//! presentation outcomes the host applies verbatim.
//! A5d completes the lifecycle: `Session::cancel`
//! (the log claim built from the stream
//! accumulators, the turn close, the request stop,
//! the history rules) and `Session::reset` are
//! session-owned, the transitional accessors are
//! gone, and the host's session surface is the
//! permanent interface plus a test-only seam.
//! A6b consolidates provider management's read side
//! in `client`: the effective-provider merge
//! (`AiProviders::merged_with_fallbacks`) and the
//! one resolution implementation (`resolve`, over
//! the shared `config_for` assembly) live here, the
//! panel resolves through them, and model discovery
//! has a blocking entry point (`list_models`)
//! beside the viewer's threaded `spawn_models`.
//! A6c-1 adds safe configuration persistence
//! (`persist`): the locked, atomic
//! read-modify-write transaction (sidecar lock,
//! fresh read inside the lock, temp + fsync +
//! rename, typed pre/post-commit errors) that
//! the configuration write paths adopt in
//! A6c-2/A6c-3 and gevcard will reuse in A6e.
//! It lands mechanism-only in A6c-1 and is
//! std-only (the `File::lock` family,
//! Rust 1.89+). A6c-3 completes the persistence
//! programme: `client`'s provider append adopts
//! append-by-replacement with the ineligibility
//! / failure distinction, template creation
//! rides `persist::create_new_file`, and
//! configuration-path resolution consolidates
//! here (`paths`) — the one home chain every
//! config file resolves through, with the
//! viewer's theme module delegating to it.
//! A6d adds the authentication schema to
//! `client`: explicit per-provider `auth`
//! methods (env / stored / none) with the legacy
//! derivation when the field is absent, strict
//! rejection of explicitly invalid values, and
//! the resolver's single-method dispatch —
//! including the `CredentialStore` seam the
//! gevcard backends (A6e) will implement, which
//! in this stage has no backend, so a `stored`
//! provider refuses as store-unavailable rather
//! than ever sending keyless.
//! A6e-E1 extends that seam in `client` into the
//! full store contract (envelope get, verified
//! put, logical delete, the store-integrity
//! failure class) and adds the file backend
//! (`gevcard`): `gevcard.toml` on the A6c
//! mechanism with the Unix mode hook, locked
//! read-back verification, and a shared
//! backend-independent contract suite. The
//! backend is deliberately NOT installed in any
//! host in E1 — `stored` still resolves against
//! no store; policy resolution is E3 and live
//! resolver wiring is E4.
//! A6f-2 adds the connection test to `client`
//! (`test_connection`, beside `list_models`: the
//! D5 two-step probe over the existing transport
//! primitives, receiving its key already
//! resolved) and widens the append gate's
//! visibility within the crate so the provider-
//! management layer can compose it. That layer
//! itself — add / edit / remove / rename over
//! both definition homes — lived at the host
//! crate's level while the state file's AI slice
//! was the host's, and joins this crate at A7d
//! (below).
//! A6f-3 adds the span writer (`spanwrite`):
//! the production form of the A6f-1 probe —
//! span-scoped edits and removals of individual
//! `[[providers]]` entries in `ai.toml`, plus
//! the top-level selector line — which the
//! management layer composes into full
//! edit/remove operations for file-defined
//! providers. The writer proves every span
//! against the real parser before touching it
//! and refuses (as `Unmanaged`) what it cannot
//! prove; it writes nothing itself.
//! A7d completes the extraction: the provider-
//! management layer (`manage`) and the AI slice
//! of the state file (`aistate`) join the crate,
//! together with the shared state-file machinery
//! (`statefile`) both state owners write
//! through — the host's viewer owner consumes
//! the same machinery from here, so one
//! `state.toml` keeps one transaction
//! implementation, one lock and one corruption-
//! recovery rule across the crate boundary. This
//! crate is strictly an internal library: it
//! carries no binary and no user-facing command
//! surface.
//! A7e consolidates the provider-resolution
//! assembly in `client`: the load → merge →
//! thread-blocks → resolve recipe every host
//! used to hand-write is one operation now —
//! `AiProviders::merged_with_state` takes the
//! complete `aistate::AiSlice` snapshot (fallback
//! definitions and removal blocks alike, so the
//! security-sensitive block threading cannot be
//! omitted), with `AiProviders::resolve_for_use`
//! as the thin form for hosts that need only the
//! resolved config. The merge primitive it is
//! built over is crate-private, and the two
//! state→engine mappings are the `From`
//! conversions in `aistate`.

pub mod ailog;
pub mod aistate;
pub mod manage;
pub mod statefile;
pub mod client;
pub mod context;
pub mod exec;
#[cfg(unix)]
pub mod spawn_gate;
#[cfg(windows)]
pub mod launch;
pub mod gevcard;
pub mod paths;
pub mod persist;
pub mod profile;
pub mod retrieval;
pub mod session;
pub mod spanwrite;
pub mod temp;
