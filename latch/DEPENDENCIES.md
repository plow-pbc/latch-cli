# latch dependencies

Every crate `latch` depends on directly, and why. The usage numbers are from
the library audit (crates.io and GitHub APIs, pulled 2026-10-14). `rand` is not in
the audit; its row was pulled from the same APIs on 2026-10-15, and the vault's six
(`aes-gcm` to `zip`, named in the browser spec) on 2026-10-19, `qrcode` on 2026-10-19, and the two `tracing` crates on 2026-10-21, `minisign-verify` and `minisign` on 2026-10-22, `unicode-width` on 2026-10-23, `regex` on 2026-12-31. Downloads
are all-time / last 90 days. The two WebSocket rows were pulled on 2026-11-24. The bar for a new crate: widely used, actively
maintained, from a known owner. Add a row here in the same change that adds a
crate to `Cargo.toml`. `cargo deny --locked check` holds the whole locked graph
to `deny.toml`: no published advisory, only the listed licenses, crates.io
only. CI runs it on every dependency change and daily.

| Crate | Used for | Downloads (all / 90 d) | Stars | Owner | Version (released) | License |
|---|---|---|---|---|---|---|
| `regex` | Finding secrets in Swarm messages before the gatekeeper's check | 1,653M / 436M | 4.1k | rust-lang org | 1.13.2 (2026-11-18) | MIT/Apache-2.0 |
| `clap` (derive, env) | Command-line parsing, `--help`, `$LATCH_HOST` fallback | 1,228M / 254M | 16.8k | clap-rs org | 4.6.7 (2026-09-14) | MIT/Apache-2.0 |
| `tokio` | Async runtime; iroh and reqwest are built on it | 1,065M / 257M | 33.4k | tokio-rs org | 1.53.3 (2026-10-13) | MIT |
| `iroh` | Peer identity (`SecretKey`, `EndpointId`) and the QUIC transport | 3.3M / 2.1M | 12.7k | n0-computer org | 1.3.0 (2026-09-28) | MIT/Apache-2.0 |
| `jiff` | Time stamps in the audit log and the host's log | 226M / 84M | 3.0k | BurntSushi | 0.2.38 (2026-10-06) | Unlicense/MIT |
| `libc` | `killpg` for `exec` timeouts; signal numbers and names | 1,779M / 410M | 2.6k | rust-lang org | 0.2.190 (2026-10-02) | MIT/Apache-2.0 |
| `seccompiler` (Linux only) | Worker seccomp filters after bubblewrap; pinned | 24.3M / 8.1M | 131 (rust-vmm monorepo) | rust-vmm org | 0.5.0 (2025-03-07) | Apache-2.0/BSD-3 |
| `rand` | Heartbeat jitter and backoff; random ids, keys and nonces | 1,909M / 512M | 2.1k | rust-random org | 0.10.3 (2026-09-20) | MIT/Apache-2.0 |
| `reqwest` (json, rustls) | HTTPS client for the Plow directory | 801M / 215M | 11.9k | seanmonstar | 0.13.5 (2026-09-08) | MIT/Apache-2.0 |
| `futures-util` (sink) | Send and receive DevTools WebSocket messages. Already in the lockfile through iroh | 1,185M / 335M | 5.9k (futures-rs) | rust-lang org | 0.3.34 (2026-08-11) | MIT/Apache-2.0 |
| `tokio-websockets` | Loopback DevTools WebSocket. Already in the lockfile through iroh-relay | 22M / 10M | 154 | Gelbpunkt | 0.13.3 (2026-06-25) | MIT |
| `serde` | Plain structs to and from JSON | 1,531M | 10.9k | serde-rs org | 1.0.229 (2026-07-18) | MIT/Apache-2.0 |
| `serde_json` | The JSON format for serde | 1,434M | 5.7k | serde-rs org | 1.0.154 (2026-10-11) | MIT/Apache-2.0 |
| `sha2` | sha256 for the audit log's hash chain | 1,062M / 302M | 2.3k | RustCrypto org | 0.11.1 (2026-10-12) | MIT/Apache-2.0 |
| `tempfile` | Per-call Google folders, each browser session's scratch folder, and throwaway test state | 890M / 208M | 1.5k | Stebalien | 3.27.0 (2026-03-11) | MIT/Apache-2.0 |
| `tracing` | `LATCH_TRACE`: a span per host connection and operation, around iroh's own events | 955M / 230M | 6.9k (tracing monorepo) | tokio-rs org | 0.1.44 (2025-12-18) | MIT |
| `tracing-subscriber` (env-filter, fmt) | `LATCH_TRACE`: filters those events and writes them to the state folder's `trace.log`, or the host's log | 682M / 167M | 6.9k (tracing monorepo) | tokio-rs org | 0.3.23 (2026-03-13) | MIT |
| `aes-gcm` | The vault: items and its data key sealed with AES-256-GCM | 182M / 57M | 968 (AEADs monorepo) | RustCrypto org | 0.11.1 (2026-08-21) | Apache-2.0/MIT |
| `csv` | The vault: reading password managers' CSV exports | 269M / 57M | 2.0k | BurntSushi | 1.4.0 (2025-10-17) | Unlicense/MIT |
| `psl` | The vault: registrable domains (the public-suffix list, private suffixes included) | 36M / 7.9M | 38 | addr-rs org | 2.1.239 (2026-10-03); pinned in Cargo.lock, since each release is a new list | MIT/Apache-2.0 |
| `totp-rs` (std) | The vault: authenticator codes (checked against RFC 6238's vectors) | 11M / 3.1M | 277 | constantoine | 6.0.0 (2026-08-06) | MIT |
| `url` | The vault: reading sites and origins | 969M / 219M | 1.6k | servo org | 2.5.8 (2026-01-05) | MIT/Apache-2.0 |
| `zip` (deflate) | The vault: reading 1Password's 1PUX exports | 307M / 87M | 360 | zip-rs org | 9.0.5 (2026-10-17) | MIT |
| `qrcode` (no default features) | `latch vault link`'s QR code in the terminal | 23M / 6.0M | 563 | kennytm | 0.14.1 (2024-07-05); the last release, small and finished rather than abandoned (repository active 2025-08) | MIT/Apache-2.0 |
| `unicode-width` | The bare `latch` overview: how many terminal columns a row takes, to cut it to fit | 900M / 199M | 321 | unicode-rs org | 0.2.2 (2025-10-06) | MIT/Apache-2.0 |
| `minisign-verify` | `latch update`, and `plow verify-signature` for plow's installer on a Mac: checks a release's minisign signature (Ed25519) with the key latch carries; no dependencies of its own | 17.8M / 7.8M | 43 | jedisct1 (minisign's author) | 0.3.0 (2026-09-25) | MIT |

TLS comes with reqwest and iroh: `rustls` (1,003M / 232M downloads, 7.7k
stars, rustls org) on its `aws-lc-rs` backend (262M / 98M, aws org). iroh is
built without its default `ring` backend, so the binary carries one crypto
library.

Tests only (a dev-dependency, never in a latch build): `iroh-relay` with
its `server` feature, a local iroh relay so the test that runs a real host
and client needs no internet. Same crate and version iroh already uses, from
the n0-computer org. Its server brings `ring` and an ACME client into test
builds only; `cargo tree -e normal` shows neither in latch.

Tests only, too: `minisign` (3.0M / 1.0M downloads, 112 stars, jedisct1,
0.10.0, MIT), which signs the test releases `latch update` checks with a key
made for each test. And `png` (287M / 103M downloads, 525 stars,
image-rs org, 0.18.1, MIT or Apache-2.0, pulled 2026-10-30), which reads a
screenshot's pixels for the tests that check what it shows; it brings
`fdeflate`, `miniz_oxide` and `adler2` (its own decompressors, MIT or
Apache-2.0 among their licenses) into test builds only.

## `mandate`

The mandate library (`mandate/`), which Swarm also builds. Its direct crates
beyond `serde` and `serde_json` (rows above), pulled 2026-11-08:

| Crate | Used for | Downloads (all / 90 d) | Stars | Owner | Version (released) | License |
|---|---|---|---|---|---|---|
| `aws-lc-rs` | ES256 signatures, SHA-256, HMAC and random bytes; the backend rustls already builds in, so still one crypto library | 302M / 117M | 674 | aws org | 1.18.2 (2026-10-12) | ISC AND (Apache-2.0 OR ISC) |
| `base64` | base64url, the encoding of every JWT part and disclosure | 1,917M / 498M | 740 | marshallpierce | 0.22.1 (2024-04-30) | MIT/Apache-2.0 |
| `flate2` | zlib, the status list's compression | 830M / 221M | 1.1k | rust-lang org | 1.1.10 (2026-08-28) | MIT/Apache-2.0 |

Tests only: `tokio` (row above) runs its async tests.

Not used, although the audit lists them: `anyhow` and `thiserror`. A failure
is one plain struct (`src/failure.rs`) with an exit kind, a code and a
message, which is all the error contract needs.

## `plow-cli`

The `plow` command (`plow-cli/`). Its crates are latch's own, at latch's
versions and on the rows above: `clap`, `serde`, `serde_json`, `tokio`,
`reqwest` (Plow's chat API), `tokio-websockets` (Plow's WebSocket, here over
`wss://` with its `rustls-platform-verifier` feature, the system's roots as
reqwest uses them), `futures-util` and `tempfile` (each file of the Claude
Code plugin, and the receiver's cursor record, replaced whole). One more, pulled 2026-12-07:

| Crate | Used for | Downloads (all / 90 d) | Stars | Owner | Version (released) | License |
|---|---|---|---|---|---|---|
| `rustls` (aws_lc_rs) | Installs AWS-LC as the crypto provider the WebSocket's TLS uses; already built in through reqwest, so still one crypto library | 1,227M / 331M | 8.0k | rustls org | 0.23.46 (2026-10-14) | Apache-2.0/ISC/MIT |

Tests only: `tokio-websockets`' `server` feature for the stub Plow's socket.

## The Messages reader (messages-reader/, Swift)

`latch-messages`, the reader a macOS host runs for `latch messages` and
`latch contacts`, depends on one package beyond Apple's SDK (Foundation and
the system SQLite), pinned exactly in `messages-reader/Package.swift` and
`Package.resolved`. Its metadata is linked into the binary, so no resource
bundle ships with it.

| Package | Used for | Stars | Owner | Version (released) | License |
|---|---|---|---|---|---|
| `PhoneNumberKit` | Phone numbers as one canonical handle each, region-aware | 63 (5.4k at its old home, `marmelroy/PhoneNumberKit`, which points here) | PhoneNumberKit org (its original authors) | 5.0.12 (2026-10-08) | MIT |

The Mac app's window (`gui/`) depends on the same package at the same
version, pinned in `gui/Package.swift`, to write an agent's number as its
region writes it; its metadata is linked into `libPlowLatchUI.dylib` the
same way.

The window also depends on `SwiftTerm` (MIT, owner migueldeicaza, 1.8k stars),
pinned the same way at 1.99.6 (2026-12-07), for the terminal that shows a
team's session and the pseudo-terminal `kitchen attach` runs in. 1.99, the
preview of its 2.0, is the first to build without Apple's separately
downloaded Metal toolchain: it leaves its GPU renderer's shader out.
