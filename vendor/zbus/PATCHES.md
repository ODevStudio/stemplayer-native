# D-Bus header compatibility backport

The [zbus 5.18.0 archive](https://crates.io/crates/zbus/5.18.0) has SHA-256
`fe18fb60dc696039e738717b76eaea21e7a4489bbb1885020b43c94236d7e98a` and records
[revision 39483146](https://github.com/z-galaxy/zbus/tree/39483146d1e625a0a6da297b3aa1749ddf4bfe2a/zbus).
The import contains the library, README, normalized manifest and [MIT license](LICENSE).
Publication is disabled. External examples, benchmarks, tests and their targets are omitted.
Two documentation pictograms were removed. The version and runtime dependencies are unchanged.

Slint, AccessKit, AT-SPI and the file portal still require zbus 5. This backports the
receiver behavior of [zbus 6.9.0](https://github.com/z-galaxy/zbus/pull/2251) for
[RUSTSEC-2026-0724](https://rustsec.org/advisories/RUSTSEC-2026-0724.html) to the
5.x Serde decoder, including the flag handling needed before 6.0:

- `src/message/field_code.rs` distinguishes the invalid code zero from extension codes.
- `src/message/fields.rs` consumes unknown variants with `IgnoredAny` instead of allocating
  their value trees. Known fields still use the original typed conversions.
- `src/message/header.rs` masks unknown flag bits on input, retaining the known flags.

On Linux run `cargo test --locked -p stemplayer --test dbus_headers`. These synthetic
tests need no running bus. The two extension tests fail on the registry version.
The [dependency policy](../../docs/agent/ci-workflows.md#linux-d-bus-maintenance-exceptions)
also monitors upstream advisories for this path dependency.

Remove this patch, its workspace exclusion and the extra CI tree check when the full
graph accepts a fixed registry release. Review the Linux test dependency and rerun
the header tests, `cargo tree --locked --workspace --all-features --target all -i zbus`
and `cargo deny check`. Retain the MIT notice in distributions containing this library.
