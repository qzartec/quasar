# Upstream source

IronRDP ironrdp-rdpeusb 0.2.0 from [d5e70f02b670dbe79ad7ef47203bfa82d32c16f4](https://github.com/Devolutions/IronRDP/tree/d5e70f02b670dbe79ad7ef47203bfa82d32c16f4/crates/ironrdp-rdpeusb). The upstream package is available under MIT or Apache 2.0. Both original license texts are included. The standalone manifest retains the exact upstream Git source identity of each IronRDP dependency.

Adds a control-channel close callback for explicit-only redirection.

The device processor checks the backend authorization before dispatch, after synchronous dispatch and before constructing queued completions. Stock backends use the default authorization behavior.
