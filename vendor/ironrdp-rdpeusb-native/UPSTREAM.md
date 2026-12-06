# Upstream source

IronRDP ironrdp-rdpeusb-native 0.1.0 from [d5e70f02b670dbe79ad7ef47203bfa82d32c16f4](https://github.com/Devolutions/IronRDP/tree/d5e70f02b670dbe79ad7ef47203bfa82d32c16f4/crates/ironrdp-rdpeusb-native). The upstream package is available under MIT or Apache 2.0. Both original license texts are included. The standalone manifest retains the exact upstream Git source identity of each IronRDP dependency.

Adds explicit-only runtime grants and a Windows nusb adapter. Existing OS authorization and installed WinUSB are required. Hardware access and active-I/O revocation were outside verification.

Explicit offers carry the exact attachment grant into the device channel. Revocation blocks new protocol requests, pending native submissions and queued completions. Each completion also retains its channel lifetime token. Close events can still be consumed after a grant has been revoked. Requests already handed to the OS may finish physically, and network writes that have already passed the final queue check cannot be recalled. The regression uses a synthetic backend and keeps the DVC alive across revocation.
