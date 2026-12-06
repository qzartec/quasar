# Upstream source

IronRDP ironrdp-rdpecam 0.2.0 from [d5e70f02b670dbe79ad7ef47203bfa82d32c16f4](https://github.com/Devolutions/IronRDP/tree/d5e70f02b670dbe79ad7ef47203bfa82d32c16f4/crates/ironrdp-rdpecam). The upstream package is dual-licensed under MIT or Apache 2.0. Both license texts are included verbatim. Workspace metadata is expanded in the standalone manifest and sibling Git dependencies retain the pinned source identity.

Adds guarded sample delivery and revokes stream, channel and device generations on the protocol path. The synthetic integration tests are adapted from the pinned IronRDP shared RDPECAM suite.

A backend can explicitly revoke its sample sink before requesting physical capture stop. A revoked sink discards any samples still queued and rejects new delivery while the protocol operation remains retryable.
