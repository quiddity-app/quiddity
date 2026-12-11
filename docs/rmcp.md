type:: crate

- The official Rust SDK for the [[Model Context Protocol]]. https://crates.io/crates/rmcp
- [[quiddity-node]] uses it to serve the [[MCP server]]: its `#[tool]` macros define the tools and describe their arguments as JSON Schema, and its stdio and streamable HTTP transports carry the protocol (the HTTP one is a tower service, hosted on hyper here). Default features are off, since they bring `chrono`, which nothing else here uses.
