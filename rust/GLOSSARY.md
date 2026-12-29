# Migration terms

| Original term | Meaning | Rust unit |
|---|---|---|
| brain | Local planning and session service | freefall-brain |
| provider | Model transport and response adapter | freefall-runtime::providers |
| decider | Fast completion/risk decision | freefall-brain |
| client | Capture, accessibility, execution | freefall-client-core, freefall-windows |
| Drive | Explicitly authorized foreground input | protocol::Mode::Drive |
| Background | Actions bound to one app instance | protocol::Mode::Background |
| Guide | Explain without posting input | protocol::Mode::Guide |
| Dry run | Plan without posting input | protocol::Mode::DryRun |
| Private | Bind capture and actions to process identity | privacy::CaptureScope |
| routine | User-reviewed named sequence | app persistence |
| owner proof | Role-separated HMAC authentication of local brain | core::owner |
