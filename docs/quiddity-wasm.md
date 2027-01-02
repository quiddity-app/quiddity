type:: crate

- [[quiddity-view]], compiled to WASM: [[the UI]]'s own replica of the graph.
- `crates/wasm`. It is a thin layer: the work and the tests are in the view.
- The `wasm-bindgen` crate and its command line tool must be exactly the same version. [`mise install`]([[mise]]) gets the right one.
- A missing value is written as `null`, not `undefined`, which is what JavaScript expects of it.
- `attachBlob` takes the file's size as a `BigInt`, which is what a 64-bit number is to JavaScript.
