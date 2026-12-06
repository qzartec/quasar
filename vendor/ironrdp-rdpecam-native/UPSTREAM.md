# Upstream source

IronRDP ironrdp-rdpecam-native 0.2.0 from [d5e70f02b670dbe79ad7ef47203bfa82d32c16f4](https://github.com/Devolutions/IronRDP/tree/d5e70f02b670dbe79ad7ef47203bfa82d32c16f4/crates/ironrdp-rdpecam-native). The upstream package is dual-licensed under MIT or Apache 2.0. Both license texts are included verbatim. Workspace metadata is expanded in the standalone manifest and sibling Git dependencies retain the pinned source identity.

Adds opt-in native non-AVC format filtering. The stock constructors retain upstream format behavior.

The Windows backend revokes its sample sink before waiting for a stream stop or deactivation. A failed synchronous flush, source shutdown, or missing shutdown acknowledgement is reported as an error. The worker and its pending acknowledgement are retained for retry while the backend exists. Media Foundation reads and flushes remain synchronous. The worker may remain blocked in a driver call after the timeout, including after backend drop. No second capture worker or cancellation thread is started while shutdown is pending. The synthetic tests use channels and a fake worker without opening a capture device.
